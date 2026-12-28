//! JSON in, JSON out. Each call carries the test's clock and returns the events it caused.

use napi_derive::napi;
use rusqlite::types::{ToSqlOutput, Value as Sql, ValueRef};
use serde_json::{json, Map, Value};
use std::{
    cell::RefCell,
    collections::HashMap,
    path::Path,
    sync::{
        atomic::{AtomicI64, Ordering},
        Arc, Mutex,
    },
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use todocue_core::{
    sync::Records,
    api::{Ask, Chore, Clockwork, Info, Request, Service, Step, Then},
    db,
    engine::{CreateTask, Engine, ListQuery, UpdateTask},
    error::{Error, Result},
    focus::Start,
    periodic::Delivery,
    protection::{CopyJob, Protection, Restore},
    reminders::FailureOptions,
    scheduler::{Group, Options, Ready, Scheduler},
    series::CreateSeries,
    time::Clock,
};

struct TestClock(Arc<AtomicI64>);
impl Clock for TestClock {
    fn now_ms(&self) -> i64 {
        self.0.load(Ordering::SeqCst)
    }
}

struct Session {
    raw: Option<rusqlite::Connection>,
    engine: Option<Engine>,
    clock: Arc<AtomicI64>,
    events: Arc<Mutex<Vec<Value>>>,
    state: RefCell<State>,
}
/// Objects the core hands out between two calls, under a number the test side passes back.
#[derive(Default)]
struct State {
    next: u64,
    schedulers: HashMap<u64, Scheduler>,
    groups: HashMap<u64, Group>,
    ready: HashMap<u64, Ready>,
    protections: HashMap<u64, Protection>,
    jobs: HashMap<u64, CopyJob>,
    restores: HashMap<u64, Restore>,
    services: HashMap<u64, Served>,
    copies: HashMap<u64, CopyJob>,
}
struct Served {
    service: Service,
    home: std::path::PathBuf,
    wall: Arc<AtomicI64>,
    checks: Arc<Mutex<Vec<Value>>>,
    then: HashMap<u64, Box<Then>>,
    chores: HashMap<u64, Chore>,
    grants: HashMap<u64, todocue_core::toast::Grant>,
}
impl State {
    fn id(&mut self) -> u64 {
        self.next += 1;
        self.next
    }
}
impl Session {
    fn db(&self) -> &rusqlite::Connection {
        self.engine.as_ref().map(|engine| &engine.db).or(self.raw.as_ref()).expect("open database")
    }
}

thread_local! {
    static SESSIONS: RefCell<HashMap<u32, Session>> = RefCell::default();
}

fn sql_param(value: &Value) -> ToSqlOutput<'static> {
    ToSqlOutput::Owned(match value {
        Value::Null => Sql::Null,
        Value::Bool(b) => Sql::Integer(i64::from(*b)),
        Value::Number(n) => n.as_i64().map_or_else(|| Sql::Real(n.as_f64().unwrap_or(0.0)), Sql::Integer),
        Value::String(text) => Sql::Text(text.clone()),
        other => Sql::Text(other.to_string()),
    })
}
fn query(db: &rusqlite::Connection, sql: &str, params: &Value) -> Result<Value> {
    let mut statement = db.prepare(sql)?;
    match params {
        Value::Object(named) => {
            for (key, value) in named {
                if let Some(index) = statement.parameter_index(&format!("@{key}"))? {
                    statement.raw_bind_parameter(index, sql_param(value))?;
                }
            }
        }
        list => {
            for (index, value) in list.as_array().into_iter().flatten().enumerate() {
                statement.raw_bind_parameter(index + 1, sql_param(value))?;
            }
        }
    }
    let names: Vec<String> = statement.column_names().into_iter().map(str::to_string).collect();
    if names.is_empty() {
        return Ok(json!({ "changes": statement.raw_execute()? }));
    }
    let mut out = Vec::new();
    let mut rows = statement.raw_query();
    while let Some(row) = rows.next()? {
        let mut object = Map::new();
        for (index, name) in names.iter().enumerate() {
            object.insert(
                name.clone(),
                match row.get_ref(index)? {
                    ValueRef::Null => Value::Null,
                    ValueRef::Integer(n) => json!(n),
                    ValueRef::Real(n) => json!(n),
                    ValueRef::Text(text) => json!(String::from_utf8_lossy(text)),
                    ValueRef::Blob(bytes) => json!({ "$blob": bytes }),
                },
            );
        }
        out.push(Value::Object(object));
    }
    drop(rows);
    Ok(json!({ "rows": out, "changes": db.changes() }))
}

fn expected(value: &Value) -> Option<i64> {
    value["expectedVersion"].as_i64()
}

fn job_result(value: &Value) -> Result<()> {
    value.as_str().map_or(Ok(()), |message| Err(Error::internal(message)))
}
fn stateful(engine: &Engine, state: &mut State, method: &str, a: &Value) -> Result<Option<Value>> {
    let key = a[0].as_u64().unwrap_or(0);
    let gone = || Error::internal("unknown handle");
    Ok(Some(match method {
        "scheduler.new" => {
            let default = Options::default();
            let ms = |name: &str, or: i64| a[0][name].as_i64().unwrap_or(or);
            let options = Options {
                missed_grace_ms: ms("missedGraceMs", default.missed_grace_ms),
                sleep_gap_ms: ms("sleepGapMs", default.sleep_gap_ms),
                give_up_after_ms: ms("giveUpAfterMs", default.give_up_after_ms),
                requeue_window_ms: ms("requeueWindowMs", default.requeue_window_ms),
                retry_delays_ms: serde_json::from_value(a[0]["retryDelaysMs"].clone()).unwrap_or(default.retry_delays_ms),
            };
            let id = state.id();
            state.schedulers.insert(id, Scheduler::new(engine, options));
            json!(id)
        }
        "scheduler.start" => json!(state.schedulers.get_mut(&key).ok_or_else(gone)?.start(engine)?),
        "scheduler.plan" => json!(state.schedulers.get_mut(&key).ok_or_else(gone)?.plan(engine, a[1] == true)?),
        "scheduler.jumped" => json!(state.schedulers.get(&key).ok_or_else(gone)?.jumped(engine.now_ms())),
        "scheduler.observe" => json!(state.schedulers.get_mut(&key).ok_or_else(gone)?.observe(engine.now_ms())),
        "scheduler.end" => json!(state.schedulers.get_mut(&key).ok_or_else(gone)?.end(engine)),
        "scheduler.log" => json!(std::mem::take(&mut state.schedulers.get_mut(&key).ok_or_else(gone)?.log)),
        "scheduler.begin" => {
            let pass = state.schedulers.get_mut(&key).ok_or_else(gone)?.begin(engine, a[1] == true)?;
            let groups: Vec<u64> = pass
                .groups
                .into_iter()
                .map(|group| {
                    let id = state.id();
                    state.groups.insert(id, group);
                    id
                })
                .collect();
            json!({ "periodic": pass.periodic, "groups": groups })
        }
        "scheduler.prepare" => {
            let group = state.groups.remove(&a[1].as_u64().unwrap_or(0)).ok_or_else(gone)?;
            match state.schedulers.get(&key).ok_or_else(gone)?.prepare(engine, group, a[2] == true)? {
                None => Value::Null,
                Some(ready) => {
                    let id = state.id();
                    let value = json!({ "id": id, "payload": ready.payload });
                    state.ready.insert(id, ready);
                    value
                }
            }
        }
        "scheduler.settle" => {
            let ready = state.ready.remove(&a[1].as_u64().unwrap_or(0)).ok_or_else(gone)?;
            let outcome = a[2].as_str().ok_or_else(|| a[3].as_str().unwrap_or("failed"));
            json!(state.schedulers.get_mut(&key).ok_or_else(gone)?.settle(engine, &ready, outcome)?)
        }
        "protection.new" => {
            let id = state.id();
            state.protections.insert(id, Protection::new(engine));
            json!(id)
        }
        "protection.status" => state.protections.get(&key).ok_or_else(gone)?.status(engine)?,
        "protection.start" => json!(state.protections.get_mut(&key).ok_or_else(gone)?.start(engine)?),
        "protection.changed" => {
            let protection = state.protections.get_mut(&key).ok_or_else(gone)?;
            protection.changed(engine.now_ms());
            json!(protection.next_auto())
        }
        "protection.nextAuto" => json!(state.protections.get(&key).ok_or_else(gone)?.next_auto()),
        "protection.begin" | "protection.autoBegin" => {
            let protection = state.protections.get_mut(&key).ok_or_else(gone)?;
            let job =
                if method == "protection.begin" { protection.begin(engine, "manual") } else { protection.auto_begin(engine) }?;
            let id = state.id();
            let value = json!({ "id": id, "target": job.target });
            state.jobs.insert(id, job);
            value
        }
        "protection.run" => {
            let id = a[1].as_u64().unwrap_or(0);
            let job = state.jobs.get(&id).or_else(|| state.restores.get(&id).map(|restore| &restore.job)).ok_or_else(gone)?;
            json!(job.run()?)
        }
        "protection.finish" | "protection.autoFinish" => {
            let job = state.jobs.remove(&a[1].as_u64().unwrap_or(0)).ok_or_else(gone)?;
            let protection = state.protections.get_mut(&key).ok_or_else(gone)?;
            let copied = job_result(&a[2]);
            json!(if method == "protection.finish" { protection.finish(&job, copied) } else { protection.auto_finish(engine, &job, copied) }?)
        }
        "protection.restoreBegin" => {
            let (id, revision) = (a[1].as_str().unwrap_or(""), a[2].as_str().unwrap_or(""));
            let restore = state.protections.get_mut(&key).ok_or_else(gone)?.restore_begin(engine, id, revision, a[3] == true)?;
            let id = state.id();
            state.restores.insert(id, restore);
            json!({ "id": id })
        }
        "protection.restoreFinish" => {
            let restore = state.restores.remove(&a[1].as_u64().unwrap_or(0)).ok_or_else(gone)?;
            let protection = state.protections.get_mut(&key).ok_or_else(gone)?;
            json!(protection.restore_finish(engine, &restore, job_result(&a[2]), a[3] == true)?)
        }
        _ => return Ok(None),
    }))
}

fn dispatch(engine: &Engine, state: &RefCell<State>, method: &str, a: &Value) -> Result<Value> {
    if let Some(value) = stateful(engine, &mut state.borrow_mut(), method, a)? {
        return Ok(value);
    }
    let text = |i: usize| a[i].as_str().unwrap_or_default();
    let origin = a[1]["origin"].as_str();
    Ok(match method {
        "context" => engine.context(),
        "today" => json!(engine.today()),
        "getSetting" => json!(engine.setting(text(0))?),
        "setSetting" => json!(engine.set_setting(text(0), text(1))?),
        "txBegin" => json!(engine.tx_begin()?),
        "txEnd" => json!(engine.tx_end(a[0] == true)?),
        "emit" => {
            const KINDS: [&str; 13] = [
                "periodic.created", "periodic.updated", "periodic.fired", "reminder.fired", "task.created", "task.updated",
                "task.deleted", "series.created", "series.updated", "reminder.updated", "focus.updated", "day.changed",
                "runtime.started",
            ];
            let kind = KINDS.into_iter().find(|kind| *kind == text(0)).ok_or_else(|| Error::internal("unknown event"))?;
            engine.emit(kind, a[1].as_str(), a[2].as_object().cloned());
            Value::Null
        }
        "createTask" => {
            let (task, series) = engine.create_task(&CreateTask::parse(&a[0])?, origin)?;
            json!({ "task": task, "series": series })
        }
        "updateTask" => json!(engine.update_task(text(0), &UpdateTask::parse(&a[1])?)?),
        "getTask" => json!(engine.task(text(0))?),
        "getTaskDetail" => engine.task_detail(text(0))?,
        "completeTask" => json!(engine.complete_task(text(0), expected(&a[1]))?),
        "reopenTask" => json!(engine.reopen_task(text(0), expected(&a[1]))?),
        "cancelTask" => json!(engine.cancel_task(text(0), expected(&a[1]))?),
        "skipTask" => json!(engine.skip_task(text(0), expected(&a[1]))?),
        "deleteTask" => json!(engine.delete_task(text(0), expected(&a[1]))?),
        "snoozeTask" => json!(engine.snooze_task(text(0), &a[1])?),
        "listTrash" => json!(engine.list_trash()?),
        "purgeTask" => json!(engine.purge_task(text(0), a[1].as_i64().unwrap_or(-1))?),
        "restoreTask" => json!(engine.restore_task(text(0), a[1].as_i64().unwrap_or(-1))?),
        "purgeExpiredTrash" => json!(engine.purge_expired_trash(a[0].as_i64().unwrap_or(todocue_core::engine::TRASH_RETENTION_MS))?),
        "listTasks" => json!(engine.list_tasks(&ListQuery::parse(&a[0])?)?),
        "ordering" => json!(engine.ordering()?),
        "moveTask" => engine.move_task(text(0), &a[1])?,
        "resetOrder" => engine.reset_order(&a[0])?,
        "undoOrder" => engine.undo_order(&a[0])?,
        "board" => engine.board()?,
        "todayView" => json!(engine.today_view()?),
        "nextView" => json!(engine.next_view()?),
        "getSeries" => json!(engine.series(text(0))?),
        "listSeries" => json!(engine.list_series(a[0]["status"].as_str())?),
        "getSeriesTasks" => json!(engine.series_tasks(text(0))?),
        "createSeries" => {
            let (series, tasks) = engine.create_series(CreateSeries::parse(&a[0])?, origin)?;
            json!({ "series": series, "tasks": tasks })
        }
        "stopSeries" => {
            let (series, cancelled) = engine.stop_series(text(0), expected(&a[1]))?;
            json!({ "series": series, "cancelledTaskIds": cancelled })
        }
        "ensureSeriesInstances" => json!(engine.ensure_series()?),
        "listReminders" => json!(engine.list_reminders(&a[0])?),
        "unhandledReminders" => json!(engine.unhandled_reminders()?),
        "nextReminderAtMs" => json!(engine.next_reminder_ms()?),
        "dueReminders" => json!(engine.due_reminders()?),
        "emitReminderCue" => {
            let ids: Vec<String> = serde_json::from_value(a[0].clone())?;
            json!(engine.emit_reminder_cue(&ids, a[1] == true)?)
        }
        "markReminderSubmitted" => json!(engine.reminder_submitted(text(0), text(1), a[2].as_str().unwrap_or("submitted"))?),
        "markReminderFailed" => json!(engine.reminder_failed(
            text(0),
            text(1),
            &FailureOptions {
                retry_in_ms: a[2]["retryInMs"].as_i64(),
                max_attempts: a[2]["maxAttempts"].as_i64(),
                give_up_at: a[2]["giveUpAt"].as_str().map(str::to_string),
            }
        )?),
        "requeueFailedReminders" => json!(engine.requeue_failed_reminders(a[0].as_i64().unwrap_or(0))?),
        "reminderDiagnostics" => {
            engine.reminder_diagnostics(a[0].as_i64().unwrap_or(120_000), a[1].as_i64().unwrap_or(86_400_000))?
        }
        "tasksById" => {
            let ids: Vec<String> = serde_json::from_value(a[0].clone())?;
            json!(engine.tasks_by_id(&ids)?)
        }
        "agentReview" => json!(engine.agent_review()?),
        "setAgentReview" => {
            engine.set_agent_review(a[0] == true)?;
            a[0].clone()
        }
        "acceptTask" => json!(engine.accept_task(text(0))?),
        "recordActivity" => json!(engine.record_activity(
            a[0]["origin"].as_str().unwrap_or_default(),
            a[0]["action"].as_str().unwrap_or_default(),
            a[0]["taskId"].as_str(),
            a[0]["title"].as_str()
        )?),
        "listActivity" => json!(engine.activity(a[0].as_i64().unwrap_or(200))?),
        "pruneActivity" => json!(engine.prune_activity()?),
        "idempotencyGet" => json!(engine
            .replayed(text(0))?
            .map(|(hash, status, body)| json!({ "requestHash": hash, "statusCode": status, "body": body }))),
        "idempotencyPut" => json!(engine.remember_reply(text(0), text(1), a[2].as_u64().unwrap_or(0) as u16, text(3))?),
        "pruneIdempotency" => json!(engine.prune_replies(a[0].as_i64().unwrap_or(86_400_000))?),
        "maintain" => {
            let (replies, trash) = engine.maintain()?;
            json!({ "idempotency": replies, "trash": trash })
        }
        "counts" => engine.counts()?,
        "exportBundle" => engine.export()?,
        "projects" => json!(engine.projects()?),
        "review" => engine.week_review(a[0].as_str())?,
        "attachments.list" => json!(engine.attachments(text(0))?),
        "attachments.get" => {
            let (attachment, data) = engine.attachment(text(0), text(1))?;
            json!({ "attachment": attachment, "data": { "$blob": data } })
        }
        "periodic.get" => engine.periodic().get(text(0))?,
        "periodic.list" => json!(engine.periodic().list(a[0].as_str())?),
        "periodic.history" => json!(engine.periodic().history(text(0))?),
        "periodic.occurrence" => json!(engine.periodic().occurrence(text(0))?),
        "periodic.preview" => engine.periodic().preview(&a[0])?,
        "periodic.create" => engine.periodic().create(&a[0])?,
        "periodic.update" => engine.periodic().update(text(0), &a[1])?,
        "periodic.action" => engine.periodic().action(text(0), &a[1])?,
        "periodic.away" => engine.periodic().away(&a[0])?,
        "periodic.claim" => {
            let i = &a[1];
            let (occurrence, token) = (i["occurrenceId"].as_str().unwrap_or(""), i["token"].as_str().unwrap_or(""));
            engine.periodic().claim(text(0), occurrence, i["round"].as_i64().unwrap_or(0), token)?
        }
        "periodic.receipt" => {
            let i = &a[1];
            let (occurrence, token) = (i["occurrenceId"].as_str().unwrap_or(""), i["token"].as_str().unwrap_or(""));
            engine.periodic().receipt(text(0), occurrence, i["round"].as_i64().unwrap_or(0), token, i["displayed"] == true)?
        }
        "periodic.wakeAt" => json!(engine.periodic().wake_at()?),
        "periodic.tick" => json!(engine.periodic().tick(a[0] == true, a[1].as_i64())?),
        "periodic.notification" => {
            json!(engine.periodic().notification(&serde_json::from_value::<Delivery>(a[0].clone())?)?)
        }
        "periodic.delivered" => {
            let outcome = a[1].as_str().ok_or_else(|| a[2].as_str().unwrap_or("failed"));
            json!(engine.periodic().delivered(&serde_json::from_value::<Delivery>(a[0].clone())?, outcome)?)
        }
        "focus.state" => json!(engine.focus().state()?.map(|state| state.value)),
        "focus.snapshot" => engine.focus().snapshot()?,
        "focus.start" => json!(engine.focus().start(Start {
            task_id: a[0]["taskId"].as_str().map(str::to_string),
            minutes: a[0]["minutes"].as_i64().unwrap_or(0),
            auto_pause: a[0]["autoPause"].as_bool().unwrap_or(true),
            language: a[0]["language"].as_str().unwrap_or("zh-CN").to_string(),
        })?),
        "focus.act" => json!(engine.focus().act(
            text(0),
            a[1]["id"].as_str().unwrap_or(""),
            a[1]["expectedVersion"].as_i64().unwrap_or(-1),
            a[1]["minutes"].as_i64().unwrap_or(0)
        )?),
        "focus.away" => {
            let sleeping = a[1]["id"].as_str().zip(a[1]["version"].as_i64());
            json!(engine.focus().away(a[0].as_f64().unwrap_or(0.0), sleeping)?)
        }
        "focus.reconcile" => json!(engine.focus().reconcile(a[0].as_str())?),
        "focus.estimates" => engine.focus().estimates()?,
        "focus.wakeAt" => json!(engine.focus().wake_at(a[0] != false)?),
        "focus.claimAlert" => json!(engine.focus().claim_alert()?),
        "focus.acknowledgeAlert" => json!(engine.focus().acknowledge_alert(text(0))?),
        "sync.exchange" => {
            let others: Vec<Records> = serde_json::from_value(a[1].clone())?;
            json!(engine.sync().exchange(text(0), &others)?)
        }
        "sync.records" => {
            let (records, count, rev) = engine.sync().records(a[0].as_i64().unwrap_or(0), a[1].as_str())?;
            json!({ "records": records, "count": count, "rev": rev })
        }
        "sync.reset" => json!(engine.sync().reset()?),
        "sync.content" => engine.sync().content(text(0))?.map_or(Value::Null, |data| json!({ "$blob": data })),
        "sync.store" => {
            let content: Vec<u8> = serde_json::from_value(a[1].clone())?;
            json!(engine.sync().store(text(0), &content)?)
        }
        "quiet" => {
            let quiet = engine.quiet(a[0] == true)?;
            json!({ "privacy": quiet.privacy, "busy": quiet.busy(), "quietUntil": quiet.quiet_until,
                "focusUntil": quiet.focus_until, "meetingUntil": quiet.meeting_until })
        }
        other => return Err(Error::internal(format!("not ported: {other}"))),
    })
}

fn error_body(error: &Error) -> Value {
    let mut body = error.body();
    body["error"]["sqlite"] = json!(error.sqlite);
    body
}
fn respond(result: Result<Value>) -> String {
    match result {
        Ok(value) => json!({ "value": value }).to_string(),
        Err(error) => error_body(&error).to_string(),
    }
}

#[napi]
pub fn open(id: u32, path: Option<String>, backups: Option<String>) -> String {
    let opened = db::open(path.as_deref().map(Path::new), backups.as_deref().map(Path::new));
    respond(opened.map(|opened| {
        let value = json!({ "schemaVersion": opened.schema_version, "appliedMigrations": opened.applied, "backupPath": opened.backup });
        let session = Session { raw: Some(opened.db), engine: None, clock: Arc::default(), events: Arc::default(), state: RefCell::default() };
        SESSIONS.with(|sessions| sessions.borrow_mut().insert(id, session));
        value
    }))
}

#[napi]
pub fn close(id: u32) {
    SESSIONS.with(|sessions| sessions.borrow_mut().remove(&id));
}

#[napi]
pub fn attach(id: u32, now: f64, timezone: Option<String>, horizon: Option<u32>) -> String {
    SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        let session = sessions.get_mut(&id).expect("open database");
        session.clock.store(now as i64, Ordering::SeqCst);
        let db = session.raw.take().or_else(|| session.engine.take().map(|engine| engine.db)).expect("open database");
        respond(Engine::new(db, Box::new(TestClock(session.clock.clone())), timezone.as_deref()).map(|mut engine| {
            engine.horizon_days = horizon.map_or(30, i64::from);
            let events = session.events.clone();
            engine.listen(Box::new(move |event| events.lock().unwrap().push(json!(event))));
            let zone = json!(engine.timezone);
            session.engine = Some(engine);
            zone
        }))
    })
}

#[napi]
pub fn sql(id: u32, text: String, params: String) -> String {
    SESSIONS.with(|sessions| {
        let sessions = sessions.borrow();
        let Some(session) = sessions.get(&id) else {
            return respond(Err(Error::internal("The database connection is not open")));
        };
        respond(serde_json::from_str(&params).map_err(Error::from).and_then(|params| query(session.db(), &text, &params)))
    })
}

#[napi]
pub fn exec(id: u32, text: String) -> String {
    SESSIONS.with(|sessions| respond(sessions.borrow()[&id].db().execute_batch(&text).map(|_| Value::Null).map_err(Error::from)))
}

#[napi]
pub fn call(id: u32, now: f64, method: String, args: String) -> String {
    SESSIONS.with(|sessions| {
        if method == "setHome" {
            let home = serde_json::from_str::<Vec<String>>(&args).ok().and_then(|mut args| args.pop());
            if let Some(engine) = sessions.borrow_mut().get_mut(&id).and_then(|session| session.engine.as_mut()) {
                engine.home = home.map(Into::into);
            }
            return respond(Ok(Value::Null));
        }
        let sessions = sessions.borrow();
        let Some(session) = sessions.get(&id) else {
            return respond(Err(Error::internal("The database connection is not open")));
        };
        session.clock.store(now as i64, Ordering::SeqCst);
        let engine = session.engine.as_ref().expect("engine");
        let result = serde_json::from_str(&args).map_err(Error::from).and_then(|args| dispatch(engine, &session.state, &method, &args));
        let mut body = match result {
            Ok(value) => json!({ "value": value }),
            Err(error) => error_body(&error),
        };
        body["events"] = json!(std::mem::take(&mut *session.events.lock().unwrap()));
        body.to_string()
    })
}

/// Turn a step into JSON, keeping what cannot leave Rust under a number.
fn step_json(state: &mut State, served: &mut Served, step: Step) -> Value {
    match step {
        Step::Done(response) => {
            json!({ "status": response.status, "headers": response.headers, "body": STANDARD.encode(response.body) })
        }
        Step::Events(greeting) => json!({ "events": greeting }),
        Step::Ask(ask, then) => {
            let id = state.id();
            served.then.insert(id, then);
            let (kind, value) = match ask {
                Ask::Deliver(payload) => ("deliver", payload),
                Ask::Status => ("status", Value::Null),
                Ask::Authorize => ("requestAuthorization", Value::Null),
                Ask::OpenSettings => ("openSystemSettings", Value::Null),
                Ask::Push(push) => ("push", json!({ "url": push.url, "body": push.body })),
                Ask::Sync(_) => ("sync", Value::Null),
                Ask::Copy(job) => {
                    state.copies.insert(id, job);
                    ("copy", json!(id))
                }
            };
            json!({ "ask": kind, "value": value, "then": id })
        }
    }
}
fn clockwork(value: &Value) -> Clockwork {
    Clockwork {
        last_tick: value["lastTick"].as_i64(),
        next_tick: value["nextTick"].as_i64(),
        delivering: value["delivering"] == true,
    }
}
fn answer(value: &Value) -> std::result::Result<Value, String> {
    value["error"].as_str().map_or_else(|| Ok(value["ok"].clone()), |error| Err(error.to_string()))
}

fn serve(engine: &mut Engine, state: &mut State, method: &str, a: &Value) -> Result<Value> {
    if method == "new" {
        let wall = Arc::new(AtomicI64::new(a["wall"].as_i64().unwrap_or(0)));
        let checks: Arc<Mutex<Vec<Value>>> = Arc::default();
        let home = std::path::PathBuf::from(a["home"].as_str().unwrap_or_default());
        engine.home = Some(home.clone());
        let (list, text) = (checks.clone(), |key: &str| a[key].as_str().unwrap_or_default().to_string());
        let info = Info {
            token: text("token"),
            database: text("databasePath"),
            schema_version: a["schemaVersion"].as_i64().unwrap_or(0),
            base_url: text("baseUrl"),
            checks: Box::new(move || list.lock().unwrap().clone()),
        };
        let service = Service::new(engine, info, Box::new(TestClock(wall.clone())));
        let id = state.id();
        let (then, chores, grants) = Default::default();
        state.services.insert(id, Served { service, home, wall, checks, then, chores, grants });
        return Ok(json!(id));
    }
    let key = a["service"].as_u64().unwrap_or(0);
    let mut served = state.services.remove(&key).ok_or_else(|| Error::internal("unknown service"))?;
    served.wall.store(a["wall"].as_i64().unwrap_or(0), Ordering::SeqCst);
    engine.home = Some(served.home.clone());
    let number = |name: &str| a[name].as_u64().unwrap_or(0);
    let result = match method {
        "start" => {
            served.service.start(engine);
            Value::Null
        }
        "handle" => {
            *served.checks.lock().unwrap() = a["checks"].as_array().cloned().unwrap_or_default();
            let headers: Vec<(String, String)> = serde_json::from_value(a["headers"].clone())?;
            let body = STANDARD.decode(a["body"].as_str().unwrap_or_default()).unwrap_or_default();
            let (verb, url) = (a["method"].as_str().unwrap_or_default(), a["url"].as_str().unwrap_or_default());
            let request = Request { method: verb, url, headers: &headers, body: &body };
            let step = served.service.handle(engine, &request, clockwork(&a["clockwork"]));
            step_json(state, &mut served, step)
        }
        "resume" => {
            let then = served.then.remove(&number("then")).ok_or_else(|| Error::internal("unknown step"))?;
            let step = served.service.resume(engine, *then, answer(&a["answer"]), a["delivering"] == true);
            step_json(state, &mut served, step)
        }
        "copy" => {
            let job = state.copies.remove(&number("job")).ok_or_else(|| Error::internal("unknown copy"))?;
            match job.run() {
                Ok(()) => Value::Null,
                Err(error) => json!(error.message),
            }
        }
        "chores" => {
            let chores = served.service.chores(engine).into_iter().map(|chore| {
                let id = state.id();
                let value = match &chore {
                    Chore::Wrap(payload) | Chore::Focus { payload, .. } => json!({ "id": id, "payload": payload }),
                    Chore::Backup(job) => {
                        state.copies.insert(id, job.clone());
                        json!({ "id": id, "copy": id })
                    }
                };
                served.chores.insert(id, chore);
                value
            });
            chores.collect()
        }
        "choreDone" => {
            let chore = served.chores.remove(&number("chore")).ok_or_else(|| Error::internal("unknown chore"))?;
            served.service.chore_done(engine, chore, answer(&a["answer"]));
            Value::Null
        }
        "settle" => {
            served.service.settle_events(engine);
            Value::Null
        }
        "grant" => match engine.toasts().grant(&a["payload"])? {
            None => Value::Null,
            Some(grant) => {
                let id = state.id();
                let value = json!({ "id": id, "tickets": grant.tickets });
                served.grants.insert(id, grant);
                value
            }
        },
        "revoke" => {
            if let Some(grant) = served.grants.remove(&number("grant")) {
                engine.toasts().revoke(&grant)?;
            }
            Value::Null
        }
        "close" => {
            served.service.close(engine);
            return Ok(Value::Null);
        }
        other => return Err(Error::internal(format!("unknown service call: {other}"))),
    };
    let next = served.service.chores_at();
    let log = std::mem::take(&mut served.service.log);
    state.services.insert(key, served);
    Ok(json!({ "result": result, "next": next, "log": log }))
}

#[napi]
pub fn service(id: u32, now: f64, method: String, args: String) -> String {
    SESSIONS.with(|sessions| {
        let mut sessions = sessions.borrow_mut();
        let Some(session) = sessions.get_mut(&id) else {
            return respond(Err(Error::internal("The database connection is not open")));
        };
        session.clock.store(now as i64, Ordering::SeqCst);
        let engine = session.engine.as_mut().expect("engine");
        let result = serde_json::from_str(&args)
            .map_err(Error::from)
            .and_then(|args| serve(engine, &mut session.state.borrow_mut(), &method, &args));
        let mut body = match result {
            Ok(value) => json!({ "value": value }),
            Err(error) => error_body(&error),
        };
        body["events"] = json!(std::mem::take(&mut *session.events.lock().unwrap()));
        body.to_string()
    })
}
