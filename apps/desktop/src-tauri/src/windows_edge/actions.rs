use super::{
    model::{utc_ms, Action, Mode, Surface, MAX_MINUTES},
    postpone::{self, Moved},
    Request,
};
use serde_json::{json, Value};

#[derive(Debug, PartialEq)]
pub struct TaskChange {
    pub id: String,
    pub version: u64,
    pub minutes: Option<u32>,
    /// Putting it off: the fields to write, and what to show once they are written.
    pub moved: Option<(Value, Moved)>,
}

pub fn custom_minutes(input: &str) -> Option<u32> {
    let text = input.trim();
    if !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse()
        .ok()
        .filter(|minutes| (1..=MAX_MINUTES).contains(minutes))
}

impl TaskChange {
    pub fn prepare(action: Action, surface: &Surface, now: u64) -> Option<Self> {
        let mut moved = None;
        let (id, version, minutes) = match action {
            Action::Complete(id, version) => (id, version, None),
            Action::Move(id, version, when) => {
                let task = surface.data.tasks.iter().find(|task| task.id == id && task.version == version)?;
                moved = Some(postpone::change(&task.plan, when, &surface.data.date, now)?);
                (id, version, None)
            }
            Action::Snooze(id, version, minutes) if (1..=MAX_MINUTES).contains(&minutes) => {
                (id, version, Some(minutes))
            }
            _ => return None,
        };
        if surface.hidden(now)
            || surface.data.privacy
            || id.is_empty()
            || version == 0
            || !id
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
        {
            return None;
        }
        let visible = match surface.mode {
            Mode::Summary if !surface.data.quiet => surface.reminder.as_ref().is_some_and(|item| {
                item.id == id && item.version == version && surface.position().is_some()
            }),
            Mode::List if minutes.is_none() => surface
                .data
                .tasks
                .iter()
                .any(|task| task.id == id && task.version == version),
            _ => false,
        };
        visible.then_some(Self {
            id,
            version,
            minutes,
            moved,
        })
    }

    pub fn request(&self) -> Request {
        if let Some((fields, _)) = &self.moved {
            let mut body = fields.clone();
            body["expectedVersion"] = json!(self.version);
            return Request {
                method: "PATCH".into(),
                path: format!("/tasks/{}", self.id),
                body: Some(body),
                idempotency_key: None,
            };
        }
        let mut body = json!({ "expectedVersion": self.version });
        let action = if let Some(minutes) = self.minutes {
            body["minutes"] = json!(minutes);
            "snooze"
        } else {
            "complete"
        };
        Request {
            method: "POST".into(),
            path: format!("/tasks/{}/{action}", self.id),
            body: Some(body),
            idempotency_key: None,
        }
    }

    pub fn accept(&self, surface: &mut Surface, response: &Value, now: u64) -> bool {
        let task = &response["body"]["task"];
        let valid = response["status"] == 200
            && task["id"] == self.id
            && task["version"]
                .as_u64()
                .is_some_and(|version| version > self.version)
            && if self.moved.is_some() {
                task["status"] == "todo"
            } else if self.minutes.is_some() {
                task["status"] == "todo" && utc_ms(&task["reminderAt"]).is_some()
            } else {
                task["status"] == "done"
            };
        if let Some((_, moved)) = self.moved.as_ref().filter(|_| valid) {
            surface.postponed(&self.id, self.version, *moved, task, now);
        } else if valid {
            surface.acknowledge(&self.id, self.version, self.minutes, task, now);
        }
        valid
    }
}
