//! Tasks, settings, events, Trash, activity and idempotency. Everything that changes data goes
//! through `tx`; events leave only after the outermost transaction commits.

use crate::{
    attachments::Upload,
    db::optional,
    error::{Error, Result},
    ids,
    input::{self, Patch, Reader},
    model::{related, Event, Reminder, Series, Task},
    series::RuleInput,
    time::{self, iso, Clock, DAY_MS, MINUTE_MS},
    VERSION,
};
use rusqlite::{functions::FunctionFlags, named_params, params, params_from_iter, Connection, Params, Row, ToSql};
use serde::Serialize;
use serde_json::{json, Map, Value};
use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::PathBuf,
};

pub const PRIORITIES: &[&str] = &["none", "low", "medium", "high"];
/// Per-task tables that move to and from the Trash with their task (each has a `trash_` twin).
const TASK_METADATA: [&str; 4] = ["task_checklists", "task_stats", "task_origins", "task_deferrals"];
const ACTIVITY_RETENTION_MS: i64 = 30 * DAY_MS;
/// Focused time by day is kept for a little over a year.
const FOCUS_LOG_DAYS: i64 = 400;
pub const TRASH_RETENTION_MS: i64 = 7 * DAY_MS;
pub const RESET_DELIVERY: &str =
    "previewed = 0, deferred = 0, follow_up_at = NULL, follow_up_round = 0, follow_up_version = NULL";

type Related = Option<Map<String, Value>>;
type Listener = Box<dyn Fn(&Event) + Send>;

pub struct Engine {
    pub db: Connection,
    clock: Box<dyn Clock>,
    pub timezone: String,
    pub horizon_days: i64,
    /// The data directory, for the settings kept in files beside the database.
    pub home: Option<PathBuf>,
    depth: Cell<u32>,
    seq: Cell<i64>,
    pending: RefCell<Vec<(&'static str, Option<String>, Related)>>,
    listeners: RefCell<Vec<(u64, Listener)>>,
    next_listener: Cell<u64>,
    /// The local day old periodic occurrences were last cleared.
    pub(crate) cleaned_on: RefCell<String>,
}

#[derive(Default, Clone, Debug)]
pub struct TimeFields {
    pub scheduled_date: Patch<String>,
    pub scheduled_at: Patch<String>,
    pub due_date: Patch<String>,
    pub due_at: Patch<String>,
    pub reminder_at: Patch<String>,
}
impl TimeFields {
    fn read(input: &mut Reader) -> Self {
        Self {
            scheduled_date: input.nullable("scheduledDate", input::date),
            scheduled_at: input.nullable("scheduledAt", input::instant),
            due_date: input.nullable("dueDate", input::date),
            due_at: input.nullable("dueAt", input::instant),
            reminder_at: input.nullable("reminderAt", input::instant),
        }
    }
}

#[derive(Default, Clone, Debug)]
pub struct CreateTask {
    pub title: String,
    pub attachments: Vec<Upload>,
    pub notes: Option<String>,
    pub project: Option<String>,
    pub priority: Option<String>,
    pub estimate_minutes: Option<i64>,
    pub times: TimeFields,
    pub timezone: Option<String>,
    pub repeat: Option<RuleInput>,
    pub scheduled_time: Option<String>,
    pub reminder_time: Option<String>,
    pub start_date: Option<String>,
    pub end_date: Option<String>,
}
impl CreateTask {
    pub fn parse(value: &Value) -> Result<Self> {
        let mut input = Reader::new(value);
        let parsed = Self {
            title: input.required("title", input::title),
            attachments: Upload::read_list(&mut input, "attachments", 0).unwrap_or_default(),
            notes: input.nullable("notes", input::text(0, 4000)).flatten(),
            project: input.nullable("project", input::trimmed(0, 100)).flatten(),
            priority: input.optional("priority", input::one_of(PRIORITIES)),
            estimate_minutes: input.nullable("estimateMinutes", input::int(0, 43_200)).flatten(),
            times: TimeFields::read(&mut input),
            timezone: input.optional("timezone", input::text(1, usize::MAX)),
            repeat: RuleInput::read(&mut input, "repeat", false),
            scheduled_time: input.optional("scheduledTime", input::clock),
            reminder_time: input.optional("reminderTime", input::clock),
            start_date: input.optional("startDate", input::date),
            end_date: input.nullable("endDate", input::date).flatten(),
        };
        input.finish().map(|_| parsed)
    }
}

#[derive(Default, Clone, Debug)]
pub struct UpdateTask {
    pub add_attachments: Vec<Upload>,
    pub remove_attachments: Vec<String>,
    pub expected_version: Option<i64>,
    pub title: Option<String>,
    pub notes: Patch<String>,
    pub project: Patch<String>,
    pub priority: Option<String>,
    pub estimate_minutes: Patch<i64>,
    pub times: TimeFields,
    pub timezone: Option<String>,
}
impl UpdateTask {
    pub fn parse(value: &Value) -> Result<Self> {
        let mut input = Reader::new(value);
        let parsed = Self {
            add_attachments: Upload::read_list(&mut input, "addAttachments", 0).unwrap_or_default(),
            remove_attachments: input.optional("removeAttachmentIds", input::list(0, 20, input::string)).unwrap_or_default(),
            expected_version: input.optional("expectedVersion", input::any_int),
            title: input.optional("title", input::title),
            notes: input.nullable("notes", input::text(0, 4000)),
            project: input.nullable("project", input::trimmed(0, 100)),
            priority: input.optional("priority", input::one_of(PRIORITIES)),
            estimate_minutes: input.nullable("estimateMinutes", input::int(0, 43_200)),
            times: TimeFields::read(&mut input),
            timezone: input.optional("timezone", input::text(1, usize::MAX)),
        };
        input.finish().map(|_| parsed)
    }
}

pub fn versioned(value: &Value) -> Result<Option<i64>> {
    let mut input = Reader::new(value);
    let version = input.optional("expectedVersion", input::any_int);
    input.finish().map(|_| version)
}

pub fn blank_to_null(value: Option<String>) -> Option<String> {
    value.map(|text| input::trim(&text).to_string()).filter(|text| !text.is_empty())
}

pub struct ListQuery {
    pub view: String,
    pub status: Vec<String>,
    pub project: Option<String>,
    pub series_id: Option<String>,
    pub q: Option<String>,
    pub from: Option<String>,
    pub to: Option<String>,
    pub include_unscheduled: bool,
    pub limit: Option<i64>,
}
impl ListQuery {
    pub fn parse(value: &Value) -> Result<Self> {
        let mut input = Reader::new(value);
        let parsed = Self {
            view: input.optional("view", input::one_of(crate::views::VIEWS)).unwrap_or_else(|| "all".into()),
            status: input
                .optional("status", input::one_or_many(input::one_of(&["todo", "done", "cancelled", "skipped"])))
                .unwrap_or_else(|| vec!["todo".into()]),
            project: input.optional("project", input::string),
            series_id: input.optional("seriesId", input::string),
            q: input.optional("q", input::string).filter(|q| !q.is_empty()),
            from: input.optional("from", input::date),
            to: input.optional("to", input::date),
            include_unscheduled: input.optional("includeUnscheduled", input::query_bool).unwrap_or(true),
            limit: input.optional("limit", input::query_int(1, 1000)),
        };
        input.finish().map(|_| parsed)
    }
}

impl Engine {
    /// `timezone` overrides (and replaces) the stored one.
    pub fn new(db: Connection, clock: Box<dyn Clock>, timezone: Option<&str>) -> Result<Self> {
        let mut engine = Self {
            db,
            clock,
            timezone: String::new(),
            horizon_days: 30,
            home: None,
            depth: Cell::new(0),
            seq: Cell::new(0),
            pending: RefCell::default(),
            listeners: RefCell::default(),
            next_listener: Cell::new(0),
            cleaned_on: RefCell::default(),
        };
        engine.timezone = match (timezone, engine.setting("timezone")?) {
            (Some(zone), _) => {
                time::assert_timezone(zone)?;
                engine.set_setting("timezone", zone)?;
                zone.to_string()
            }
            (None, Some(stored)) => stored,
            (None, None) => {
                let zone = time::system_timezone();
                engine.set_setting("timezone", &zone)?;
                zone
            }
        };
        engine.count_deferrals()?;
        Ok(engine)
    }

    /// Notes each time an open task's day (its plan, or its deadline without one) moves later;
    /// taking its plan away is no move. The total is in `task_stats`, the moves are in
    /// `task_deferrals`. Moving it straight back within ten minutes is an undo and takes the last one
    /// away. TEMP triggers because they call `planner_day`, a function only this connection has.
    fn count_deferrals(&self) -> Result<()> {
        self.db.create_scalar_function("planner_day", 3, FunctionFlags::SQLITE_UTF8 | FunctionFlags::SQLITE_DETERMINISTIC, |ctx| {
            let (date, at, zone): (Option<String>, Option<String>, String) = (ctx.get(0)?, ctx.get(1)?, ctx.get(2)?);
            Ok(date.or_else(|| at.map(|at| time::local_date_of(&at, &zone))))
        })?;
        let plan = |row: &str| format!("planner_day({row}.scheduled_date, {row}.scheduled_at, {row}.timezone)");
        let day = |row: &str| format!("coalesce({}, planner_day({row}.due_date, {row}.due_at, {row}.timezone))", plan(row));
        let (new, old, new_plan, old_plan) = (day("NEW"), day("OLD"), plan("NEW"), plan("OLD"));
        Ok(self.db.execute_batch(&format!(
            "CREATE TEMP TRIGGER IF NOT EXISTS planner_postpone
    AFTER UPDATE OF scheduled_date, scheduled_at, due_date, due_at ON main.tasks
    WHEN OLD.status = 'todo' AND NEW.status = 'todo' AND {new} > {old}
      AND ({old_plan} IS NULL OR {new_plan} IS NOT NULL)
    BEGIN
      INSERT INTO task_stats(task_id, planner_deferrals) VALUES (NEW.id, 1)
        ON CONFLICT(task_id) DO UPDATE SET planner_deferrals = planner_deferrals + 1;
      INSERT INTO task_deferrals(task_id, at, from_day, to_day) VALUES (NEW.id, NEW.updated_at, {old}, {new});
    END;
    CREATE TEMP TRIGGER IF NOT EXISTS planner_postpone_undo
    AFTER UPDATE OF scheduled_date, scheduled_at, due_date, due_at ON main.tasks
    WHEN OLD.status = 'todo' AND NEW.status = 'todo' AND {new} < {old} AND EXISTS (
      SELECT 1 FROM task_deferrals WHERE rowid = (SELECT max(rowid) FROM task_deferrals WHERE task_id = NEW.id)
        AND from_day = {new} AND to_day = {old}
        AND julianday(NEW.updated_at) - julianday(at) < 10.0 / 1440)
    BEGIN
      DELETE FROM task_deferrals WHERE rowid = (SELECT max(rowid) FROM task_deferrals WHERE task_id = NEW.id);
      UPDATE task_stats SET planner_deferrals = max(0, planner_deferrals - 1) WHERE task_id = NEW.id;
    END;"
        ))?)
    }

    // ---- queries -------------------------------------------------------------------------------

    pub fn run(&self, sql: &str, params: impl Params) -> Result<usize> {
        Ok(self.db.prepare_cached(sql)?.execute(params)?)
    }
    pub fn one<T>(&self, sql: &str, params: impl Params, map: impl FnOnce(&Row) -> rusqlite::Result<T>) -> Result<Option<T>> {
        optional(self.db.prepare_cached(sql)?.query_row(params, map))
    }
    pub fn all<T>(&self, sql: &str, params: impl Params, map: impl FnMut(&Row) -> rusqlite::Result<T>) -> Result<Vec<T>> {
        Ok(self.db.prepare_cached(sql)?.query_map(params, map)?.collect::<rusqlite::Result<_>>()?)
    }
    pub fn exists(&self, sql: &str, params: impl Params) -> Result<bool> {
        Ok(self.one(sql, params, |_| Ok(()))?.is_some())
    }

    // ---- settings and context ------------------------------------------------------------------

    pub fn setting(&self, key: &str) -> Result<Option<String>> {
        self.one("SELECT value FROM settings WHERE key = ?", [key], |row| row.get(0))
    }
    pub fn set_setting(&self, key: &str, value: &str) -> Result<()> {
        self.run(
            "INSERT INTO settings(key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value",
            [key, value],
        )?;
        Ok(())
    }
    pub fn now_ms(&self) -> i64 {
        self.clock.now_ms()
    }
    pub fn now(&self) -> String {
        iso(self.now_ms())
    }
    pub fn today(&self) -> String {
        time::local_date(self.now_ms(), &self.timezone)
    }
    pub fn context(&self) -> Value {
        let now = self.now_ms();
        let today = time::local_date(now, &self.timezone);
        json!({
            "now": iso(now), "timezone": self.timezone, "today": today,
            "localNow": time::local_iso(now, &self.timezone), "weekday": time::weekday(&today),
            "runtimeVersion": VERSION,
        })
    }

    // ---- events and transactions ---------------------------------------------------------------

    pub fn listen(&self, listener: Listener) -> u64 {
        let id = self.next_listener.replace(self.next_listener.get() + 1);
        self.listeners.borrow_mut().push((id, listener));
        id
    }
    pub fn unlisten(&self, id: u64) {
        self.listeners.borrow_mut().retain(|(listener, _)| *listener != id);
    }
    pub fn queue(&self, kind: &'static str, id: Option<&str>, related: Related) {
        self.pending.borrow_mut().push((kind, id.map(str::to_string), related));
    }
    /// An event outside any change of an entity (a new day, the runtime starting).
    pub fn emit(&self, kind: &'static str, id: Option<&str>, related: Related) {
        self.queue(kind, id, related);
        if self.depth.get() == 0 {
            self.flush();
        }
    }
    fn flush(&self) {
        let events = self.pending.take();
        let at = self.now();
        for (kind, id, related) in events {
            self.seq.set(self.seq.get() + 1);
            let event = Event { seq: self.seq.get(), kind, at: at.clone(), id, related };
            for (_, listener) in self.listeners.borrow().iter() {
                listener(&event);
            }
        }
    }
    /// Nested calls join the outer transaction. An error rolls back and drops the queued events.
    pub fn tx<T>(&self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        if self.depth.get() > 0 {
            return work();
        }
        let outer = self.db.is_autocommit();
        self.db.execute_batch(if outer { "BEGIN" } else { "SAVEPOINT engine" })?;
        self.depth.set(1);
        let result = work().and_then(|value| {
            self.db.execute_batch(if outer { "COMMIT" } else { "RELEASE engine" })?;
            Ok(value)
        });
        self.depth.set(0);
        if result.is_ok() {
            self.flush();
        } else {
            self.pending.take();
            if outer {
                if !self.db.is_autocommit() {
                    let _ = self.db.execute_batch("ROLLBACK");
                }
            } else {
                let _ = self.db.execute_batch("ROLLBACK TO engine; RELEASE engine");
            }
        }
        result
    }

    /// A transaction held open across calls, for the test bridge (`tx` is the way to write one).
    #[doc(hidden)]
    pub fn tx_begin(&self) -> Result<()> {
        if self.depth.get() == 0 {
            self.db.execute_batch("BEGIN")?;
        }
        self.depth.set(self.depth.get() + 1);
        Ok(())
    }
    #[doc(hidden)]
    pub fn tx_end(&self, keep: bool) -> Result<()> {
        self.depth.set(self.depth.get() - 1);
        if self.depth.get() > 0 {
            return Ok(());
        }
        if keep {
            self.db.execute_batch("COMMIT")?;
            self.flush();
        } else {
            self.pending.take();
            self.db.execute_batch("ROLLBACK")?;
        }
        Ok(())
    }

    // ---- reading tasks -------------------------------------------------------------------------

    fn find_task(&self, id: &str) -> Result<Option<Task>> {
        self.one("SELECT * FROM tasks WHERE id = ?", [id], Task::from_row)
    }
    pub fn task(&self, id: &str) -> Result<Task> {
        let task = self.find_task(id)?.ok_or_else(|| Error::not_found("task", id))?;
        Ok(self.hydrate(vec![task])?.remove(0))
    }
    /// Fill in attachments and origins, with one query each however many tasks there are.
    pub fn hydrate(&self, mut tasks: Vec<Task>) -> Result<Vec<Task>> {
        if tasks.is_empty() {
            return Ok(tasks);
        }
        let ids = serde_json::to_string(&tasks.iter().map(|task| &task.id).collect::<Vec<_>>())?;
        let mut attachments: HashMap<String, Vec<_>> = HashMap::new();
        for attachment in self.attachments_of(&ids)? {
            attachments.entry(attachment.task_id.clone()).or_default().push(attachment);
        }
        let mut origins: HashMap<String, String> = self
            .all(
                "SELECT task_id, origin FROM task_origins WHERE task_id IN (SELECT value FROM json_each(?))",
                [&ids],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .into_iter()
            .collect();
        let deferrals: HashMap<String, i64> = self
            .all(
                "SELECT task_id, planner_deferrals FROM task_stats
    WHERE planner_deferrals > 0 AND task_id IN (SELECT value FROM json_each(?))",
                [&ids],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )?
            .into_iter()
            .collect();
        for task in &mut tasks {
            task.attachments = attachments.remove(&task.id).unwrap_or_default();
            task.origin = origins.remove(&task.id);
            task.deferrals = deferrals.get(&task.id).copied();
        }
        Ok(tasks)
    }
    /// The count is kept by triggers, so a write has to look it up again.
    pub(crate) fn read_deferrals(&self, task: &mut Task) -> Result<()> {
        task.deferrals = self.one(
            "SELECT planner_deferrals FROM task_stats WHERE task_id = ? AND planner_deferrals > 0",
            [&task.id],
            |row| row.get(0),
        )?;
        Ok(())
    }
    pub fn task_detail(&self, id: &str) -> Result<Value> {
        let task = self.task(id)?;
        let series: Option<Series> = task.series_id.as_deref().map(|id| self.series(id)).transpose()?;
        let reminder = self.one(
            "SELECT * FROM reminders WHERE task_id = ? ORDER BY created_at DESC, id DESC LIMIT 1",
            [id],
            Reminder::from_row,
        )?;
        Ok(json!({ "task": task, "series": series, "reminder": reminder }))
    }
    pub fn tasks_by_id(&self, ids: &[String]) -> Result<HashMap<String, Task>> {
        let rows = self.all(
            "SELECT * FROM tasks WHERE id IN (SELECT value FROM json_each(?))",
            [serde_json::to_string(ids)?],
            Task::from_row,
        )?;
        Ok(self.hydrate(rows)?.into_iter().map(|task| (task.id.clone(), task)).collect())
    }
    pub fn list_tasks(&self, query: &ListQuery) -> Result<Vec<Task>> {
        self.ensure_series()?;
        let mut sql = format!("SELECT * FROM tasks WHERE status IN ({})", vec!["?"; query.status.len()].join(","));
        let mut values: Vec<&dyn ToSql> = query.status.iter().map(|status| status as &dyn ToSql).collect();
        if let Some(project) = &query.project {
            sql += " AND project = ?";
            values.push(project);
        }
        if let Some(series) = &query.series_id {
            sql += " AND series_id = ?";
            values.push(series);
        }
        // Escape LIKE wildcards so a search for "50%" matches that text.
        let like = query.q.as_ref().map(|q| format!("%{}%", q.replace('\\', "\\\\").replace('%', "\\%").replace('_', "\\_")));
        if let Some(like) = &like {
            sql += " AND (title LIKE ? ESCAPE '\\' OR notes LIKE ? ESCAPE '\\')";
            values.extend([like as &dyn ToSql, like]);
        }
        sql += " ORDER BY created_at ASC";
        let mut tasks = self.hydrate(self.all(&sql, params_from_iter(values), Task::from_row)?)?;
        if query.from.is_some() || query.to.is_some() || !query.include_unscheduled {
            tasks.retain(|task| match self.plan_date(task) {
                None => query.include_unscheduled && query.from.is_none() && query.to.is_none(),
                Some(date) => {
                    query.from.as_ref().is_none_or(|from| date >= *from) && query.to.as_ref().is_none_or(|to| date <= *to)
                }
            });
        }
        let now = self.now_ms();
        self.sort_tasks(&mut tasks, now);
        let mut tasks = self.order_tasks(tasks, &query.view, &self.ordering()?)?;
        if let Some(limit) = query.limit {
            tasks.truncate(limit as usize);
        }
        Ok(tasks)
    }
    pub fn projects(&self) -> Result<Vec<String>> {
        self.all(
            "SELECT DISTINCT project FROM tasks WHERE project IS NOT NULL AND project <> '' ORDER BY project",
            [],
            |row| row.get(0),
        )
    }

    // ---- writing tasks -------------------------------------------------------------------------

    pub(crate) fn insert_task(&self, task: &Task) -> Result<()> {
        self.save_task(
            "INSERT INTO tasks (id, title, notes, project, priority, estimate_minutes, scheduled_date, scheduled_at,
          due_date, due_at, reminder_at, timezone, status, completed_at, series_id, occurrence_date, version, created_at, updated_at)
         VALUES (:id, :title, :notes, :project, :priority, :estimate, :scheduled_date, :scheduled_at,
          :due_date, :due_at, :reminder_at, :timezone, :status, :completed_at, :series_id, :occurrence_date, :version, :created_at, :updated_at)",
            task,
        )
    }
    /// Bump the version and write every column back.
    pub(crate) fn write_task(&self, task: &mut Task) -> Result<()> {
        task.version += 1;
        task.updated_at = self.now();
        self.save_task(
            "UPDATE tasks SET title=:title, notes=:notes, project=:project, priority=:priority, estimate_minutes=:estimate,
          scheduled_date=:scheduled_date, scheduled_at=:scheduled_at, due_date=:due_date, due_at=:due_at, reminder_at=:reminder_at,
          timezone=:timezone, status=:status, completed_at=:completed_at, series_id=:series_id, occurrence_date=:occurrence_date,
          version=:version, created_at=:created_at, updated_at=:updated_at WHERE id=:id",
            task,
        )
    }
    fn save_task(&self, sql: &str, t: &Task) -> Result<()> {
        self.run(
            sql,
            named_params! {
                ":id": t.id, ":title": t.title, ":notes": t.notes, ":project": t.project, ":priority": t.priority,
                ":estimate": t.estimate_minutes, ":scheduled_date": t.scheduled_date, ":scheduled_at": t.scheduled_at,
                ":due_date": t.due_date, ":due_at": t.due_at, ":reminder_at": t.reminder_at, ":timezone": t.timezone,
                ":status": t.status, ":completed_at": t.completed_at, ":series_id": t.series_id,
                ":occurrence_date": t.occurrence_date, ":version": t.version, ":created_at": t.created_at,
                ":updated_at": t.updated_at,
            },
        )?;
        Ok(())
    }

    pub fn check_version(id: &str, actual: i64, expected: Option<i64>) -> Result<()> {
        match expected {
            Some(expected) if expected != actual => Err(Error::conflict(id, expected, actual)),
            _ => Ok(()),
        }
    }

    /// Plan and deadline each have a date form and an instant form; setting one clears the other.
    fn apply_times(draft: &mut Task, times: &TimeFields) -> Result<()> {
        let both = |date: &Patch<String>, at: &Patch<String>| matches!((date, at), (Some(Some(_)), Some(Some(_))));
        if both(&times.scheduled_date, &times.scheduled_at) {
            return Err(Error::validation("scheduledDate and scheduledAt are mutually exclusive"));
        }
        if both(&times.due_date, &times.due_at) {
            return Err(Error::validation("dueDate and dueAt are mutually exclusive"));
        }
        let zone = draft.timezone.clone();
        let parse = |value: &Option<String>, field: &str| {
            value.as_ref().map(|text| time::parse_instant(text, &zone, field)).transpose()
        };
        let mut set = |date: &Patch<String>, at: &Patch<String>, name: &str, due: bool| -> Result<()> {
            let (day, instant) =
                if due { (&mut draft.due_date, &mut draft.due_at) } else { (&mut draft.scheduled_date, &mut draft.scheduled_at) };
            if let Some(value) = date {
                day.clone_from(value);
                if value.is_some() {
                    *instant = None;
                }
            }
            if let Some(value) = at {
                *instant = parse(value, name)?;
                if value.is_some() {
                    *day = None;
                }
            }
            Ok(())
        };
        set(&times.scheduled_date, &times.scheduled_at, "scheduledAt", false)?;
        set(&times.due_date, &times.due_at, "dueAt", true)?;
        if let Some(value) = &times.reminder_at {
            draft.reminder_at = parse(value, "reminderAt")?;
        }
        Ok(())
    }

    pub fn zone_or_default(&self, zone: Option<&str>) -> Result<String> {
        zone.map_or_else(|| Ok(self.timezone.clone()), time::assert_timezone)
    }

    pub fn create_task(&self, input: &CreateTask, origin: Option<&str>) -> Result<(Task, Option<Series>)> {
        self.tx(|| {
            let (task, series) = match &input.repeat {
                Some(rule) => self.create_repeating(input, rule).map(|(task, series)| (task, Some(series)))?,
                None => (self.create_single(input)?, None),
            };
            let mut tasks = vec![task];
            self.stamp_origin(&mut tasks, origin)?;
            let mut task = tasks.remove(0);
            if !input.attachments.is_empty() {
                // They belong to the first instance of a series, never to its future ones.
                self.add_attachments(&task.id, &input.attachments)?;
                task.attachments = self.attachments(&task.id)?;
            }
            Ok((task, series))
        })
    }
    fn create_single(&self, input: &CreateTask) -> Result<Task> {
        let now = self.now();
        let mut task = Task {
            id: ids::task(),
            title: input.title.clone(),
            notes: input.notes.clone(),
            project: blank_to_null(input.project.clone()),
            priority: input.priority.clone().unwrap_or_else(|| "none".into()),
            estimate_minutes: input.estimate_minutes,
            timezone: self.zone_or_default(input.timezone.as_deref())?,
            status: "todo".into(),
            version: 1,
            created_at: now.clone(),
            updated_at: now,
            ..Task::default()
        };
        Self::apply_times(&mut task, &input.times)?;
        self.insert_task(&task)?;
        self.queue("task.created", Some(&task.id), None);
        self.sync_reminder(&task)?;
        Ok(task)
    }

    pub fn update_task(&self, id: &str, patch: &UpdateTask) -> Result<Task> {
        self.tx(|| {
            let mut task = self.task(id)?;
            Self::check_version(id, task.version, patch.expected_version)?;
            if let Some(zone) = &patch.timezone {
                task.timezone = time::assert_timezone(zone)?;
            }
            if let Some(title) = &patch.title {
                task.title.clone_from(title);
            }
            if let Some(notes) = &patch.notes {
                task.notes.clone_from(notes);
            }
            if let Some(project) = &patch.project {
                task.project = blank_to_null(project.clone());
            }
            if let Some(priority) = &patch.priority {
                task.priority.clone_from(priority);
            }
            if let Some(minutes) = patch.estimate_minutes {
                task.estimate_minutes = minutes;
            }
            Self::apply_times(&mut task, &patch.times)?;
            self.remove_attachments(id, &patch.remove_attachments)?;
            if !patch.add_attachments.is_empty() {
                self.add_attachments(id, &patch.add_attachments)?;
            }
            task.attachments = self.attachments(id)?;
            self.write_task(&mut task)?;
            self.queue("task.updated", Some(id), None);
            self.sync_reminder(&task)?;
            self.read_deferrals(&mut task)?;
            Ok(task)
        })
    }

    /// A status change that also withdraws a reminder still waiting to fire.
    fn close(&self, mut task: Task, status: &str) -> Result<Task> {
        task.status = status.into();
        self.write_task(&mut task)?;
        self.queue("task.updated", Some(&task.id), None);
        self.cancel_reminders(&task.id)?;
        Ok(task)
    }
    fn wrong_status(task: &Task, message: String) -> Error {
        Error::invalid_state(message).with(json!({ "id": task.id, "status": task.status }))
    }

    pub fn complete_task(&self, id: &str, expected: Option<i64>) -> Result<Task> {
        self.tx(|| {
            let mut task = self.task(id)?;
            Self::check_version(id, task.version, expected)?;
            match task.status.as_str() {
                "done" => Ok(task),
                "cancelled" | "skipped" => {
                    Err(Self::wrong_status(&task, format!("task {id} is {}; reopen it first", task.status)))
                }
                _ => {
                    task.completed_at = Some(self.now());
                    self.close(task, "done")
                }
            }
        })
    }
    pub fn reopen_task(&self, id: &str, expected: Option<i64>) -> Result<Task> {
        self.tx(|| {
            let mut task = self.task(id)?;
            Self::check_version(id, task.version, expected)?;
            if task.open() {
                return Ok(task);
            }
            task.status = "todo".into();
            task.completed_at = None;
            self.write_task(&mut task)?;
            self.queue("task.updated", Some(id), None);
            // Undo must not send again a reminder whose time already passed.
            if task.reminder_at.as_ref().is_some_and(|at| *at > self.now()) {
                self.sync_reminder(&task)?;
            }
            Ok(task)
        })
    }
    pub fn cancel_task(&self, id: &str, expected: Option<i64>) -> Result<Task> {
        self.tx(|| {
            let task = self.task(id)?;
            Self::check_version(id, task.version, expected)?;
            match task.status.as_str() {
                "cancelled" => Ok(task),
                "done" => Err(Self::wrong_status(&task, format!("task {id} is already done"))),
                _ => self.close(task, "cancelled"),
            }
        })
    }
    pub fn skip_task(&self, id: &str, expected: Option<i64>) -> Result<Task> {
        self.tx(|| {
            let task = self.task(id)?;
            Self::check_version(id, task.version, expected)?;
            if task.series_id.is_none() {
                return Err(Error::invalid_state(format!(
                    "task {id} is not a repeating instance; skip applies to series instances only"
                ))
                .with(json!({ "id": id })));
            }
            match task.status.as_str() {
                "skipped" => Ok(task),
                "todo" => self.close(task, "skipped"),
                status => Err(Self::wrong_status(&task, format!("task {id} is {status}"))),
            }
        })
    }
    pub fn snooze_task(&self, id: &str, value: &Value) -> Result<Task> {
        let mut input = Reader::new(value);
        let expected = input.optional("expectedVersion", input::any_int);
        let minutes = input.optional("minutes", input::int(1, 43_200));
        let until = input.optional("until", input::instant);
        input.finish()?;
        self.tx(|| {
            let mut task = self.task(id)?;
            Self::check_version(id, task.version, expected)?;
            if !task.open() {
                return Err(Self::wrong_status(&task, format!("task {id} is {}; only open tasks can be snoozed", task.status)));
            }
            let until = match &until {
                Some(text) => time::parse_instant(text, &task.timezone, "until")?,
                None => iso(self.now_ms() + minutes.unwrap_or(10) * MINUTE_MS),
            };
            if until <= self.now() {
                return Err(Error::validation("snooze time must be in the future").with(json!({ "until": until })));
            }
            task.reminder_at = Some(until);
            self.write_task(&mut task)?;
            self.queue("task.updated", Some(id), None);
            self.sync_reminder(&task)?;
            self.run("UPDATE reminders SET channel = 'snoozed' WHERE task_id = ? AND status = 'pending'", [id])?;
            Ok(task)
        })
    }

    // ---- Trash ---------------------------------------------------------------------------------

    pub fn delete_task(&self, id: &str, expected: Option<i64>) -> Result<Task> {
        self.tx(|| {
            let task = self.task(id)?;
            Self::check_version(id, task.version, expected)?;
            self.run("INSERT INTO trash_tasks SELECT *, ? FROM tasks WHERE id = ?", [&self.now(), id])?;
            self.run("INSERT INTO trash_attachments SELECT * FROM attachments WHERE task_id = ? ORDER BY rowid", [id])?;
            self.run("INSERT INTO trash_reminders SELECT * FROM reminders WHERE task_id = ?", [id])?;
            self.run("INSERT INTO trash_workflows SELECT task_id, version, context FROM task_workflows WHERE task_id = ?", [id])?;
            for table in TASK_METADATA {
                self.run(&format!("INSERT INTO trash_{table} SELECT * FROM {table} WHERE task_id = ?"), [id])?;
                self.run(&format!("DELETE FROM {table} WHERE task_id = ?"), [id])?;
            }
            let reminders = self.run("DELETE FROM reminders WHERE task_id = ?", [id])?;
            self.run("DELETE FROM tasks WHERE id = ?", [id])?;
            if reminders > 0 {
                self.queue("reminder.updated", None, related(&[("taskId", id)]));
            }
            self.queue("task.deleted", Some(id), Self::series_related(&task));
            Ok(task)
        })
    }
    pub(crate) fn series_related(task: &Task) -> Related {
        task.series_id.as_deref().and_then(|series| related(&[("seriesId", series)]))
    }
    pub fn list_trash(&self) -> Result<Vec<Value>> {
        self.all(
            "SELECT id, title, project, status, version, deleted_at,
      (SELECT count(*) FROM trash_attachments WHERE task_id = trash_tasks.id)
      FROM trash_tasks ORDER BY deleted_at DESC, rowid DESC",
            [],
            |row| {
                Ok(json!({
                    "id": row.get::<_, String>(0)?, "title": row.get::<_, String>(1)?,
                    "project": row.get::<_, Option<String>>(2)?, "status": row.get::<_, String>(3)?,
                    "version": row.get::<_, i64>(4)?, "deletedAt": row.get::<_, String>(5)?,
                    "attachmentCount": row.get::<_, i64>(6)?,
                }))
            },
        )
    }
    fn trashed(&self, id: &str, expected: i64) -> Result<Task> {
        let task = self
            .one("SELECT * FROM trash_tasks WHERE id = ?", [id], Task::from_row)?
            .ok_or_else(|| Error::not_found("deleted task", id))?;
        Self::check_version(id, task.version, Some(expected))?;
        Ok(task)
    }
    fn empty_trash_of(&self, id: &str) -> Result<()> {
        for table in ["attachments", "reminders"].into_iter().chain(TASK_METADATA) {
            self.run(&format!("DELETE FROM trash_{table} WHERE task_id = ?"), [id])?;
        }
        self.run("DELETE FROM trash_tasks WHERE id = ?", [id])?;
        Ok(())
    }
    pub fn purge_task(&self, id: &str, expected: i64) -> Result<()> {
        self.tx(|| {
            self.trashed(id, expected)?;
            self.purge_deleted(id)?;
            // Other computers must not take the missing row for one that a restored backup did not have.
            self.run("UPDATE sync_records SET local = '!' WHERE kind = 'task' AND id = ?", [id])?;
            Ok(())
        })
    }
    /// Whatever version it has.
    pub(crate) fn purge_deleted(&self, id: &str) -> Result<()> {
        self.empty_trash_of(id)?;
        self.queue("task.deleted", Some(id), None);
        Ok(())
    }
    pub fn restore_task(&self, id: &str, expected: i64) -> Result<Task> {
        self.tx(|| {
            let mut task = self.trashed(id, expected)?;
            let taken = self.find_task(id)?.is_some()
                || task.series_id.is_some()
                    && self.exists(
                        "SELECT 1 FROM tasks WHERE series_id = ? AND occurrence_date = ?",
                        params![task.series_id, task.occurrence_date],
                    )?;
            if taken {
                return Err(Error::invalid_state("Task or occurrence already exists"));
            }
            if let (Some(series), true) = (&task.series_id, task.open()) {
                if self.series(series)?.status == "stopped" {
                    task.series_id = None;
                    task.occurrence_date = None;
                }
            }
            task.version += 1;
            task.updated_at = self.now();
            if task.open() && task.reminder_at.as_ref().is_some_and(|at| *at <= task.updated_at) {
                task.reminder_at = None;
            }
            self.insert_task(&task)?;
            self.run("INSERT INTO attachments SELECT * FROM trash_attachments WHERE task_id = ? ORDER BY rowid", [id])?;
            self.run("INSERT INTO reminders SELECT * FROM trash_reminders WHERE task_id = ?", [id])?;
            self.run(&format!("UPDATE reminders SET {RESET_DELIVERY} WHERE task_id = ?"), [id])?;
            self.run("INSERT INTO task_workflows SELECT task_id, version + 1, context, NULL FROM trash_workflows WHERE task_id = ?", [id])?;
            for table in TASK_METADATA {
                self.run(&format!("INSERT INTO {table} SELECT * FROM trash_{table} WHERE task_id = ?"), [id])?;
            }
            self.empty_trash_of(id)?;
            self.sync_reminder(&task)?;
            self.queue("task.created", Some(id), Self::series_related(&task));
            self.queue("reminder.updated", None, related(&[("taskId", id)]));
            self.task(id)
        })
    }
    pub fn purge_expired_trash(&self, max_age_ms: i64) -> Result<usize> {
        let cutoff = iso(self.now_ms() - max_age_ms);
        self.tx(|| {
            let ids = self.all("SELECT id FROM trash_tasks WHERE deleted_at < ?", [&cutoff], |row| row.get::<_, String>(0))?;
            for id in &ids {
                self.empty_trash_of(id)?;
                self.queue("task.deleted", Some(id), None);
            }
            Ok(ids.len())
        })
    }

    // ---- origin, agent review and activity -----------------------------------------------------

    /// Mark who made these tasks (`cli` or `mcp:<client>`). With agent review on, what an AI client
    /// adds waits for the person before joining the lists.
    pub(crate) fn stamp_origin(&self, tasks: &mut [Task], origin: Option<&str>) -> Result<()> {
        let Some(origin) = origin else { return Ok(()) };
        let pending = origin.starts_with("mcp") && self.agent_review()?;
        for task in tasks {
            self.run(
                "INSERT OR REPLACE INTO task_origins (task_id, origin, created_at, pending) VALUES (?, ?, ?, ?)",
                params![task.id, origin, self.now(), pending],
            )?;
            task.origin = Some(origin.into());
        }
        Ok(())
    }
    pub fn agent_review(&self) -> Result<bool> {
        Ok(self.setting("agent.review")?.as_deref() == Some("true"))
    }
    pub fn set_agent_review(&self, enabled: bool) -> Result<()> {
        self.set_setting("agent.review", if enabled { "true" } else { "false" })
    }
    pub(crate) fn pending_review(&self) -> Result<HashSet<String>> {
        Ok(self.all("SELECT task_id FROM task_origins WHERE pending = 1", [], |row| row.get(0))?.into_iter().collect())
    }
    pub fn accept_task(&self, id: &str) -> Result<Task> {
        self.tx(|| {
            let task = self.task(id)?;
            self.run("UPDATE task_origins SET pending = 0 WHERE task_id = ?", [id])?;
            self.queue("task.updated", Some(id), None);
            Ok(task)
        })
    }
    pub fn record_activity(&self, origin: &str, action: &str, task_id: Option<&str>, title: Option<&str>) -> Result<()> {
        self.run(
            "INSERT INTO activity (at, origin, action, task_id, title) VALUES (?, ?, ?, ?, ?)",
            params![self.now(), origin, action, task_id, title],
        )?;
        Ok(())
    }
    pub fn activity(&self, limit: i64) -> Result<Vec<Value>> {
        self.all(
            "SELECT id, at, origin, action, task_id, title FROM activity ORDER BY id DESC LIMIT ?",
            [limit.clamp(1, 1000)],
            |row| {
                Ok(json!({
                    "id": row.get::<_, i64>(0)?, "at": row.get::<_, String>(1)?, "origin": row.get::<_, String>(2)?,
                    "action": row.get::<_, String>(3)?, "taskId": row.get::<_, Option<String>>(4)?,
                    "title": row.get::<_, Option<String>>(5)?,
                }))
            },
        )
    }
    pub fn prune_activity(&self) -> Result<usize> {
        self.run("DELETE FROM activity WHERE at < ?", [iso(self.now_ms() - ACTIVITY_RETENTION_MS)])
    }

    // ---- idempotency and upkeep ----------------------------------------------------------------

    pub fn replayed(&self, key: &str) -> Result<Option<(String, u16, String)>> {
        self.one("SELECT request_hash, status_code, response_body FROM idempotency WHERE key = ?", [key], |row| {
            Ok((row.get(0)?, row.get(1)?, row.get(2)?))
        })
    }
    pub fn remember_reply(&self, key: &str, hash: &str, status: u16, body: &str) -> Result<()> {
        self.run(
            "INSERT OR REPLACE INTO idempotency(key, request_hash, status_code, response_body, created_at) VALUES (?, ?, ?, ?, ?)",
            params![key, hash, status, body, self.now()],
        )?;
        Ok(())
    }
    pub fn prune_replies(&self, max_age_ms: i64) -> Result<usize> {
        self.run("DELETE FROM idempotency WHERE created_at < ?", [iso(self.now_ms() - max_age_ms)])
    }
    /// Daily housekeeping: expired activity, idempotency records and Trash.
    pub fn maintain(&self) -> Result<(usize, usize)> {
        self.prune_activity()?;
        self.run("DELETE FROM focus_days WHERE day < ?", [time::add_days(&self.today(), -FOCUS_LOG_DAYS)])?;
        Ok((self.prune_replies(DAY_MS)?, self.purge_expired_trash(TRASH_RETENTION_MS)?))
    }
    pub fn counts(&self) -> Result<Value> {
        let count = |sql: &str| -> Result<i64> { Ok(self.one(sql, [], |row| row.get(0))?.unwrap_or(0)) };
        Ok(json!({
            "tasks": count("SELECT COUNT(*) FROM tasks")?,
            "todo": count("SELECT COUNT(*) FROM tasks WHERE status = 'todo'")?,
            "series": count("SELECT COUNT(*) FROM series")?,
            "pendingReminders": count("SELECT COUNT(*) FROM reminders WHERE status = 'pending'")?,
            "failedReminders": count("SELECT COUNT(*) FROM reminders WHERE status = 'failed'")?,
        }))
    }
    pub fn list<T: Serialize>(items: &[T]) -> Value {
        json!(items)
    }
}
