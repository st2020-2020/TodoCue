//! The reminder inbox: what fired or is waiting, and changing several tasks at once with one undo.

use crate::{
    engine::{Engine, UpdateTask},
    error::{Error, Result},
    ids,
    input::{self, Reader},
    model::{Reminder, Task},
    time::{self, iso, MINUTE_MS},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::HashSet;

const UNDO: &str = "inbox.lastBatch";
const LIMIT: usize = 200;

#[derive(Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct UndoItem {
    id: String,
    expected_version: i64,
    patch: Map<String, Value>,
    snoozed: bool,
}
#[derive(Serialize, Deserialize)]
struct Undo {
    token: String,
    reopen: bool,
    items: Vec<UndoItem>,
}

/// The patch that takes `after` back to `before`.
fn inverse(before: &Task, after: &Task) -> Map<String, Value> {
    let mut patch = Map::new();
    let mut keep = |key: &str, value: Value| patch.insert(key.into(), value);
    if before.project != after.project {
        keep("project", json!(before.project));
    }
    if before.priority != after.priority {
        keep("priority", json!(before.priority));
    }
    if (&before.scheduled_at, &before.scheduled_date) != (&after.scheduled_at, &after.scheduled_date) {
        keep("scheduledDate", json!(before.scheduled_date));
        keep("scheduledAt", json!(before.scheduled_at));
    }
    if (&before.due_at, &before.due_date) != (&after.due_at, &after.due_date) {
        keep("dueDate", json!(before.due_date));
        keep("dueAt", json!(before.due_at));
    }
    if before.reminder_at != after.reminder_at {
        keep("reminderAt", json!(before.reminder_at));
    }
    patch
}

impl Engine {
    pub fn inbox(&self) -> Result<Vec<Value>> {
        let rows = self.all(
            "SELECT reminders.* FROM tasks JOIN reminders
      ON reminders.task_id = tasks.id AND reminders.fire_at = tasks.reminder_at
    WHERE tasks.status = 'todo' AND reminders.status != 'cancelled'
      AND (reminders.status != 'pending' OR reminders.fire_at <= ? OR reminders.channel = 'snoozed')
    ORDER BY reminders.fire_at, reminders.updated_at DESC, reminders.rowid DESC",
            [self.now()],
            Reminder::from_row,
        )?;
        let mut seen = HashSet::new();
        Ok(rows
            .into_iter()
            .filter(|row| seen.insert(row.task_id.clone()))
            .map(|row| {
                let kind = match (row.status.as_str(), &row.last_error, row.channel.as_deref()) {
                    ("pending", Some(_), _) => "retrying",
                    ("pending", _, Some("snoozed")) => "snoozed",
                    (status, ..) => status,
                };
                let mut value = json!(row);
                value["kind"] = json!(kind);
                value
            })
            .collect())
    }

    pub fn inbox_batch(&self, value: &Value) -> Result<Value> {
        let mut input = Reader::new(value);
        let action = input.required("action", input::one_of(&["complete", "snooze", "update"]));
        let items = input.required("items", input::list(1, LIMIT, |item| Ok(item.clone())));
        let (mut minutes, mut until) = (None, None);
        if action == "snooze" {
            minutes = input.optional("minutes", input::int(1, 43_200));
            until = input.optional("until", |value| {
                let text = input::instant(value)?;
                let offset = text.ends_with('Z') || text.len() > 19 && text[19..].contains(['+', '-']);
                offset.then_some(text).ok_or_else(|| "Invalid ISO datetime".into())
            });
            if minutes.is_some() == until.is_some() {
                input.issue("", "choose minutes or until");
            }
        }
        let mut parsed: Vec<(String, i64, Value)> = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let mut inner = Reader::new(item);
            let id = inner.required("id", input::text(1, usize::MAX));
            let version = inner.required("expectedVersion", input::int(1, i64::MAX));
            let patch = if action == "update" { inner.raw("patch").cloned().unwrap_or_default() } else { Value::Null };
            if action == "update" {
                const FIELDS: [&str; 7] =
                    ["scheduledDate", "scheduledAt", "dueDate", "dueAt", "reminderAt", "project", "priority"];
                match patch.as_object() {
                    Some(fields) if fields.is_empty() => inner.issue("patch", "empty patch"),
                    Some(fields) => {
                        if let Some(key) = fields.keys().find(|key| !FIELDS.contains(&key.as_str())) {
                            inner.issue("patch", format!("Unrecognized key: \"{key}\""));
                        }
                        inner.nested("patch", UpdateTask::parse(&patch).map(|_| ()));
                    }
                    None => inner.issue("patch", "Invalid input: expected object"),
                }
            }
            input.nested(&format!("items.{index}"), inner.finish());
            parsed.push((id, version, patch));
        }
        if parsed.iter().map(|(id, ..)| id).collect::<HashSet<_>>().len() != parsed.len() {
            input.issue("", "duplicate task");
        }
        input.finish()?;
        self.tx(|| self.run_batch(&action, minutes, until.as_deref(), parsed))
    }
    fn run_batch(&self, action: &str, minutes: Option<i64>, until: Option<&str>, items: Vec<(String, i64, Value)>) -> Result<Value> {
        let until = match (until, minutes) {
            (Some(until), _) => Some(time::parse_instant(until, "UTC", "until")?),
            (_, Some(minutes)) => Some(iso(self.now_ms() + minutes * MINUTE_MS)),
            _ => None,
        };
        if until.as_ref().is_some_and(|until| *until <= self.now()) {
            return Err(Error::validation("The snooze time must be in the future"));
        }
        let about = |id: &str| json!({ "id": id });
        let mut undo = Vec::new();
        for (id, expected, patch) in items {
            let before = self.task(&id)?;
            Self::check_version(&id, before.version, Some(expected))?;
            if !before.open() {
                return Err(Error::invalid_state("Only open tasks can be changed").with(about(&id)));
            }
            let snoozed = before.reminder_at.is_some()
                && self.exists("SELECT 1 FROM reminders WHERE task_id = ? AND status = 'pending' AND channel = 'snoozed'", [&id])?;
            let after = match (action, &until) {
                ("update", _) => {
                    for field in ["scheduledDate", "dueDate"] {
                        if let Some(date) = patch[field].as_str() {
                            time::assert_date(date, field)?;
                        }
                    }
                    if let Some(at) = patch["reminderAt"].as_str() {
                        if time::parse_instant(at, &before.timezone, "reminderAt")? <= self.now() {
                            return Err(Error::validation("The new reminder must be in the future").with(about(&id)));
                        }
                    }
                    let current = json!(before);
                    if patch.as_object().into_iter().flatten().all(|(field, value)| current[field] == *value) {
                        continue;
                    }
                    self.update_task(&id, &UpdateTask { expected_version: Some(expected), ..UpdateTask::parse(&patch)? })?
                }
                (_, Some(until)) => match &before.reminder_at {
                    None => return Err(Error::invalid_state("No reminder to snooze").with(about(&id))),
                    Some(at) if at == until => continue,
                    _ => self.snooze_task(&id, &json!({ "until": until, "expectedVersion": expected }))?,
                },
                _ => self.complete_task(&id, Some(expected))?,
            };
            undo.push(UndoItem { patch: inverse(&before, &after), id, expected_version: after.version, snoozed });
        }
        if undo.is_empty() {
            return Err(Error::invalid_state("No changes"));
        }
        let record = Undo { token: ids::uuid(), reopen: action == "complete", items: undo };
        self.set_setting(UNDO, &serde_json::to_string(&record)?)?;
        Ok(json!({ "count": record.items.len(), "undoToken": record.token }))
    }

    pub fn inbox_undo(&self, value: &Value) -> Result<Value> {
        let mut input = Reader::new(value);
        let token = input.required("token", input::uuid);
        input.finish()?;
        self.tx(|| {
            let saved: Option<Undo> = self.setting(UNDO)?.map(|text| serde_json::from_str(&text)).transpose()?;
            let record = saved
                .filter(|record| record.token == token)
                .ok_or_else(|| Error::invalid_state("No matching batch to undo"))?;
            let count = record.items.len();
            let mut expired = 0;
            for UndoItem { id, expected_version, mut patch, snoozed } in record.items {
                let task = self.task(&id)?;
                Self::check_version(&id, task.version, Some(expected_version))?;
                let original = if record.reopen {
                    task.reminder_at.clone()
                } else {
                    patch.get("reminderAt").and_then(Value::as_str).map(str::to_string)
                };
                if let Some(at) = original.as_ref().filter(|at| **at <= self.now()) {
                    // A reminder whose time went by while the batch stood is not announced late.
                    if !self.exists(
                        "SELECT 1 FROM reminders WHERE task_id = ? AND fire_at = ? AND status IN ('submitted', 'missed', 'failed') LIMIT 1",
                        [&id, at],
                    )? {
                        patch.insert("reminderAt".into(), Value::Null);
                        expired += 1;
                    }
                }
                let current = if record.reopen { self.reopen_task(&id, Some(expected_version))? } else { task };
                if !patch.is_empty() {
                    let patch = UpdateTask::parse(&Value::Object(patch))?;
                    self.update_task(&id, &UpdateTask { expected_version: Some(current.version), ..patch })?;
                }
                if snoozed && original.is_some_and(|at| at > self.now()) {
                    self.run("UPDATE reminders SET channel = 'snoozed' WHERE task_id = ? AND status = 'pending'", [&id])?;
                }
            }
            self.run("DELETE FROM settings WHERE key = ?", [UNDO])?;
            Ok(json!({ "count": count, "expiredReminders": expired }))
        })
    }
}
