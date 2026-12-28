//! A task's checklist and subtasks, and the saved templates.

use crate::{
    engine::{CreateTask, Engine},
    error::{Code, Error, Result},
    ids,
    input::{self, Reader},
    model::{related, Task},
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

const TEMPLATES: &str = "checklists.templates";
const MAX_ITEMS: usize = 100;
const MAX_SUBTASKS: usize = 50;
const MAX_TEMPLATES: usize = 50;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Item {
    id: String,
    title: String,
    checked: bool,
}
#[derive(Clone, Debug, Default)]
struct List {
    version: i64,
    items: Vec<Item>,
    subtasks: Vec<String>,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Draft {
    title: String,
    items: Vec<String>,
    subtasks: Vec<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
struct Template {
    #[serde(flatten)]
    draft: Draft,
    id: String,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Catalog {
    version: i64,
    templates: Vec<Template>,
}

fn invalid() -> Error {
    Error::internal("Stored checklist data is invalid; no changes were made")
}
/// One line of 1–500 characters.
fn line(value: &Value) -> input::Check<String> {
    let title = input::title(value)?;
    if title.contains(['\r', '\n']) {
        return Err("Invalid string: must match pattern /^[^\\r\\n]+$/".into());
    }
    Ok(title)
}
fn task_id(value: &Value) -> input::Check<String> {
    input::text(1, 100)(value)
}

impl Draft {
    fn read(input: &mut Reader, key: &'static str) -> Self {
        let Some(value) = input.raw(key) else {
            input.issue(key, "Invalid input: expected object, received undefined");
            return Self::default();
        };
        let mut inner = Reader::new(value);
        let draft = Self {
            title: inner.required("title", line),
            items: inner.required("items", input::list(0, MAX_ITEMS, line)),
            subtasks: inner.required("subtasks", input::list(0, MAX_SUBTASKS, line)),
        };
        if draft.items.is_empty() && draft.subtasks.is_empty() {
            inner.issue("", "Add at least one checklist item or subtask");
        }
        input.nested(key, inner.finish());
        draft
    }
}

/// Everything a stored row must satisfy before a client sees it; also used on restored backups.
pub(crate) fn check_row(task: &str, version: i64, items: &str, subtasks: &str) -> Result<()> {
    parse_row(task, version, items, subtasks).map(|_| ())
}
fn parse_row(task: &str, version: i64, items: &str, subtasks: &str) -> Result<List> {
    let items: Vec<Item> = serde_json::from_str(items).map_err(|_| invalid())?;
    let subtasks: Vec<String> = serde_json::from_str(subtasks).map_err(|_| invalid())?;
    let bad_item = |item: &Item| input::uuid(&json!(item.id)).is_err() || line(&json!(item.title)).as_ref() != Ok(&item.title);
    if version < 0
        || items.len() > MAX_ITEMS
        || subtasks.len() > MAX_SUBTASKS
        || items.iter().any(bad_item)
        || subtasks.iter().any(|id| task_id(&json!(id)).is_err())
    {
        return Err(invalid());
    }
    let unique = |ids: Vec<&str>| ids.len() == ids.iter().collect::<HashSet<_>>().len();
    if subtasks.iter().any(|id| id == task)
        || !unique(subtasks.iter().map(String::as_str).collect())
        || !unique(items.iter().map(|item| item.id.as_str()).collect())
    {
        return Err(Error::internal("Invalid checklist references"));
    }
    Ok(List { version, items, subtasks })
}

struct Target {
    version: i64,
    task_version: i64,
}
impl Target {
    fn read(input: &mut Reader) -> Self {
        Self {
            version: input.required("expectedVersion", input::int(0, i64::MAX)),
            task_version: input.required("expectedTaskVersion", input::int(1, i64::MAX)),
        }
    }
}

pub struct Checklists<'e>(&'e Engine);
impl Engine {
    pub fn checklists(&self) -> Checklists<'_> {
        Checklists(self)
    }
    /// The first step still open, for a notification's "next step" line.
    pub(crate) fn first_open_step(&self, task: &str) -> Option<String> {
        let items: String =
            self.one("SELECT items FROM task_checklists WHERE task_id = ?", [task], |row| row.get(0)).ok().flatten()?;
        let items: Vec<Value> = serde_json::from_str(&items).ok()?;
        let title = items.iter().find(|item| item["checked"] != true && item["title"].is_string())?["title"].as_str()?;
        Some(title.chars().take(80).collect())
    }
}

impl Checklists<'_> {
    fn catalog(&self) -> Result<Catalog> {
        let Some(stored) = self.0.setting(TEMPLATES)? else { return Ok(Catalog::default()) };
        serde_json::from_str(&stored).map_err(|_| invalid())
    }
    pub fn templates(&self) -> Result<Value> {
        Ok(json!(self.catalog()?))
    }
    pub fn change_template(&self, value: &Value) -> Result<Value> {
        let mut input = Reader::new(value);
        let action = input.required("action", input::one_of(&["save", "delete"]));
        let expected = input.required("expectedVersion", input::int(0, i64::MAX));
        let save = action == "save";
        let id = if save { input.optional("id", input::uuid) } else { Some(input.required("id", input::uuid)) };
        let draft = if save { Draft::read(&mut input, "template") } else { Draft::default() };
        input.finish()?;
        self.0.tx(|| {
            let mut catalog = self.catalog()?;
            Engine::check_version(TEMPLATES, catalog.version, Some(expected))?;
            let index = catalog.templates.iter().position(|template| Some(&template.id) == id.as_ref());
            if let (Some(id), None) = (&id, index) {
                return Err(Error::not_found("checklist template", id));
            }
            match index {
                Some(index) if save => catalog.templates[index].draft = draft,
                Some(index) => {
                    catalog.templates.remove(index);
                }
                None if catalog.templates.len() < MAX_TEMPLATES => {
                    catalog.templates.push(Template { draft, id: ids::uuid() });
                }
                None => return Err(Error::validation("Too many saved checklist templates")),
            }
            catalog.version += 1;
            self.0.set_setting(TEMPLATES, &serde_json::to_string(&catalog)?)?;
            self.0.queue("task.updated", None, related(&[("checklistTemplatesVersion", &catalog.version.to_string())]));
            Ok(json!(catalog))
        })
    }

    fn read(&self, task: &str) -> Result<List> {
        let row: Option<(i64, String, String)> =
            self.0.one("SELECT version, items, subtask_ids FROM task_checklists WHERE task_id = ?", [task], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        row.map_or_else(|| Ok(List::default()), |(version, items, subtasks)| parse_row(task, version, &items, &subtasks))
    }
    fn editable(&self, id: &str, target: &Target) -> Result<(Task, List)> {
        let task = self.0.task(id)?;
        Engine::check_version(id, task.version, Some(target.task_version))?;
        if !task.open() {
            return Err(Error::invalid_state("Reopen this task before editing its checklist"));
        }
        let list = self.read(id)?;
        Engine::check_version(&format!("checklists.task.{id}"), list.version, Some(target.version))?;
        Ok((task, list))
    }
    fn describe(&self, task: &Task, list: &List) -> Result<Value> {
        let (mut subtasks, mut missing) = (Vec::new(), Vec::new());
        for id in &list.subtasks {
            match self.0.task(id) {
                Ok(child) => subtasks.push(child),
                Err(error) if error.code == Code::NotFound => missing.push(id),
                Err(error) => return Err(error),
            }
        }
        let done = list.items.iter().filter(|item| item.checked).count()
            + subtasks.iter().filter(|child| child.status == "done").count();
        let total =
            list.items.len() + subtasks.iter().filter(|child| matches!(child.status.as_str(), "todo" | "done")).count();
        Ok(json!({
            "task": task, "version": list.version, "items": list.items, "subtasks": subtasks,
            "unavailableSubtaskIds": missing, "progress": { "done": done, "total": total },
        }))
    }
    pub fn snapshot(&self, id: &str) -> Result<Value> {
        self.0.tx(|| self.describe(&self.0.task(id)?, &self.read(id)?))
    }
    fn save(&self, task: &Task, mut list: List) -> Result<Value> {
        list.version += 1;
        self.0.run(
            "INSERT INTO task_checklists (task_id, version, items, subtask_ids) VALUES (?, ?, ?, ?)
      ON CONFLICT(task_id) DO UPDATE SET version = excluded.version, items = excluded.items, subtask_ids = excluded.subtask_ids",
            params![task.id, list.version, serde_json::to_string(&list.items)?, serde_json::to_string(&list.subtasks)?],
        )?;
        self.0.queue("task.updated", Some(&task.id), related(&[("checklistVersion", &list.version.to_string())]));
        self.describe(task, &list)
    }
    fn append(&self, task: &Task, list: &mut List, items: &[String], subtasks: &[String]) -> Result<()> {
        if list.items.len() + items.len() > MAX_ITEMS || list.subtasks.len() + subtasks.len() > MAX_SUBTASKS {
            return Err(Error::validation("Too many checklist items or subtasks"));
        }
        list.items.extend(items.iter().map(|title| Item { id: ids::uuid(), title: title.clone(), checked: false }));
        for title in subtasks {
            let child = CreateTask {
                title: title.clone(),
                project: task.project.clone(),
                timezone: Some(task.timezone.clone()),
                ..CreateTask::default()
            };
            list.subtasks.push(self.0.create_task(&child, None)?.0.id);
        }
        Ok(())
    }

    pub fn change(&self, id: &str, value: &Value) -> Result<Value> {
        const ACTIONS: &[&str] = &["add", "rename", "check", "remove", "addSubtask", "detach", "checkSubtask"];
        let mut input = Reader::new(value);
        let target = Target::read(&mut input);
        let action = input.required("action", input::one_of(ACTIONS));
        let action = action.as_str();
        let title = if matches!(action, "add" | "addSubtask" | "rename") { input.required("title", line) } else { String::new() };
        let item = match action {
            "rename" | "check" | "remove" => input.required("id", input::uuid),
            "detach" | "checkSubtask" => input.required("id", task_id),
            _ => String::new(),
        };
        let checked = matches!(action, "check" | "checkSubtask") && input.required("checked", input::boolean);
        let child_version =
            if action == "checkSubtask" { input.required("expectedChildVersion", input::int(1, i64::MAX)) } else { 0 };
        input.finish()?;
        self.0.tx(|| {
            let (task, mut list) = self.editable(id, &target)?;
            match action {
                "add" => self.append(&task, &mut list, &[title], &[])?,
                "addSubtask" => self.append(&task, &mut list, &[], &[title])?,
                "detach" | "checkSubtask" => {
                    if !list.subtasks.contains(&item) {
                        return Err(Error::not_found("subtask", &item));
                    }
                    if action == "detach" {
                        list.subtasks.retain(|id| *id != item);
                    } else {
                        let child = self.0.task(&item)?;
                        Engine::check_version(&item, child.version, Some(child_version))?;
                        match (child.status.as_str(), checked) {
                            ("todo" | "done", true) => self.0.complete_task(&item, Some(child_version))?,
                            ("todo" | "done", false) => self.0.reopen_task(&item, Some(child_version))?,
                            _ => return Err(Error::invalid_state("Subtask is not active")),
                        };
                    }
                }
                _ => {
                    let index = list
                        .items
                        .iter()
                        .position(|candidate| candidate.id == item)
                        .ok_or_else(|| Error::not_found("checklist item", &item))?;
                    match action {
                        "check" => list.items[index].checked = checked,
                        "rename" => list.items[index].title = title,
                        _ => {
                            list.items.remove(index);
                        }
                    }
                }
            }
            self.save(&task, list)
        })
    }

    /// Put a template on an existing task, or on a new one named after it.
    pub fn apply(&self, value: &Value) -> Result<Value> {
        let mut input = Reader::new(value);
        let template = Draft::read(&mut input, "template");
        let target = input.raw("target").map(|value| {
            let mut inner = Reader::new(value);
            let target = (inner.required("taskId", task_id), Target::read(&mut inner));
            input.nested("target", inner.finish());
            target
        });
        let request = input.optional("requestId", input::uuid);
        input.finish()?;
        let hash = ids::hex(&Sha256::digest(value.to_string()));
        self.0.tx(|| {
            let key = request.map(|id| format!("checklists.apply:{id}"));
            if let Some((previous, _, task)) = key.as_ref().map(|key| self.0.replayed(key)).transpose()?.flatten() {
                if previous != hash {
                    return Err(Error::new(Code::IdempotencyMismatch, "This request id has already been used"));
                }
                return self.snapshot(&task);
            }
            let (task, mut list) = match &target {
                Some((id, target)) => self.editable(id, target)?,
                None => {
                    let task = CreateTask { title: template.title.clone(), ..CreateTask::default() };
                    (self.0.create_task(&task, None)?.0, List::default())
                }
            };
            self.append(&task, &mut list, &template.items, &template.subtasks)?;
            let result = self.save(&task, list)?;
            if let Some(key) = key {
                self.0.remember_reply(&key, &hash, 200, &task.id)?;
            }
            Ok(result)
        })
    }
}
