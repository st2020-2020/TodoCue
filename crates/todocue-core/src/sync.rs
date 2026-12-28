//! Keeping several computers the same, without a server and without knowing who is online.
//!
//! Every synced item (task, series, attachment, list order, template) is a record of fields, and
//! every field remembers when it was changed and by which computer. Two copies of a record merge
//! field by field, the later change winning, so merging in any order, any number of times, gives
//! the same result everywhere. Nothing else in the engine knows about this: a change is noticed by
//! comparing a row with what the record last said (`absorb`), and a merged record is written back
//! through the same paths the app uses (`apply`). The same as `packages/engine/src/sync.ts`; the
//! reasons are in `docs/design/sync.md`.

use crate::{
    attachments, checklists,
    engine::{Engine, PRIORITIES, TRASH_RETENTION_MS},
    error::Result,
    ids,
    input::{self, Reader},
    model::{related, OrderedGroup, Rule, Series, Task},
    series::RuleInput,
    time::{self, iso, ms},
    workflow,
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};
use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

/// The value, when it was changed (ms), and the computer it was changed on.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Field(pub Value, pub i64, pub String);
pub type Data = BTreeMap<String, Field>;
/// By kind (`task`, `series`, `file`, `list`), then by id.
pub type Records = BTreeMap<String, BTreeMap<String, Data>>;
type Fields = BTreeMap<String, Value>;
type Key = (String, String);

/// Where the computers meet. The server (`todocue-server`) carries the records there and back.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Place {
    Folder { folder: String },
    Webdav { url: String, user: String, password: String },
}
/// What the API asks the server to do about syncing; each is answered with its state.
#[derive(Clone, Debug)]
pub enum Ask {
    Show,
    Run,
    Connect { place: Place, passphrase: String },
    Disconnect,
    Remove(String),
}
impl Ask {
    pub fn connect(value: &Value) -> Result<Self> {
        let mut input = Reader::new(value);
        let place = match value["kind"].as_str() {
            Some("folder") => Place::Folder { folder: input.required("folder", input::trimmed(1, 1000)) },
            Some("webdav") => Place::Webdav {
                url: input.required("url", input::trimmed(1, 500)),
                user: input.required("user", input::trimmed(0, 200)),
                password: input.required("password", input::text(0, 500)),
            },
            _ => Place::Folder { folder: String::new() },
        };
        input.required("kind", input::one_of(&["folder", "webdav"]));
        let passphrase = input.required("passphrase", input::text(8, 200));
        input.finish().map(|_| Self::Connect { place, passphrase })
    }
}

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct File {
    pub id: String,
    pub sha256: String,
}
#[derive(Debug, Default, Serialize)]
pub struct Outcome {
    /// Records that changed, here or by merging.
    pub changed: usize,
    /// Attachments other computers have and this one does not.
    pub wanted: Vec<File>,
    /// Attachments whose content is here.
    pub held: Vec<File>,
}

#[derive(Clone)]
struct Stored {
    data: Data,
    /// What the row said last time: `=` the same as the record, `-` there is none on purpose, `!`
    /// deleted for good by hand, `None` not yet written.
    local: Option<String>,
}

/// These only move forward, whoever writes later: the last reminder shown, the last day generated.
const FORWARD: [&str; 2] = ["told", "through"];
/// Put-offs remembered per task.
const MAX_LOG: usize = 50;
const TEMPLATES: &str = "checklists.templates";

fn later(name: &str, a: &Field, b: &Field) -> Field {
    let text = |field: &Field| field.0.as_str().unwrap_or("").to_string();
    let first = if FORWARD.contains(&name) && a.0 != b.0 { text(a) > text(b) } else { (a.1, &a.2) >= (b.1, &b.2) };
    if first { a.clone() } else { b.clone() }
}
pub fn merge(a: &Data, b: &Data) -> Data {
    let mut merged = a.clone();
    for (name, field) in b {
        let kept = merged.get(name).map_or_else(|| field.clone(), |mine| later(name, mine, field));
        merged.insert(name.clone(), kept);
    }
    tidy(merged)
}
/// What was deleted for good leaves nothing but the fact.
fn tidy(mut data: Data) -> Data {
    if gone_for_good(&data) {
        data.retain(|name, _| name == "gone");
    }
    data
}
/// Since when it is in the Trash.
fn gone(data: &Data) -> Option<String> {
    Some(data.get("gone")?.0["at"].as_str()?.to_string())
}
fn gone_for_good(data: &Data) -> bool {
    data.get("gone").is_some_and(|field| field.0["all"] == true)
}
fn value<'a>(data: &'a Data, name: &str) -> &'a Value {
    data.get(name).map_or(&Value::Null, |field| &field.0)
}
fn values(data: &Data) -> Fields {
    data.iter().map(|(name, field)| (name.clone(), field.0.clone())).collect()
}
fn same_fields(a: &Fields, b: &Fields, except: &str) -> bool {
    let names: BTreeSet<&String> = a.keys().chain(b.keys()).collect();
    names.into_iter().filter(|name| !FORWARD.contains(&name.as_str()) && *name != except).all(|name| at(a, name) == at(b, name))
}
fn at<'a>(fields: &'a Fields, name: &str) -> &'a Value {
    fields.get(name).unwrap_or(&Value::Null)
}
fn text(value: &Value) -> Option<String> {
    value.as_str().map(str::to_string)
}

pub struct SyncStore<'e>(pub &'e Engine);
impl Engine {
    pub fn sync(&self) -> SyncStore<'_> {
        SyncStore(self)
    }
}

impl SyncStore<'_> {
    /// Note what changed here, merge what the others say, and bring the database in line.
    pub fn exchange(&self, me: &str, others: &[Records]) -> Result<Outcome> {
        self.0.tx(|| {
            let mut round = Round::load(self.0, me)?;
            round.absorb()?;
            for records in others {
                round.merge(records);
            }
            round.apply()?;
            let changed = round.save()?;
            let (wanted, held) = self.files()?;
            Ok(Outcome { changed, wanted, held })
        })
    }

    /// Records changed after `since`, how many, and the latest revision; with `by`, only those that
    /// computer had a hand in.
    pub fn records(&self, since: i64, by: Option<&str>) -> Result<(Records, usize, i64)> {
        let rows: Vec<(String, String, String)> = self.0.all(
            "SELECT kind, id, data FROM sync_records WHERE rev > ? ORDER BY kind, id",
            [since],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let (mut records, mut count) = (Records::new(), 0);
        for (kind, id, data) in rows {
            let data: Data = serde_json::from_str(&data)?;
            if by.is_none_or(|by| data.values().any(|field| field.2 == by)) {
                records.entry(kind).or_default().insert(id, data);
                count += 1;
            }
        }
        Ok((records, count, latest(self.0)?))
    }

    /// The latest revision; 0 in a database that has never synced.
    pub fn rev(&self) -> Result<i64> {
        latest(self.0)
    }

    /// Forget everything about syncing; the tasks stay.
    pub fn reset(&self) -> Result<()> {
        self.0.run("DELETE FROM sync_records", [])?;
        Ok(())
    }

    pub fn content(&self, id: &str) -> Result<Option<Vec<u8>>> {
        self.0.one(
            "SELECT content FROM attachments WHERE id = ?1 UNION ALL SELECT content FROM trash_attachments WHERE id = ?1",
            [id],
            |row| row.get(0),
        )
    }

    /// An attachment that has arrived. False when it is no longer wanted.
    pub fn store(&self, id: &str, content: &[u8]) -> Result<bool> {
        let engine = self.0;
        engine.tx(|| {
            let data: Option<String> =
                engine.one("SELECT data FROM sync_records WHERE kind = 'file' AND id = ?", [id], |row| row.get(0))?;
            let data: Data = data.map(|data| serde_json::from_str(&data)).transpose()?.unwrap_or_default();
            let meta = value(&data, "meta");
            let fits = meta["size"].as_i64() == Some(content.len() as i64) && content.len() <= attachments::MAX_BYTES;
            if gone(&data).is_some() || !fits || self.content(id)?.is_some() {
                return Ok(false);
            }
            let task = meta["task"].as_str().unwrap_or("");
            let Some(live) = place(engine, task)? else { return Ok(false) };
            engine.run(
                &format!(
                    "INSERT INTO {}attachments (id, task_id, name, media_type, size, sha256, content, created_at)
        VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                    if live { "" } else { "trash_" }
                ),
                params![
                    id,
                    task,
                    text(&meta["name"]),
                    text(&meta["type"]),
                    meta["size"].as_i64(),
                    text(&meta["sha256"]),
                    content,
                    text(&meta["at"])
                ],
            )?;
            engine.run("UPDATE sync_records SET local = '=' WHERE kind = 'file' AND id = ?", [id])?;
            if live {
                engine.queue("task.updated", Some(task), None);
            }
            Ok(true)
        })
    }

    fn files(&self) -> Result<(Vec<File>, Vec<File>)> {
        let rows: Vec<(String, String)> =
            self.0.all("SELECT id, data FROM sync_records WHERE kind = 'file'", [], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let (mut wanted, mut held) = (Vec::new(), Vec::new());
        for (id, data) in rows {
            let data: Data = serde_json::from_str(&data)?;
            let meta = value(&data, "meta");
            let (Some(sha256), None) = (text(&meta["sha256"]), gone(&data)) else { continue };
            let here = self.0.exists(
                "SELECT 1 FROM attachments WHERE id = ?1 UNION ALL SELECT 1 FROM trash_attachments WHERE id = ?1",
                [&id],
            )?;
            if here {
                held.push(File { id, sha256 });
            } else if place(self.0, meta["task"].as_str().unwrap_or(""))?.is_some() {
                wanted.push(File { id, sha256 });
            }
        }
        Ok((wanted, held))
    }
}

fn latest(engine: &Engine) -> Result<i64> {
    Ok(engine.one("SELECT coalesce(max(rev), 0) FROM sync_records", [], |row| row.get(0))?.unwrap_or(0))
}
/// `Some(true)` among the tasks, `Some(false)` in the Trash.
fn place(engine: &Engine, task: &str) -> Result<Option<bool>> {
    if engine.exists("SELECT 1 FROM tasks WHERE id = ?", [task])? {
        return Ok(Some(true));
    }
    Ok(engine.exists("SELECT 1 FROM trash_tasks WHERE id = ?", [task])?.then_some(false))
}
fn templates(engine: &Engine) -> Result<(i64, Value)> {
    let raw = engine.setting(TEMPLATES)?.map(|raw| serde_json::from_str::<Value>(&raw)).transpose()?.unwrap_or_default();
    let list = if raw["templates"].is_array() { raw["templates"].clone() } else { json!([]) };
    Ok((raw["version"].as_i64().unwrap_or(0), list))
}

/// One exchange.
struct Round<'e> {
    engine: &'e Engine,
    me: String,
    now: i64,
    rev: i64,
    stored: HashMap<Key, Stored>,
    /// Records touched in this exchange, still to be saved.
    touched: BTreeMap<Key, Stored>,
}
fn key(kind: &str, id: &str) -> Key {
    (kind.into(), id.into())
}

impl Round<'_> {
    fn load<'e>(engine: &'e Engine, me: &str) -> Result<Round<'e>> {
        let rows: Vec<(String, String, String, Option<String>)> = engine.all(
            "SELECT kind, id, data, local FROM sync_records",
            [],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        let mut stored = HashMap::with_capacity(rows.len());
        for (kind, id, data, local) in rows {
            stored.insert((kind, id), Stored { data: serde_json::from_str(&data)?, local });
        }
        Ok(Round { engine, me: me.into(), now: engine.now_ms(), rev: latest(engine)? + 1, stored, touched: BTreeMap::new() })
    }
    fn get(&self, key: &Key) -> Option<&Stored> {
        self.touched.get(key).or_else(|| self.stored.get(key))
    }

    // ---- noticing ------------------------------------------------------------------------------

    /// What was changed on this computer since the last time gets this computer's stamp.
    fn absorb(&mut self) -> Result<()> {
        let rows = self.project(None)?;
        let mut seen = HashSet::with_capacity(rows.len());
        for (key, (fields, stamp)) in rows {
            let record = self.stored.get(&key);
            let base = match record.map(|record| (record, record.local.as_deref())) {
                None | Some((_, None | Some("-"))) => Fields::new(),
                Some((record, Some("="))) => values(&record.data),
                Some((_, Some(local))) => serde_json::from_str(local).unwrap_or_default(),
            };
            let mut data = record.map(|record| record.data.clone()).unwrap_or_default();
            let mut changed = record.is_none();
            let names: BTreeSet<String> = fields.keys().chain(base.keys()).cloned().collect();
            for name in names {
                let (value, before) = (at(&fields, &name), data.get(&name));
                if FORWARD.contains(&name.as_str()) {
                    let old = before.and_then(|field| field.0.as_str()).unwrap_or("");
                    if value.as_str().unwrap_or("") <= old {
                        continue;
                    }
                } else if record.is_some() && value == at(&base, &name) {
                    continue;
                }
                let when = if record.is_some() { self.now.max(before.map_or(0, |field| field.1) + 1) } else { stamp };
                data.insert(name, Field(value.clone(), when, self.me.clone()));
                changed = true;
            }
            if changed {
                self.touched.insert(key.clone(), Stored { data, local: Some("=".into()) });
            }
            seen.insert(key);
        }
        let missing: Vec<Key> = self.stored.keys().filter(|key| !seen.contains(*key)).cloned().collect();
        for key in missing {
            self.missing(key)?;
        }
        Ok(())
    }

    /// A record without a row: deleted for good, cleared out by time, or taken away by restoring a backup.
    fn missing(&mut self, key: Key) -> Result<()> {
        let Stored { mut data, local } = self.stored[&key].clone();
        let Some(local) = local.filter(|_| !gone_for_good(&data)) else { return Ok(()) };
        let since = gone(&data);
        let stamp = self.now.max(data.get("gone").map_or(0, |field| field.1) + 1);
        if key.0 == "task" {
            let expired = since.as_deref().and_then(ms).is_some_and(|at| at + TRASH_RETENTION_MS <= self.now);
            if expired {
                // The same on every computer, and just after the deletion: a restore on another one still wins.
                let Field(_, at, by) = data["gone"].clone();
                data.insert("gone".into(), Field(json!({ "at": since, "all": true }), at + 1, by));
            } else if local != "-" {
                let at = since.clone().unwrap_or_else(|| iso(self.now));
                let value = if since.is_some() || local == "!" { json!({ "at": at, "all": true }) } else { json!({ "at": at }) };
                data.insert("gone".into(), Field(value, stamp, self.me.clone()));
            } else {
                return Ok(());
            }
        } else if key.0 == "file" && local != "-" {
            // Taken off a task that is still here. When the task itself went, the task's record says so.
            if place(self.engine, value(&data, "meta")["task"].as_str().unwrap_or(""))?.is_some() {
                data.insert("gone".into(), Field(json!({ "at": iso(self.now), "all": true }), stamp, self.me.clone()));
            }
        } else {
            return Ok(());
        }
        self.touched.insert(key, Stored { data: tidy(data), local: Some("-".into()) });
        Ok(())
    }

    /// Every row as the fields of its record; with `only`, just these tasks.
    fn project(&self, only: Option<&[&str]>) -> Result<BTreeMap<Key, (Fields, i64)>> {
        let engine = self.engine;
        let pick = only.map(serde_json::to_string).transpose()?;
        let within = |column: &str| format!("(?1 IS NULL OR {column} IN (SELECT value FROM json_each(?1)))");
        let mut out = BTreeMap::new();
        for prefix in ["", "trash_"] {
            let filter = within("task_id");
            let mut origins: HashMap<String, Value> = engine
                .all(&format!("SELECT task_id, origin, created_at, pending FROM {prefix}task_origins WHERE {filter}"), [&pick], |row| {
                    Ok((row.get(0)?, json!([row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, i64>(3)? == 1])))
                })?
                .into_iter()
                .collect();
            let steps: Vec<(String, String, String)> = engine.all(
                &format!("SELECT task_id, items, subtask_ids FROM {prefix}task_checklists WHERE {filter}"),
                [&pick],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
            )?;
            let mut lists = HashMap::new();
            for (task, items, subtasks) in steps {
                let list: [Vec<Value>; 2] = [serde_json::from_str(&items)?, serde_json::from_str(&subtasks)?];
                if list.iter().any(|part| !part.is_empty()) {
                    lists.insert(task, json!(list));
                }
            }
            let workflows = if prefix.is_empty() { "task_workflows" } else { "trash_workflows" };
            let texts: Vec<(String, String)> =
                engine.all(&format!("SELECT task_id, context FROM {workflows} WHERE {filter}"), [&pick], |row| Ok((row.get(0)?, row.get(1)?)))?;
            let mut contexts = HashMap::new();
            for (task, context) in texts {
                let context: Map<String, Value> = serde_json::from_str(&context)?;
                if !context.is_empty() {
                    contexts.insert(task, Value::Object(context));
                }
            }
            let counts: Vec<(String, i64)> = engine.all(
                &format!("SELECT task_id, planner_deferrals FROM {prefix}task_stats WHERE planner_deferrals > 0 AND {filter}"),
                [&pick],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?;
            let mut logs: HashMap<String, Vec<Value>> = HashMap::new();
            for (task, entry) in engine.all(
                &format!("SELECT task_id, at, from_day, to_day FROM {prefix}task_deferrals WHERE {filter} ORDER BY rowid"),
                [&pick],
                |row| Ok((row.get::<_, String>(0)?, json!([row.get::<_, String>(1)?, row.get::<_, String>(2)?, row.get::<_, String>(3)?]))),
            )? {
                logs.entry(task).or_default().push(entry);
            }
            let mut put_off: HashMap<String, Value> = counts
                .into_iter()
                .map(|(task, count)| {
                    let log = logs.remove(&task).unwrap_or_default();
                    let recent = log[log.len().saturating_sub(MAX_LOG)..].to_vec();
                    (task, json!([count, recent]))
                })
                .collect();
            let mut told: HashMap<String, String> = engine
                .all(
                    &format!(
                        "SELECT task_id, max(fire_at) FROM {prefix}reminders WHERE status IN ('submitted', 'missed') AND {filter} GROUP BY task_id"
                    ),
                    [&pick],
                    |row| Ok((row.get(0)?, row.get(1)?)),
                )?
                .into_iter()
                .collect();
            let deleted = if prefix.is_empty() { "NULL" } else { "deleted_at" };
            let rows = engine.all(&format!("SELECT *, {deleted} AS gone_at FROM {prefix}tasks WHERE {}", within("id")), [&pick], |row| {
                Ok((Task::from_row(row)?, row.get::<_, Option<String>>("gone_at")?))
            })?;
            for (t, gone_at) in rows {
                let mut fields: Fields = [
                    ("made", json!(t.created_at)),
                    ("title", json!(t.title)),
                    ("notes", json!(t.notes)),
                    ("project", json!(t.project)),
                    ("priority", json!(t.priority)),
                    ("estimate", json!(t.estimate_minutes)),
                    ("plan", json!([t.scheduled_date, t.scheduled_at, t.timezone])),
                    ("due", json!([t.due_date, t.due_at])),
                    ("remind", json!(t.reminder_at)),
                    ("status", json!([t.status, t.completed_at])),
                    ("series", t.series_id.as_ref().map_or(Value::Null, |series| json!([series, t.occurrence_date]))),
                ]
                .into_iter()
                .map(|(name, value)| (name.to_string(), value))
                .collect();
                let mut add = |name: &str, value: Option<Value>| value.map(|value| fields.insert(name.into(), value));
                add("origin", origins.remove(&t.id));
                add("steps", lists.remove(&t.id));
                add("context", contexts.remove(&t.id));
                add("later", put_off.remove(&t.id));
                add("told", told.remove(&t.id).map(Value::String));
                add("gone", gone_at.map(|at| json!({ "at": at })));
                // An instance nobody has touched says nothing new: the others make the same one
                // themselves, perhaps after this one was already done elsewhere.
                let untouched = t.series_id.is_some() && t.version == 1 && t.open();
                let stamp = if untouched { 0 } else { ms(&t.updated_at).unwrap_or(0) };
                out.insert(key("task", &t.id), (fields, stamp));
            }
        }
        if only.is_some() {
            return Ok(out);
        }
        for s in engine.all("SELECT * FROM series", [], Series::from_row)? {
            let mut fields = Fields::from([
                ("made".into(), json!(s.created_at)),
                ("body".into(), body_of(&s)),
                ("status".into(), json!([s.status, s.stopped_at])),
            ]);
            if let Some(through) = &s.generated_through {
                fields.insert("through".into(), json!(through));
            }
            out.insert(key("series", &s.id), (fields, ms(&s.updated_at).unwrap_or(0)));
        }
        for prefix in ["", "trash_"] {
            let files: Vec<(String, Value, String)> = engine.all(
                &format!("SELECT id, task_id, name, media_type, size, sha256, created_at FROM {prefix}attachments"),
                [],
                |row| {
                    let at: String = row.get(6)?;
                    let meta = json!({ "task": row.get::<_, String>(1)?, "name": row.get::<_, String>(2)?, "type": row.get::<_, String>(3)?,
                        "size": row.get::<_, i64>(4)?, "sha256": row.get::<_, String>(5)?, "at": at });
                    Ok((row.get(0)?, meta, at))
                },
            )?;
            for (id, meta, at) in files {
                out.insert(key("file", &id), (Fields::from([("meta".into(), meta)]), ms(&at).unwrap_or(0)));
            }
        }
        let (groups, (_, templates)) = (engine.ordering()?.groups, templates(engine)?);
        for (id, list) in [("order", json!(groups)), ("templates", templates)] {
            let key = key("list", id);
            if list.as_array().is_some_and(|list| !list.is_empty()) || self.stored.contains_key(&key) {
                out.insert(key, (Fields::from([("value".into(), list)]), 0));
            }
        }
        Ok(out)
    }

    // ---- merging and writing back --------------------------------------------------------------

    fn merge(&mut self, records: &Records) {
        for (kind, entries) in records {
            for (id, theirs) in entries {
                let key = key(kind, id);
                let mine = self.get(&key);
                let data = mine.map_or_else(|| tidy(theirs.clone()), |mine| merge(&mine.data, theirs));
                if mine.is_none_or(|mine| mine.data != data) {
                    let local = mine.and_then(|mine| mine.local.clone());
                    self.touched.insert(key, Stored { data, local });
                }
            }
        }
    }
    fn touched(&self, kind: &str) -> Vec<String> {
        self.touched.keys().filter(|key| key.0 == kind).map(|key| key.1.clone()).collect()
    }
    fn data(&self, kind: &str, id: &str) -> Data {
        self.touched[&key(kind, id)].data.clone()
    }
    fn mark(&mut self, kind: &str, id: &str, local: &str) {
        if let Some(record) = self.touched.get_mut(&key(kind, id)) {
            record.local = Some(local.into());
        }
    }

    fn apply(&mut self) -> Result<()> {
        // Whatever could not be written last time is tried again: what it needs may have arrived.
        for (key, record) in &self.stored {
            if record.local.is_none() && !self.touched.contains_key(key) {
                self.touched.insert(key.clone(), record.clone());
            }
        }
        let mut stopped = Vec::new();
        for id in self.touched("series") {
            if self.apply_series(&id)? {
                stopped.push(id);
            }
        }
        for id in self.touched("task") {
            self.apply_task(&id)?;
        }
        for id in stopped {
            self.cancel_left(&id)?;
        }
        for id in self.touched("file") {
            self.apply_file(&id)?;
        }
        for id in self.touched("list") {
            self.apply_list(&id)?;
        }
        // Compare the rows as they came out, so that nothing written here looks like a change next time.
        let tasks = self.touched("task");
        let tasks: Vec<&str> = tasks.iter().map(String::as_str).collect();
        for (key, (fields, _)) in self.project(Some(&tasks))? {
            let record = self.touched.get_mut(&key).expect("projected only these");
            let same = same_fields(&fields, &values(&record.data), "");
            record.local = Some(if same { "=".into() } else { serde_json::to_string(&fields)? });
        }
        Ok(())
    }

    /// True when this is what stopped it.
    fn apply_series(&mut self, id: &str) -> Result<bool> {
        let data = self.data("series", id);
        let current = self.engine.one("SELECT * FROM series WHERE id = ?", [id], Series::from_row)?;
        let Some(mut series) = series_of(id, &data, &self.engine.now()) else { return Ok(false) };
        self.mark("series", id, "=");
        if let Some(current) = &current {
            series.version = current.version;
            let plain = |series: &Series| Series { updated_at: String::new(), ..series.clone() };
            if plain(&series) == plain(current) {
                return Ok(false);
            }
        }
        series.version += 1;
        self.engine.save_series(&series, current.is_none())?;
        self.engine.queue(if current.is_some() { "series.updated" } else { "series.created" }, Some(id), None);
        Ok(series.status == "stopped" && current.is_none_or(|current| current.status != "stopped"))
    }
    /// Stopping cancelled the instances the other computer knew; the ones only made here are left.
    fn cancel_left(&self, series: &str) -> Result<()> {
        let left: Vec<String> = self.engine.all(
            "SELECT id FROM tasks WHERE series_id = ? AND status = 'todo' AND version = 1 AND occurrence_date > ?",
            [series, &self.engine.today()],
            |row| row.get(0),
        )?;
        for id in left.iter().filter(|id| !self.touched.contains_key(&key("task", id))) {
            self.engine.cancel_task(id, None)?;
        }
        Ok(())
    }

    fn apply_task(&mut self, id: &str) -> Result<()> {
        let (engine, data) = (self.engine, self.data("task", id));
        let (since, mut here) = (gone(&data), place(engine, id)?);
        if since.is_some() {
            self.mark("task", id, "-");
        }
        if gone_for_good(&data) {
            if here == Some(true) {
                engine.delete_task(id, None)?;
            }
            if here.is_some() {
                engine.purge_deleted(id)?;
            }
            return Ok(());
        }
        // Deleted before this computer ever saw it: it can still be brought back from here.
        let expired = |at: &str| ms(at).is_none_or(|at| at + TRASH_RETENTION_MS <= self.now);
        if here.is_none() && since.as_deref().is_some_and(expired) {
            return Ok(());
        }
        let Some(task) = task_of(id, &data, &engine.timezone) else { return Ok(()) };
        if let Some(series) = &task.series_id {
            if !engine.exists("SELECT 1 FROM series WHERE id = ?", [series])? {
                return Ok(());
            }
            let twin: Option<String> = engine.one(
                "SELECT id FROM tasks WHERE series_id = ? AND occurrence_date = ? AND id <> ?",
                params![series, task.occurrence_date, id],
                |row| row.get(0),
            )?;
            if let Some(twin) = twin {
                return if since.is_none() { self.unite(id, &twin) } else { Ok(()) };
            }
        }
        // On its way to the Trash, or there already: written only when something else changed as well.
        let settled = since.is_some() && here.is_some() && {
            let row = self.project(Some(&[id]))?;
            same_fields(&row[&key("task", id)].0, &values(&data), "gone")
        };
        if !settled {
            self.write_task(task, &data, here)?;
            here = Some(true);
        }
        match since {
            None => self.mark("task", id, "="),
            Some(since) => {
                if here == Some(true) {
                    engine.delete_task(id, None)?;
                }
                engine.run("UPDATE trash_tasks SET deleted_at = ? WHERE id = ?", [&since, id])?;
            }
        }
        Ok(())
    }

    fn write_task(&self, mut task: Task, data: &Data, here: Option<bool>) -> Result<()> {
        let (engine, id) = (self.engine, task.id.clone());
        if here == Some(false) {
            let version = engine.one("SELECT version FROM trash_tasks WHERE id = ?", [&id], |row| row.get(0))?.unwrap_or(0);
            engine.restore_task(&id, version)?;
        }
        task.updated_at = engine.now();
        match engine.one("SELECT * FROM tasks WHERE id = ?", [&id], Task::from_row)? {
            None => {
                engine.insert_task(&task)?;
                engine.queue("task.created", Some(&id), Engine::series_related(&task));
            }
            Some(before) => {
                task.version = before.version;
                if (Task { updated_at: String::new(), ..task.clone() }) != (Task { updated_at: String::new(), ..before }) {
                    engine.write_task(&mut task)?;
                }
                engine.queue("task.updated", Some(&id), None);
            }
        }
        self.write_extras(&id, data)?;
        self.write_told(&task, value(data, "told").as_str())?;
        engine.sync_reminder(&task)
    }

    /// Two computers made the same instance under different ids (before ids were derived). One id
    /// stays, with both sides' changes.
    fn unite(&mut self, id: &str, twin: &str) -> Result<()> {
        let (winner, loser) = if id < twin { (id, twin) } else { (twin, id) };
        let other = self.get(&key("task", twin)).map(|record| record.data.clone()).unwrap_or_default();
        let merged = merge(&self.data("task", id), &other);
        let end = Field(json!({ "at": iso(self.now), "all": true }), self.now, self.me.clone());
        self.touched.insert(key("task", loser), Stored { data: Data::from([("gone".into(), end)]), local: Some("-".into()) });
        self.touched.insert(key("task", winner), Stored { data: merged, local: None });
        if place(self.engine, loser)?.is_some() {
            self.engine.delete_task(loser, None)?;
            self.engine.purge_deleted(loser)?;
        }
        self.apply_task(winner)
    }

    fn write_extras(&self, id: &str, data: &Data) -> Result<()> {
        let engine = self.engine;
        let origin = value(data, "origin");
        if let (Some(by), Some(at)) = (origin[0].as_str(), origin[1].as_str()) {
            engine.run(
                "INSERT OR REPLACE INTO task_origins (task_id, origin, created_at, pending) VALUES (?, ?, ?, ?)",
                params![id, by, at, origin[2] == true],
            )?;
        }
        let part = |index: usize| {
            let part = &value(data, "steps")[index];
            if part.is_array() { part.clone() } else { json!([]) }
        };
        let (items, subtasks) = (part(0), part(1));
        let before: Option<(i64, String, String)> = engine.one(
            "SELECT version, items, subtask_ids FROM task_checklists WHERE task_id = ?",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let version = before.as_ref().map_or(0, |before| before.0) + 1;
        let old = before.map_or_else(|| ("[]".into(), "[]".into()), |(_, items, subtasks)| (items, subtasks));
        let differs = serde_json::from_str::<Value>(&old.0)? != items || serde_json::from_str::<Value>(&old.1)? != subtasks;
        let (items, subtasks) = (items.to_string(), subtasks.to_string());
        if differs && checklists::check_row(id, version, &items, &subtasks).is_ok() {
            engine.run(
                "INSERT INTO task_checklists (task_id, version, items, subtask_ids) VALUES (?, ?, ?, ?)
        ON CONFLICT(task_id) DO UPDATE SET version = excluded.version, items = excluded.items, subtask_ids = excluded.subtask_ids",
                params![id, version, items, subtasks],
            )?;
        }
        let kept: Option<(i64, String)> =
            engine.one("SELECT version, context FROM task_workflows WHERE task_id = ?", [id], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let old = kept.as_ref().map(|kept| serde_json::from_str(&kept.1)).transpose()?.unwrap_or_else(|| json!({}));
        let (context, none) = (value(data, "context"), json!({}));
        let context = workflow::context(if context.is_object() { context } else { &none });
        if let Some(context) = context.ok().filter(|context| *context != old) {
            engine.run(
                "INSERT INTO task_workflows (task_id, version, context, wait_data) VALUES (?, ?, ?, NULL)
        ON CONFLICT(task_id) DO UPDATE SET version = excluded.version, context = excluded.context",
                params![id, kept.map_or(0, |kept| kept.0) + 1, context.to_string()],
            )?;
        }
        // Writing the new day above counted a put-off of its own; the record knows how many there were.
        let put_off = value(data, "later");
        match put_off[0].as_i64().filter(|count| *count > 0) {
            Some(count) => engine.run(
                "INSERT INTO task_stats (task_id, planner_deferrals) VALUES (?, ?) ON CONFLICT(task_id) DO UPDATE SET planner_deferrals = excluded.planner_deferrals",
                params![id, count],
            )?,
            None => engine.run("UPDATE task_stats SET planner_deferrals = 0 WHERE task_id = ?", [id])?,
        };
        engine.run("DELETE FROM task_deferrals WHERE task_id = ?", [id])?;
        for entry in put_off[1].as_array().into_iter().flatten() {
            if let (Some(at), Some(from), Some(to)) = (entry[0].as_str(), entry[1].as_str(), entry[2].as_str()) {
                engine.run("INSERT INTO task_deferrals (task_id, at, from_day, to_day) VALUES (?, ?, ?, ?)", [id, at, from, to])?;
            }
        }
        Ok(())
    }

    /// A reminder already shown on another computer is not shown again on this one.
    fn write_told(&self, task: &Task, told: Option<&str>) -> Result<()> {
        let (engine, Some(told)) = (self.engine, told) else { return Ok(()) };
        let now = engine.now();
        let settled = engine.run(
            "UPDATE reminders SET status = 'submitted', submitted_at = ?1, channel = 'sync', updated_at = ?1 WHERE task_id = ?2 AND status = 'pending' AND fire_at <= ?3",
            [now.as_str(), &task.id, told],
        )?;
        let missing = task.reminder_at.as_deref().filter(|at| *at <= told).map(|at| {
            engine
                .exists(
                    "SELECT 1 FROM reminders WHERE task_id = ? AND fire_at = ? AND status IN ('submitted', 'missed', 'failed')",
                    [&task.id, at],
                )
                .map(|known| (!known).then_some(at))
        });
        let missing = missing.transpose()?.flatten();
        if let Some(at) = missing {
            engine.run(
                "INSERT INTO reminders (id, task_id, fire_at, status, attempts, last_error, submitted_at, channel, next_attempt_at, created_at, updated_at)
        VALUES (?1, ?2, ?3, 'submitted', 0, NULL, ?4, 'sync', NULL, ?4, ?4)",
                [ids::reminder().as_str(), &task.id, at, &now],
            )?;
        }
        if settled > 0 || missing.is_some() {
            engine.queue("reminder.updated", None, related(&[("taskId", &task.id)]));
        }
        Ok(())
    }

    fn apply_file(&mut self, id: &str) -> Result<()> {
        let engine = self.engine;
        let here = engine.sync().content(id)?.is_some();
        if gone(&self.data("file", id)).is_none() {
            if here {
                self.mark("file", id, "=");
            }
            return Ok(());
        }
        if here {
            let owner: Option<String> = engine.one("SELECT task_id FROM attachments WHERE id = ?", [id], |row| row.get(0))?;
            engine.run("DELETE FROM attachments WHERE id = ?", [id])?;
            engine.run("DELETE FROM trash_attachments WHERE id = ?", [id])?;
            if let Some(owner) = owner {
                engine.queue("task.updated", Some(&owner), None);
            }
        }
        self.mark("file", id, "-");
        Ok(())
    }

    fn apply_list(&mut self, id: &str) -> Result<()> {
        let engine = self.engine;
        let list = value(&self.data("list", id), "value").clone();
        match id {
            "order" => {
                let Ok(groups) = serde_json::from_value::<Vec<OrderedGroup>>(list) else { return Ok(()) };
                if groups != engine.ordering()?.groups {
                    engine.run(
                        "UPDATE list_ordering SET groups = ?, revision = revision + 1, undo = NULL WHERE singleton = 1",
                        [serde_json::to_string(&groups)?],
                    )?;
                    engine.queue("task.updated", None, None);
                }
            }
            "templates" if list.is_array() => {
                let (version, before) = templates(engine)?;
                if list != before {
                    let next = (version + 1).to_string();
                    engine.set_setting(TEMPLATES, &json!({ "version": version + 1, "templates": list }).to_string())?;
                    engine.queue("task.updated", None, related(&[("checklistTemplatesVersion", &next)]));
                }
            }
            _ => return Ok(()),
        }
        self.mark("list", id, "=");
        Ok(())
    }

    fn save(self) -> Result<usize> {
        let mut changed = 0;
        for (key, record) in &self.touched {
            let before = self.stored.get(key);
            if let Some(before) = before.filter(|before| before.data == record.data) {
                if before.local != record.local {
                    self.engine.run("UPDATE sync_records SET local = ? WHERE kind = ? AND id = ?", params![record.local, key.0, key.1])?;
                }
                continue;
            }
            self.engine.run(
                "INSERT INTO sync_records (kind, id, data, local, rev) VALUES (?, ?, ?, ?, ?)
      ON CONFLICT(kind, id) DO UPDATE SET data = excluded.data, local = excluded.local, rev = excluded.rev",
                params![key.0, key.1, serde_json::to_string(&record.data)?, record.local, self.rev],
            )?;
            changed += 1;
        }
        Ok(changed)
    }
}

fn body_of(s: &Series) -> Value {
    json!({
        "title": s.title, "notes": s.notes, "project": s.project, "priority": s.priority, "estimateMinutes": s.estimate_minutes,
        "rule": s.rule, "scheduledTime": s.scheduled_time, "reminderTime": s.reminder_time, "timezone": s.timezone,
        "startDate": s.start_date, "endDate": s.end_date,
    })
}
/// `None` when something is missing or makes no sense: it is left alone until a newer record comes.
fn series_of(id: &str, data: &Data, now: &str) -> Option<Series> {
    let (body, status) = (value(data, "body"), value(data, "status"));
    let rule: Rule = serde_json::from_value(body["rule"].clone()).ok()?;
    let series = Series {
        id: id.into(),
        title: text(&body["title"])?,
        notes: text(&body["notes"]),
        project: text(&body["project"]),
        priority: text(&body["priority"])?,
        estimate_minutes: body["estimateMinutes"].as_i64(),
        rule,
        scheduled_time: text(&body["scheduledTime"]),
        reminder_time: text(&body["reminderTime"]),
        timezone: text(&body["timezone"])?,
        start_date: text(&body["startDate"])?,
        end_date: text(&body["endDate"]),
        status: text(&status[0]).unwrap_or_else(|| "active".into()),
        stopped_at: text(&status[1]),
        generated_through: text(value(data, "through")),
        version: 0,
        created_at: text(value(data, "made"))?,
        updated_at: now.into(),
    };
    let clocks = [&series.scheduled_time, &series.reminder_time];
    let dates = [Some(&series.start_date), series.end_date.as_ref(), series.generated_through.as_ref()];
    let sound = RuleInput::check(&series.rule).is_ok()
        && PRIORITIES.contains(&series.priority.as_str())
        && matches!(series.status.as_str(), "active" | "stopped")
        && time::assert_timezone(&series.timezone).is_ok()
        && clocks.into_iter().flatten().all(|clock| input::clock(&json!(clock)).is_ok())
        && dates.into_iter().flatten().all(|date| time::valid_date(date))
        && instants([series.stopped_at.as_ref(), Some(&series.created_at)]);
    sound.then_some(series)
}
fn task_of(id: &str, data: &Data, timezone: &str) -> Option<Task> {
    let (plan, due, status, series) = (value(data, "plan"), value(data, "due"), value(data, "status"), value(data, "series"));
    let made = text(value(data, "made"))?;
    let task = Task {
        id: id.into(),
        title: text(value(data, "title"))?,
        notes: text(value(data, "notes")),
        project: text(value(data, "project")),
        priority: text(value(data, "priority")).unwrap_or_else(|| "none".into()),
        estimate_minutes: value(data, "estimate").as_i64(),
        scheduled_date: text(&plan[0]),
        scheduled_at: text(&plan[1]),
        timezone: text(&plan[2]).unwrap_or_else(|| timezone.into()),
        due_date: text(&due[0]),
        due_at: text(&due[1]),
        reminder_at: text(value(data, "remind")),
        status: text(&status[0]).unwrap_or_else(|| "todo".into()),
        completed_at: text(&status[1]),
        series_id: text(&series[0]),
        occurrence_date: text(&series[1]),
        version: 1,
        created_at: made.clone(),
        updated_at: made,
        ..Task::default()
    };
    let dates = [&task.scheduled_date, &task.due_date, &task.occurrence_date];
    let sound = PRIORITIES.contains(&task.priority.as_str())
        && matches!(task.status.as_str(), "todo" | "done" | "cancelled" | "skipped")
        && time::assert_timezone(&task.timezone).is_ok()
        && task.series_id.is_some() == task.occurrence_date.is_some()
        && dates.into_iter().flatten().all(|date| time::valid_date(date))
        && instants([task.scheduled_at.as_ref(), task.due_at.as_ref()])
        && instants([task.reminder_at.as_ref(), task.completed_at.as_ref()])
        && instants([Some(&task.created_at), None]);
    sound.then_some(task)
}
fn instants(list: [Option<&String>; 2]) -> bool {
    list.into_iter().flatten().all(|at| ms(at).is_some())
}
