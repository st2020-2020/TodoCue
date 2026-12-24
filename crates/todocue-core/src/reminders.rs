//! One-shot reminders: at most one pending row per task, kept in step with `reminderAt`.

use crate::{
    engine::{Engine, RESET_DELIVERY},
    error::Result,
    ids,
    input::{self, Reader},
    model::{related, Reminder, Series, Task},
    time::{iso, ms},
};
use rusqlite::{params, params_from_iter, types::Value as Sql};
use serde_json::{json, Value};

#[derive(Default, Clone, Debug)]
pub struct FailureOptions {
    /// Without it the failure is final.
    pub retry_in_ms: Option<i64>,
    pub max_attempts: Option<i64>,
    pub give_up_at: Option<String>,
}

impl Engine {
    pub(crate) fn cancel_reminders(&self, task_id: &str) -> Result<()> {
        let changed = self.run(
            "UPDATE reminders SET status = 'cancelled', updated_at = ? WHERE task_id = ? AND status = 'pending'",
            [&self.now(), task_id],
        )?;
        if changed > 0 {
            self.queue("reminder.updated", None, related(&[("taskId", task_id)]));
        }
        Ok(())
    }

    /// Make the reminders table agree with the task.
    pub(crate) fn sync_reminder(&self, task: &Task) -> Result<()> {
        let pending: Option<String> = self.one(
            "SELECT fire_at FROM reminders WHERE task_id = ? AND status = 'pending' ORDER BY created_at DESC LIMIT 1",
            [&task.id],
            |row| row.get(0),
        )?;
        let wanted = task.reminder_at.as_ref().filter(|_| task.open());
        if pending.is_some() && pending.as_ref() == wanted {
            return Ok(());
        }
        if pending.is_some() {
            self.cancel_reminders(&task.id)?;
        }
        let Some(at) = wanted else { return Ok(()) };
        // Editing an unrelated field must not re-arm a reminder that was already handled: it would
        // be announced again as missed. A changed time has a different fire_at and is not affected.
        if self.exists(
            "SELECT 1 FROM reminders WHERE task_id = ? AND fire_at = ? AND status IN ('submitted', 'missed', 'failed') LIMIT 1",
            [&task.id, at],
        )? {
            return Ok(());
        }
        let (id, now) = (ids::reminder(), self.now());
        self.run(
            "INSERT INTO reminders (id, task_id, fire_at, status, attempts, last_error, submitted_at, channel, next_attempt_at, created_at, updated_at)
         VALUES (?, ?, ?, 'pending', 0, NULL, NULL, NULL, NULL, ?, ?)",
            [&id, &task.id, at, &now, &now],
        )?;
        self.queue("reminder.updated", Some(&id), related(&[("taskId", &task.id)]));
        Ok(())
    }

    pub fn list_reminders(&self, query: &Value) -> Result<Vec<Reminder>> {
        const STATUSES: &[&str] = &["pending", "submitted", "failed", "missed", "cancelled"];
        let mut input = Reader::new(query);
        let status = input.optional("status", input::one_or_many(input::one_of(STATUSES)));
        let task = input.optional("taskId", input::string).filter(|id| !id.is_empty());
        let limit = input.optional("limit", input::query_int(1, 1000)).unwrap_or(200);
        input.finish()?;
        let mut filters = Vec::new();
        let mut values: Vec<Sql> = Vec::new();
        if let Some(status) = status {
            filters.push(format!("status IN ({})", vec!["?"; status.len()].join(",")));
            values.extend(status.into_iter().map(Sql::from));
        }
        if let Some(task) = task {
            filters.push("task_id = ?".into());
            values.push(task.into());
        }
        let filter = if filters.is_empty() { String::new() } else { format!("WHERE {}", filters.join(" AND ")) };
        values.push(limit.into());
        self.all(
            &format!("SELECT * FROM reminders {filter} ORDER BY fire_at ASC LIMIT ?"),
            params_from_iter(values),
            Reminder::from_row,
        )
    }

    /// Reminders that went out for tasks still open: what the edge bar and notch keep showing.
    pub fn unhandled_reminders(&self) -> Result<Vec<Value>> {
        self.all(
            "SELECT r.id, r.task_id, r.fire_at FROM tasks t JOIN reminders r
        ON r.task_id = t.id AND r.fire_at = t.reminder_at
      WHERE t.status = 'todo' AND r.status != 'cancelled' AND r.fire_at <= ?
        AND (r.cue_emitted_at IS NOT NULL OR r.status IN ('submitted', 'missed', 'failed'))
      ORDER BY t.priority = 'high' DESC, r.fire_at DESC, r.rowid DESC",
            [self.now()],
            |row| {
                Ok(json!({ "id": row.get::<_, String>(0)?, "taskId": row.get::<_, String>(1)?, "fireAt": row.get::<_, String>(2)? }))
            },
        )
    }

    /// When the next pending reminder wants to run, retry backoff included.
    pub fn next_reminder_ms(&self) -> Result<Option<i64>> {
        let rows: Vec<(String, Option<String>)> = self.all(
            "SELECT fire_at, next_attempt_at FROM reminders WHERE status = 'pending' ORDER BY fire_at",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let mut next = None;
        for (fire, retry) in rows {
            let fire = ms(&fire).unwrap_or(0);
            if next.is_some_and(|next| fire >= next) {
                break;
            }
            match retry.as_deref().and_then(ms) {
                None => return Ok(Some(fire)),
                Some(retry) => next = Some(next.map_or(fire.max(retry), |next: i64| next.min(fire.max(retry)))),
            }
        }
        Ok(next)
    }

    pub fn due_reminders(&self) -> Result<Vec<Reminder>> {
        let now = self.now();
        self.all(
            "SELECT * FROM reminders WHERE status = 'pending' AND fire_at <= ? AND (next_attempt_at IS NULL OR next_attempt_at <= ?)
         ORDER BY fire_at ASC",
            [&now, &now],
            Reminder::from_row,
        )
    }

    /// The in-app cue, sent once per reminder whatever the system notification does.
    pub fn emit_reminder_cue(&self, ids: &[String], late: bool) -> Result<()> {
        self.tx(|| {
            let mut fired: Vec<(String, String, String)> = Vec::new();
            for id in ids {
                let row = self.one(
                    "SELECT r.id, r.task_id, r.fire_at FROM reminders r JOIN tasks t ON t.id = r.task_id
          WHERE r.id = ? AND r.cue_emitted_at IS NULL AND r.status = 'pending'
            AND t.status = 'todo' AND t.reminder_at = r.fire_at",
                    [id],
                    |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
                )?;
                if let Some(row) = row {
                    self.run("UPDATE reminders SET cue_emitted_at = ? WHERE id = ?", [&self.now(), id])?;
                    fired.push(row);
                }
            }
            if let Some((id, task, at)) = fired.first() {
                let (count, late) = (fired.len().to_string(), late.to_string());
                self.queue(
                    "reminder.fired",
                    Some(id),
                    related(&[("taskId", task), ("count", &count), ("late", &late), ("fireAt", at)]),
                );
            }
            Ok(())
        })
    }

    /// Only a row still pending: a task completed while its notification was being handed over has
    /// already withdrawn it.
    pub fn reminder_submitted(&self, id: &str, channel: &str, status: &str) -> Result<()> {
        let now = self.now();
        let changed = self.run(
            "UPDATE reminders SET status = ?, channel = ?, submitted_at = ?, attempts = attempts + 1, last_error = NULL, updated_at = ? WHERE id = ? AND status = 'pending'",
            [status, channel, &now, &now, id],
        )?;
        if changed > 0 {
            let task: Option<String> = self.one("SELECT task_id FROM reminders WHERE id = ?", [id], |row| row.get(0))?;
            self.emit("reminder.updated", Some(id), task.and_then(|task| related(&[("taskId", &task)])));
        }
        Ok(())
    }

    pub fn reminder_failed(&self, id: &str, error: &str, opts: &FailureOptions) -> Result<()> {
        let row: Option<(String, i64, String)> =
            self.one("SELECT task_id, attempts, status FROM reminders WHERE id = ?", [id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        let Some((task, attempts, _)) = row.filter(|(_, _, status)| status == "pending") else { return Ok(()) };
        let (now, attempts) = (self.now(), attempts + 1);
        let over = opts.max_attempts.is_some_and(|max| attempts >= max) || opts.give_up_at.as_ref().is_some_and(|at| now >= *at);
        match opts.retry_in_ms.filter(|_| !over) {
            Some(delay) => self.run(
                "UPDATE reminders SET attempts = ?, last_error = ?, next_attempt_at = ?, updated_at = ? WHERE id = ?",
                params![attempts, error, iso(self.now_ms() + delay), now, id],
            )?,
            // Final: the delivery state ends too, so a later re-queue starts fresh.
            None => self.run(
                &format!(
                    "UPDATE reminders SET status = 'failed', attempts = ?, last_error = ?, next_attempt_at = NULL, updated_at = ?, {RESET_DELIVERY} WHERE id = ?"
                ),
                params![attempts, error, now, id],
            )?,
        };
        self.emit("reminder.updated", Some(id), related(&[("taskId", &task)]));
        Ok(())
    }

    /// Queue recent failures again (startup, wake, permission granted), if their task still wants them.
    pub fn requeue_failed_reminders(&self, window_ms: i64) -> Result<usize> {
        let changed = self.run(
            "UPDATE reminders SET status = 'pending', next_attempt_at = NULL, updated_at = ?
         WHERE status = 'failed' AND fire_at >= ?
           AND EXISTS (SELECT 1 FROM tasks t WHERE t.id = reminders.task_id AND t.status = 'todo' AND t.reminder_at = reminders.fire_at)",
            [self.now(), iso(self.now_ms() - window_ms)],
        )?;
        if changed > 0 {
            self.emit("reminder.updated", None, None);
        }
        Ok(changed)
    }

    /// Whether reminders are getting out, for `doctor`.
    pub fn reminder_diagnostics(&self, overdue_after_ms: i64, recent_ms: i64) -> Result<Value> {
        let count = |sql: &str, at: Option<String>| -> Result<i64> {
            Ok(self.one(sql, params_from_iter(at), |row| row.get(0))?.unwrap_or(0))
        };
        let last = self.one(
            "SELECT last_error, updated_at FROM reminders WHERE last_error IS NOT NULL AND status IN ('pending', 'failed') ORDER BY updated_at DESC LIMIT 1",
            [],
            |row| Ok(json!({ "message": row.get::<_, String>(0)?, "at": row.get::<_, String>(1)? })),
        )?;
        Ok(json!({
            "overduePending": count("SELECT COUNT(*) FROM reminders WHERE status = 'pending' AND fire_at <= ? AND deferred = 0", Some(iso(self.now_ms() - overdue_after_ms)))?,
            "retrying": count("SELECT COUNT(*) FROM reminders WHERE status = 'pending' AND last_error IS NOT NULL", None)?,
            "recentFailed": count("SELECT COUNT(*) FROM reminders WHERE status = 'failed' AND fire_at >= ?", Some(iso(self.now_ms() - recent_ms)))?,
            "lastError": last,
        }))
    }

    pub fn export(&self) -> Result<Value> {
        let tasks = self.hydrate(self.all("SELECT * FROM tasks ORDER BY created_at", [], Task::from_row)?)?;
        let series = self.all("SELECT * FROM series ORDER BY created_at", [], Series::from_row)?;
        let reminders = self.all("SELECT * FROM reminders ORDER BY created_at", [], Reminder::from_row)?;
        let rows: Vec<String> = self.all("SELECT data FROM periodic_occurrences ORDER BY scheduled_at", [], |row| row.get(0))?;
        let occurrences: Vec<Value> = rows.iter().map(|text| serde_json::from_str(text)).collect::<std::result::Result<_, _>>()?;
        Ok(json!({
            "format": "todocue-export", "version": 1, "exportedAt": self.now(), "timezone": self.timezone,
            "tasks": tasks, "series": series, "reminders": reminders, "ordering": self.ordering()?,
            "attachments": self.export_attachments()?,
            "periodicReminders": self.periodic().list(None)?,
            "periodicOccurrences": occurrences,
        }))
    }
}
