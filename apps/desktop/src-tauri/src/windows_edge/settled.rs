//! A row of the list that was just dealt with. It keeps its place until the list closes, says what
//! became of it, and can be taken back.
use super::{
    model::Task,
    postpone::{self, Moved, Plan},
    Request,
};
use serde_json::{json, Value};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    Done,
    Moved(Moved),
}

#[derive(Clone, Debug, PartialEq)]
pub struct Settled {
    /// As it was.
    pub task: Task,
    pub index: usize,
    pub outcome: Outcome,
    pub since: u64,
    pub undo: Undo,
}

impl Settled {
    /// A copy read before the change was made.
    pub fn outdates(&self, task: &Task) -> bool {
        task.id == self.task.id && task.version < self.undo.version
    }
    /// Somebody else changed it since: it is an ordinary task again.
    pub fn returned(&self, task: &Task) -> bool {
        task.id == self.task.id && task.version > self.undo.version
    }
}

pub enum Row<'data> {
    Open(&'data Task),
    Settled(&'data Settled),
}

/// How to take one change back.
#[derive(Clone, Debug, PartialEq)]
pub struct Undo {
    pub id: String,
    /// The task's version after the change.
    pub version: u64,
    way: Way,
}

#[derive(Clone, Debug, PartialEq)]
enum Way {
    Reopen,
    Restore(Value),
    /// Something dropped here by mistake goes to the Trash.
    Discard,
}

impl Undo {
    fn new(id: &str, task: &Value, way: Way) -> Self {
        Self { id: id.to_owned(), version: task["version"].as_u64().unwrap_or(0), way }
    }
    pub fn reopen(id: &str, task: &Value) -> Self {
        Self::new(id, task, Way::Reopen)
    }
    pub fn restore(id: &str, task: &Value, plan: &Plan, now: u64) -> Self {
        Self::new(id, task, Way::Restore(postpone::restore(plan, now)))
    }
    pub fn discard(task: &Value) -> Option<Self> {
        Some(Self::new(task["id"].as_str()?, task, Way::Discard))
    }

    pub fn request(&self) -> Request {
        let guard = json!({ "expectedVersion": self.version });
        let (method, path, body) = match &self.way {
            Way::Reopen => ("POST", "/reopen", guard),
            Way::Discard => ("DELETE", "", guard),
            Way::Restore(fields) => {
                let mut body = fields.clone();
                body["expectedVersion"] = json!(self.version);
                ("PATCH", "", body)
            }
        };
        Request {
            method: method.into(),
            path: format!("/tasks/{}{path}", self.id),
            body: Some(body),
            idempotency_key: None,
        }
    }
}
