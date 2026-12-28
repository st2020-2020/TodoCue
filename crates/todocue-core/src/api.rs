//! The local API (`docs/api.md`) without a network: a request in, a response out.
//!
//! Some requests need the outside world first (the notifier, a file copy). Those return
//! `Step::Ask`; the host does what is asked without holding the engine and hands the answer to
//! `resume`. The same goes for `chores`: the focus timer, the end-of-day wrap-up and the daily
//! backup.

use crate::{
    attachments::Upload,
    engine::{versioned, CreateTask, Engine, ListQuery, UpdateTask},
    error::{Code, Error, Result},
    focus::{Start, MAX_MINUTES},
    ids,
    input::{self, Reader},
    model::Event,
    phone::{self, Phone, Push},
    planner::Planner,
    policy::{Changes, Hours, Policy},
    protection::{CopyJob, Protection, Restore},
    series::CreateSeries,
    sync,
    time::{iso, Clock, DAY_MS, HOUR_MS, MINUTE_MS},
    VERSION,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::VecDeque,
    path::PathBuf,
    sync::{Arc, Mutex},
};

const BODY_LIMIT: usize = 1024 * 1024;
const ATTACHMENT_BODY_LIMIT: usize = 42 * 1024 * 1024;
/// Events kept for clients that reconnect with `Last-Event-ID`.
const EVENTS_KEPT: usize = 500;
/// While a focus session runs, the clock is looked at this often; a gap of `SLEPT_MS` means the
/// machine slept.
const FOCUS_LOOK_MS: i64 = 15_000;
const SLEPT_MS: i64 = 180_000;

pub struct Request<'r> {
    pub method: &'r str,
    /// Path and query.
    pub url: &'r str,
    /// Names in lower case.
    pub headers: &'r [(String, String)],
    pub body: &'r [u8],
}
impl Request<'_> {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }
    fn path(&self) -> &str {
        self.url.split('?').next().unwrap_or("")
    }
}

#[derive(Debug, Default)]
pub struct Response {
    pub status: u16,
    pub headers: Vec<(&'static str, String)>,
    pub body: Vec<u8>,
}
impl Response {
    fn json(status: u16, value: &Value) -> Self {
        Self::text(status, value.to_string())
    }
    fn text(status: u16, body: String) -> Self {
        let kind = ("content-type", "application/json; charset=utf-8".to_string());
        Self { status, headers: vec![kind], body: body.into_bytes() }
    }
    fn error(error: &Error) -> Self {
        let hidden = Error::new(Code::Internal, "internal error");
        Self::json(error.code.http_status(), &if error.unexpected { hidden } else { error.clone() }.body())
    }
}

/// What a request needs from outside before it can be answered.
pub enum Ask {
    /// Show this notification; answer with the channel it used.
    Deliver(Value),
    /// The notifier's status object.
    Status,
    Authorize,
    OpenSettings,
    /// Run the copy; answer `Ok(null)`.
    Copy(CopyJob),
    /// Send it; answer `{ status, text }`, or `Err` when nobody answered.
    Push(Push),
    /// Answer with the state of syncing, or `Err` with why not, as JSON (see `not_synced`).
    Sync(sync::Ask),
}
pub type Answer = std::result::Result<Value, String>;

pub enum Step {
    Done(Response),
    Ask(Ask, Box<Then>),
    /// Keep the connection open as an event stream, starting with these frames.
    Events(String),
}
/// What to do with the answer.
pub struct Then {
    next: Next,
    finish: Finish,
}
enum Next {
    Doctor(Clockwork),
    Authorized,
    Opened,
    Tested,
    Pushed,
    Synced,
    Workflow { task: String, wait: String },
    Backup(CopyJob),
    Restore(Restore),
}
/// What happens to every write once its reply is known.
#[derive(Default)]
struct Finish {
    replay: Option<(String, String)>,
    activity: Option<(String, String, String)>,
    private: bool,
}

/// What the scheduler's host knows, for `doctor` and restores.
#[derive(Clone, Copy, Debug, Default)]
pub struct Clockwork {
    pub last_tick: Option<i64>,
    pub next_tick: Option<i64>,
    pub delivering: bool,
}

pub struct Info {
    pub token: String,
    pub database: String,
    pub schema_version: i64,
    pub base_url: String,
    /// More rows for `doctor`, about how this host is installed.
    pub checks: Box<dyn Fn() -> Vec<Value> + Send>,
}

pub enum Chore {
    Wrap(Value),
    Focus { id: String, payload: Value },
    Backup(CopyJob),
}

pub struct Service {
    pub info: Info,
    planner: Planner,
    protection: Protection,
    clock: Box<dyn Clock>,
    started: i64,
    recent: VecDeque<Event>,
    inbox: Arc<Mutex<Vec<Event>>>,
    listener: u64,
    focus_next: Option<i64>,
    /// The running focus session when it was last looked at: wall clock, engine clock, id, version.
    focus_seen: Option<(i64, i64, String, i64)>,
    focus_alerting: bool,
    planner_retry: Option<i64>,
    /// How the latest message to the phone went; the host writes it too.
    pub phone_last: Arc<Mutex<Value>>,
    pub log: Vec<String>,
}

type Handler<'a> = Result<Outcome>;
enum Outcome {
    Reply(u16, Value),
    File { name: String, kind: String, data: Vec<u8> },
    Ask(Ask, Next),
}
fn ok(value: Value) -> Handler<'static> {
    Ok(Outcome::Reply(200, value))
}

fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0, |diff, (a, b)| diff | (a ^ b)) == 0
}
fn decode(text: &str, plus: bool) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let escaped = (bytes[i] == b'%').then(|| text.get(i + 1..i + 3)).flatten();
        match escaped.and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
            Some(byte) => {
                out.push(byte);
                i += 3;
                continue;
            }
            None => out.push(if plus && bytes[i] == b'+' { b' ' } else { bytes[i] }),
        }
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}
fn query(url: &str) -> Value {
    let mut out = Map::new();
    for pair in url.split_once('?').map_or("", |(_, query)| query).split('&').filter(|pair| !pair.is_empty()) {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        let (key, value) = (decode(key, true), Value::String(decode(value, true)));
        match out.get_mut(&key) {
            Some(Value::Array(items)) => items.push(value),
            Some(first) => *first = json!([first.take(), value]),
            None => {
                out.insert(key, value);
            }
        }
    }
    Value::Object(out)
}
/// `status=todo,done` as a list.
fn with_status_list(mut query: Value) -> Value {
    if let Some(list) = query["status"].as_str().filter(|text| text.contains(',')) {
        query["status"] = list.split(',').collect();
    }
    query
}
fn encode_component(text: &str) -> String {
    text.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
        out
    })
}
fn is_origin(value: &str) -> bool {
    let name = |c: char| c.is_ascii_alphanumeric() || "_ .()-".contains(c);
    value == "cli"
        || value == "mcp"
        || value.strip_prefix("mcp:").is_some_and(|client| (1..=60).contains(&client.len()) && client.chars().all(name))
}
/// What a write is called in the activity log.
fn action_name(method: &str, parts: &[&str]) -> Option<&'static str> {
    Some(match (method, parts) {
        ("POST", ["tasks"]) => "create",
        ("POST", ["series"]) => "create_series",
        ("PATCH", ["tasks", _]) => "update",
        ("DELETE", ["tasks", _]) => "delete",
        ("POST", ["tasks", _, action]) => ["complete", "reopen", "cancel", "skip", "snooze"].into_iter().find(|a| a == action)?,
        ("POST", ["series", _, "stop"]) => "stop_series",
        ("POST" | "PATCH" | "DELETE", ["periodic-reminders", ..]) => "periodic",
        ("PATCH", ["tasks", _, "checklist"]) => "checklist",
        _ => return None,
    })
}
pub fn frame(event: &Event, with_id: bool) -> String {
    let id = if with_id { format!("id: {}\n", event.seq) } else { String::new() };
    format!("{id}event: {}\ndata: {}\n\n", event.kind, json!(event))
}
fn bad(status: u16, message: &str) -> Response {
    Response::json(status, &Error::validation(message).body())
}
fn versioned_confirm(value: &Value, confirm: bool) -> Result<i64> {
    let mut input = Reader::new(value);
    let version = input.required("expectedVersion", input::int(1, i64::MAX));
    if confirm {
        confirmed(&mut input);
    }
    input.finish().map(|_| version)
}
fn confirmed(input: &mut Reader) {
    if input.raw("confirm") != Some(&Value::Bool(true)) {
        input.issue("confirm", "Invalid input: expected true");
    }
}

impl Service {
    /// `engine.home` must be set first. `clock` is the wall clock, which tests keep apart from the
    /// engine's.
    pub fn new(engine: &Engine, info: Info, clock: Box<dyn Clock>) -> Self {
        let inbox: Arc<Mutex<Vec<Event>>> = Arc::default();
        let seen = inbox.clone();
        let listener = engine.listen(Box::new(move |event| seen.lock().unwrap().push(event.clone())));
        Self {
            info,
            planner: Planner::load(engine),
            protection: Protection::new(engine),
            started: clock.now_ms(),
            clock,
            recent: VecDeque::new(),
            inbox,
            listener,
            focus_next: None,
            focus_seen: None,
            focus_alerting: false,
            planner_retry: None,
            phone_last: Arc::default(),
            log: Vec::new(),
        }
    }
    pub fn close(&self, engine: &Engine) {
        engine.unlisten(self.listener);
    }

    // ---- requests ------------------------------------------------------------------------------

    pub fn handle(&mut self, engine: &Engine, request: &Request, clockwork: Clockwork) -> Step {
        let path = request.path();
        let parts: Vec<String> = path.strip_prefix("/v1/").unwrap_or("").split('/').map(|part| decode(part, false)).collect();
        let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
        let public = request.url == "/" || request.url == "/v1/health";
        let bearer = request.header("authorization").and_then(|value| value.strip_prefix("Bearer "));
        if !public && !bearer.is_some_and(|token| !self.info.token.is_empty() && same(token.trim(), &self.info.token)) {
            return Step::Done(Response::error(&Error::new(Code::Unauthorized, "missing or invalid token")));
        }
        if request.method == "GET" && path == "/v1/events" {
            return Step::Events(self.greeting(request.header("last-event-id")));
        }
        let mut finish = Finish { private: parts.get(2) == Some(&"workflow"), ..Finish::default() };
        let body = match Self::body(request, &parts) {
            Ok(body) => body,
            Err(response) => return Step::Done(response),
        };
        let write = matches!(request.method, "POST" | "PATCH");
        if let Some(key) = request.header("idempotency-key").filter(|key| write && !key.is_empty()) {
            let scoped = format!("{} {path} {key}", request.method);
            let hash = ids::hex(&Sha256::digest(body.to_string()));
            match engine.replayed(&scoped) {
                Ok(Some((previous, ..))) if previous != hash && parts != ["toast-actions"] => {
                    let error =
                        Error::new(Code::IdempotencyMismatch, "Idempotency-Key was already used with a different request");
                    return Step::Done(Response::error(&error));
                }
                Ok(Some((_, status, reply))) => {
                    let mut response = Response::text(status, reply);
                    response.headers.push(("idempotent-replayed", "true".into()));
                    return Step::Done(response);
                }
                Ok(None) => finish.replay = Some((scoped, hash)),
                Err(error) => return Step::Done(self.failed(&error)),
            }
        }
        let origin = request.header("x-todocue-origin").filter(|origin| is_origin(origin));
        if let (Some(origin), Some(action)) = (origin, action_name(request.method, &parts)) {
            let id = if parts[0] == "tasks" { parts.get(1).copied().unwrap_or("") } else { "" };
            finish.activity = Some((origin.into(), action.into(), id.into()));
        }
        let outcome = if path == "/" && request.method == "GET" {
            ok(json!({ "name": "todocue", "runtimeVersion": VERSION }))
        } else if path.starts_with("/v1/") {
            self.route(engine, request, &parts, &body, origin, clockwork)
        } else {
            Self::unknown(request)
        };
        let step = self.answer(engine, outcome, finish);
        self.settle_events(engine);
        step
    }

    pub fn resume(&mut self, engine: &Engine, then: Then, answer: Answer, delivering: bool) -> Step {
        let outcome = self.continued(engine, then.next, answer, delivering);
        let step = self.answer(engine, outcome, then.finish);
        self.settle_events(engine);
        step
    }

    fn answer(&mut self, engine: &Engine, outcome: Handler, finish: Finish) -> Step {
        let mut response = match outcome {
            Ok(Outcome::Ask(ask, next)) => return Step::Ask(ask, Box::new(Then { next, finish })),
            Ok(Outcome::File { name, kind, data }) => Response {
                status: 200,
                headers: vec![
                    ("x-content-type-options", "nosniff".into()),
                    ("cache-control", "private, no-store".into()),
                    (
                        "content-disposition",
                        format!("attachment; filename=\"attachment\"; filename*=UTF-8''{}", encode_component(&name)),
                    ),
                    ("content-type", kind),
                ],
                body: data,
            },
            Ok(Outcome::Reply(status, value)) => {
                let text = value.to_string();
                if let Some((key, hash)) = &finish.replay {
                    if let Err(error) = engine.remember_reply(key, hash, status, &text) {
                        return Step::Done(self.failed(&error));
                    }
                }
                if let Some((origin, action, id)) = &finish.activity {
                    let task = [&value["task"], &value["series"], &value["tasks"][0]].into_iter().find(|task| task.is_object());
                    let task = task.cloned().unwrap_or_default();
                    let id = task["id"].as_str().or(Some(id.as_str()).filter(|id| !id.is_empty()));
                    let title = task["title"].as_str().map(str::to_string);
                    let title = title.or_else(|| engine.task(id?).ok().map(|task| task.title));
                    // The audit trail must never fail the write it describes.
                    let _ = engine.record_activity(origin, action, id, title.as_deref());
                }
                Response::text(status, text)
            }
            Err(error) => self.failed(&error),
        };
        if finish.private {
            response.headers.push(("cache-control", "private, no-store".into()));
        }
        Step::Done(response)
    }
    fn failed(&mut self, error: &Error) -> Response {
        if error.unexpected {
            self.log.push(format!("unhandled error: {}", error.message));
        }
        Response::error(error)
    }

    fn body(request: &Request, parts: &[&str]) -> std::result::Result<Value, Response> {
        if matches!(request.method, "GET" | "HEAD") {
            return Ok(Value::Null);
        }
        let limit = match (request.method, parts) {
            ("POST", ["toast-actions"]) => 256,
            ("PATCH", ["tasks", _, "workflow"]) => 192 * 1024,
            ("POST", ["tasks", _, "workflow", "events"]) => 1024,
            ("POST", ["tasks"] | ["tasks", _, "attachments"]) | ("PATCH", ["tasks", _]) => ATTACHMENT_BODY_LIMIT,
            _ => BODY_LIMIT,
        };
        if request.body.len() > limit {
            return Err(bad(413, "Request body is too large"));
        }
        let kind = request.header("content-type").unwrap_or("");
        let json = kind.split(';').next().unwrap_or("").trim().eq_ignore_ascii_case("application/json");
        if request.body.is_empty() {
            return if json {
                Err(bad(400, "Body cannot be empty when content-type is set to 'application/json'"))
            } else {
                Ok(Value::Null)
            };
        }
        if !json {
            return Err(bad(415, &format!("Unsupported Media Type: {kind}")));
        }
        serde_json::from_slice(request.body).map_err(|_| bad(400, "Body is not valid JSON"))
    }
    fn unknown(request: &Request) -> Handler<'static> {
        Err(Error::new(Code::NotFound, format!("route {} {} not found", request.method, request.url)))
    }

    fn route(&mut self, engine: &Engine, request: &Request, parts: &[&str], body: &Value, origin: Option<&str>, clockwork: Clockwork) -> Handler<'static> {
        let task = |task: Result<crate::model::Task>| ok(json!({ "task": task? }));
        let reminder = |reminder: Result<Value>| ok(json!({ "reminder": reminder? }));
        match (request.method, parts) {
            ("GET", ["health"]) => ok(json!({ "ok": true, "runtimeVersion": VERSION, "pid": std::process::id() })),
            ("GET", ["context"]) => ok(engine.context()),
            ("GET", ["board"]) => ok(engine.board()?),
            ("GET", ["today"]) => ok(json!(engine.today_view()?)),
            ("GET", ["next"]) => ok(json!(engine.next_view()?)),
            ("GET", ["projects"]) => ok(json!({ "projects": engine.projects()? })),
            ("GET", ["review"]) => {
                let query = query(request.url);
                let mut input = Reader::new(&query);
                let date = input.optional("date", input::date);
                input.finish_loose()?;
                ok(engine.week_review(date.as_deref())?)
            }
            ("GET", ["export"]) => ok(engine.export()?),
            ("GET", ["desktop", "state"]) => ok(self.desktop_state(engine)?),
            ("GET", ["doctor"]) => Ok(Outcome::Ask(Ask::Status, Next::Doctor(clockwork))),

            ("GET", ["tasks"]) => {
                let query = ListQuery::parse(&with_status_list(query(request.url)))?;
                ok(json!({ "tasks": engine.list_tasks(&query)? }))
            }
            ("POST", ["tasks"]) => {
                let (task, series) = engine.create_task(&CreateTask::parse(body)?, origin)?;
                Ok(Outcome::Reply(201, json!({ "task": task, "series": series })))
            }
            ("GET", ["tasks", id]) => ok(engine.task_detail(id)?),
            ("PATCH", ["tasks", id]) => task(engine.update_task(id, &UpdateTask::parse(body)?)),
            ("DELETE", ["tasks", id]) => ok(json!({ "deleted": true, "task": engine.delete_task(id, versioned(body)?)? })),
            ("POST", ["tasks", id, "complete"]) => task(engine.complete_task(id, versioned(body)?)),
            ("POST", ["tasks", id, "reopen"]) => task(engine.reopen_task(id, versioned(body)?)),
            ("POST", ["tasks", id, "cancel"]) => task(engine.cancel_task(id, versioned(body)?)),
            ("POST", ["tasks", id, "skip"]) => task(engine.skip_task(id, versioned(body)?)),
            ("POST", ["tasks", id, "snooze"]) => task(engine.snooze_task(id, body)),
            ("POST", ["tasks", id, "accept"]) => task(engine.accept_task(id)),
            ("POST", ["tasks", id, "move"]) => ok(engine.move_task(id, body)?),
            ("POST", ["ordering", "reset"]) => ok(engine.reset_order(body)?),
            ("POST", ["ordering", "undo"]) => ok(engine.undo_order(body)?),

            ("GET", ["tasks", id, "attachments"]) => ok(json!({ "attachments": engine.task(id)?.attachments })),
            ("POST", ["tasks", id, "attachments"]) => {
                let mut input = Reader::new(body);
                let files = Upload::read_list(&mut input, "files", 1);
                if files.is_none() && body["files"].is_null() {
                    input.issue("files", "Invalid input: expected array, received undefined");
                }
                let expected_version = input.optional("expectedVersion", input::any_int);
                input.finish()?;
                let patch = UpdateTask { add_attachments: files.unwrap_or_default(), expected_version, ..UpdateTask::default() };
                Ok(Outcome::Reply(201, json!({ "task": engine.update_task(id, &patch)? })))
            }
            ("GET", ["tasks", id, "attachments", file]) => {
                let (attachment, data) = engine.attachment(id, file)?;
                ok(json!({ "attachment": attachment, "dataBase64": STANDARD.encode(data) }))
            }
            ("GET", ["tasks", id, "attachments", file, "content"]) => {
                let (attachment, data) = engine.attachment(id, file)?;
                Ok(Outcome::File { name: attachment.name, kind: attachment.media_type, data })
            }
            ("DELETE", ["tasks", id, "attachments", file]) => {
                let expected_version = versioned(body)?;
                let remove_attachments = vec![file.to_string()];
                task(engine.update_task(id, &UpdateTask { remove_attachments, expected_version, ..UpdateTask::default() }))
            }
            ("GET", ["tasks", id, "checklist"]) => ok(engine.checklists().snapshot(id)?),
            ("PATCH", ["tasks", id, "checklist"]) => ok(engine.checklists().change(id, body)?),
            ("GET", ["checklists", "templates"]) => ok(engine.checklists().templates()?),
            ("PATCH", ["checklists", "templates"]) => ok(engine.checklists().change_template(body)?),
            ("POST", ["checklists", "apply"]) => ok(engine.checklists().apply(body)?),

            ("GET", ["tasks", id, "workflow"]) => ok(engine.workflow().get(id)?),
            ("PATCH", ["tasks", id, "workflow"]) => ok(engine.workflow().patch(id, body)?),
            ("POST", ["tasks", id, "workflow", "events"]) => {
                let claim = engine.workflow().claim(id, body)?;
                match claim.payload {
                    Some(payload) => {
                        Ok(Outcome::Ask(Ask::Deliver(payload), Next::Workflow { task: id.to_string(), wait: claim.wait_id }))
                    }
                    None => ok(json!({ "triggered": claim.triggered, "status": claim.status })),
                }
            }

            ("GET", ["agent-review"]) => ok(json!({ "enabled": engine.agent_review()? })),
            ("PUT", ["agent-review"]) => {
                let mut input = Reader::new(body);
                let enabled = input.required("enabled", input::boolean);
                input.finish_loose()?;
                engine.set_agent_review(enabled)?;
                ok(json!({ "enabled": enabled }))
            }
            ("GET", ["activity"]) => {
                let limit = query(request.url)["limit"].as_str().and_then(|limit| limit.parse::<f64>().ok());
                let limit = limit.filter(|limit| limit.is_finite()).unwrap_or(200.0);
                ok(json!({ "entries": engine.activity(limit as i64)? }))
            }

            ("GET", ["series"]) => {
                let query = query(request.url);
                let status = query["status"].as_str().filter(|status| !status.is_empty());
                if status.is_some_and(|status| status != "active" && status != "stopped") {
                    return Err(Error::validation("status must be active or stopped"));
                }
                ok(json!({ "series": engine.list_series(status)? }))
            }
            ("POST", ["series"]) => {
                let (series, tasks) = engine.create_series(CreateSeries::parse(body)?, origin)?;
                Ok(Outcome::Reply(201, json!({ "series": series, "tasks": tasks })))
            }
            ("GET", ["series", id]) => ok(json!({ "series": engine.series(id)?, "tasks": engine.series_tasks(id)? })),
            ("POST", ["series", id, "stop"]) => {
                let (series, cancelled) = engine.stop_series(id, versioned(body)?)?;
                ok(json!({ "series": series, "cancelledTaskIds": cancelled }))
            }

            ("GET", ["reminders"]) => {
                ok(json!({ "reminders": engine.list_reminders(&with_status_list(query(request.url)))? }))
            }
            ("POST", ["reminders", "retry-failed"]) => ok(json!({ "requeued": engine.requeue_failed_reminders(DAY_MS)? })),
            ("GET", ["inbox"]) => ok(json!({ "reminders": engine.inbox()? })),
            ("POST", ["inbox", "batch"]) => ok(engine.inbox_batch(body)?),
            ("POST", ["inbox", "undo"]) => ok(engine.inbox_undo(body)?),

            ("GET", ["periodic-reminders"]) => {
                ok(json!({ "reminders": engine.periodic().list(query(request.url)["q"].as_str())? }))
            }
            ("POST", ["periodic-reminders"]) => {
                Ok(Outcome::Reply(201, json!({ "reminder": engine.periodic().create(body)? })))
            }
            ("POST", ["periodic-reminders", "preview"]) => ok(engine.periodic().preview(body)?),
            ("POST", ["periodic-reminders", "away"]) => ok(engine.periodic().away(body)?),
            ("GET", ["periodic-reminders", id]) => reminder(engine.periodic().get(id)),
            ("PATCH", ["periodic-reminders", id]) => reminder(engine.periodic().update(id, body)),
            ("GET", ["periodic-reminders", id, "occurrences"]) => {
                ok(json!({ "occurrences": engine.periodic().history(id)? }))
            }
            ("POST", ["periodic-reminders", id, "action"]) => {
                let result = engine.periodic().action(id, body)?;
                ok(if result.get("deleted").is_some() { result } else { json!({ "reminder": result }) })
            }
            ("POST", ["periodic-reminders", id, step @ ("claim" | "receipt")]) => {
                let mut input = Reader::new(body);
                let occurrence = input.required("occurrenceId", input::string);
                let round = input.required("round", input::any_int);
                let token = input.required("token", input::text(1, 128));
                let displayed = *step == "receipt" && input.required("displayed", input::boolean);
                input.finish()?;
                reminder(match *step {
                    "claim" => engine.periodic().claim(id, &occurrence, round, &token),
                    _ => engine.periodic().receipt(id, &occurrence, round, &token, displayed),
                })
            }

            (_, ["focus", rest @ ..]) => self.focus(engine, request, rest, body),
            ("GET", ["planner"]) => ok(self.planner.snapshot(engine)?),
            ("PATCH", ["planner"]) => {
                self.planner.update(engine, body)?;
                ok(self.planner.snapshot(engine)?)
            }
            ("GET", ["reminder-policy"]) => ok(self.policy(engine)?),
            ("PATCH", ["reminder-policy"]) => {
                let (home, changes) = (Self::home(engine)?, policy_changes(body)?);
                Policy::update(&home, engine.now_ms(), &engine.timezone, changes)?;
                engine.emit("reminder.updated", Some("policy"), None);
                ok(self.policy(engine)?)
            }

            ("GET", ["phone"]) => ok(self.phone(&Phone::load(&Self::home(engine)?))),
            ("PATCH", ["phone"]) => ok(self.phone(&Phone::update(&Self::home(engine)?, body)?)),
            ("POST", ["phone", "test"]) => {
                let mut input = Reader::new(body);
                let language = input.optional("language", input::one_of(&["zh-CN", "en"]));
                input.finish()?;
                let push = Phone::load(&Self::home(engine)?).test(language.as_deref() == Some("en"))?;
                Ok(Outcome::Ask(Ask::Push(push), Next::Pushed))
            }

            ("GET", ["sync"]) => Ok(Outcome::Ask(Ask::Sync(sync::Ask::Show), Next::Synced)),
            ("POST", ["sync", "connect"]) => Ok(Outcome::Ask(Ask::Sync(sync::Ask::connect(body)?), Next::Synced)),
            ("POST", ["sync", "run"]) => Ok(Outcome::Ask(Ask::Sync(sync::Ask::Run), Next::Synced)),
            ("POST", ["sync", "disconnect"]) => Ok(Outcome::Ask(Ask::Sync(sync::Ask::Disconnect), Next::Synced)),
            ("DELETE", ["sync", "devices", id]) => Ok(Outcome::Ask(Ask::Sync(sync::Ask::Remove(id.to_string())), Next::Synced)),

            ("GET", ["protection"]) => ok(self.protection.status(engine)?),
            ("POST", ["trash", id, "restore"]) => task(engine.restore_task(id, versioned_confirm(body, false)?)),
            ("DELETE", ["trash", id]) => {
                engine.purge_task(id, versioned_confirm(body, true)?)?;
                ok(json!({ "deleted": true, "id": id }))
            }
            ("POST", ["backups"]) => {
                Reader::new(body).finish()?;
                let job = self.protection.begin(engine, "manual")?;
                Ok(Outcome::Ask(Ask::Copy(job.clone()), Next::Backup(job)))
            }
            ("POST", ["backups", id, "restore"]) => {
                let mut input = Reader::new(body);
                confirmed(&mut input);
                let revision = input.required("revision", input::text(1, 128));
                input.finish()?;
                let restore = self.protection.restore_begin(engine, id, &revision, clockwork.delivering)?;
                Ok(Outcome::Ask(Ask::Copy(restore.job.clone()), Next::Restore(restore)))
            }

            ("POST", ["toast-actions"]) => {
                let ticket = body["ticket"].as_str().filter(|ticket| {
                    ticket.len() == 64
                        && ticket.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                        && body.as_object().is_some_and(|body| body.len() == 1)
                        && !request.url.contains('?')
                        && request.header("idempotency-key").is_none()
                });
                let result = ticket.map(|ticket| engine.toasts().redeem(ticket)).transpose()?.flatten();
                ok(result.ok_or_else(|| Error::invalid_state("Notification action is invalid or expired"))?)
            }

            ("POST", ["notifications", "request-authorization"]) => Ok(Outcome::Ask(Ask::Authorize, Next::Authorized)),
            ("POST", ["notifications", "open-settings"]) => Ok(Outcome::Ask(Ask::OpenSettings, Next::Opened)),
            ("POST", ["notifications", "test"]) => {
                let text = |key: &str, default: &str| body[key].as_str().unwrap_or(default).to_string();
                let payload = json!({
                    "id": format!("todocue-test-{}", self.clock.now_ms()),
                    "title": text("title", "TodoCue 测试通知"), "body": text("body", "看到这条通知，说明提醒可以正常显示。"),
                    "english": { "title": text("title", "TodoCue test notification"),
                        "body": text("body", "If you can see this message, notifications are working.") },
                    "thread": "todocue.test",
                });
                Ok(Outcome::Ask(Ask::Deliver(payload), Next::Tested))
            }
            _ => Self::unknown(request),
        }
    }

    fn continued(&mut self, engine: &Engine, next: Next, answer: Answer, delivering: bool) -> Handler<'static> {
        let copied = |answer: Answer| answer.map(|_| ()).map_err(Error::internal);
        match next {
            Next::Doctor(clockwork) => ok(self.doctor(engine, &answer.unwrap_or_default(), clockwork)?),
            Next::Authorized => {
                let status = answer.map_err(Error::internal)?;
                // Reminders that failed while notifications were off go out now instead of staying lost.
                let allowed = matches!(status["authorization"].as_str(), Some("authorized" | "provisional"));
                let requeued = if allowed { engine.requeue_failed_reminders(DAY_MS)? } else { 0 };
                ok(json!({
                    "requeued": requeued, "authorization": status["authorization"], "available": status["available"],
                    "detail": status["detail"], "needsSystemSettings": status["needsSystemSettings"] == true,
                }))
            }
            Next::Opened => {
                let result = answer.map_err(Error::internal)?;
                ok(json!({ "ok": result["ok"], "url": result["url"] }))
            }
            Next::Tested => {
                let channel = answer.map_err(|message| Error::new(Code::Unavailable, message))?;
                ok(json!({ "ok": true, "channel": channel }))
            }
            Next::Pushed => {
                let sent = answer.and_then(|reply| {
                    let status = reply["status"].as_u64().and_then(|status| u16::try_from(status).ok()).unwrap_or(0);
                    phone::accepted(status, reply["text"].as_str().unwrap_or(""))
                });
                *self.phone_last.lock().unwrap() = json!({ "at": engine.now(), "ok": sent.is_ok(), "error": sent.as_ref().err() });
                sent.map_err(|message| Error::new(Code::Unavailable, message))?;
                ok(self.phone(&Phone::load(&Self::home(engine)?)))
            }
            Next::Synced => ok(answer.map_err(|text| not_synced(&text))?),
            Next::Workflow { task, wait } => {
                engine.workflow().settle(&task, &wait, answer.is_ok())?;
                ok(json!({ "triggered": true, "status": if answer.is_ok() { "submitted" } else { "failed" } }))
            }
            Next::Backup(job) => {
                Ok(Outcome::Reply(201, json!({ "backup": self.protection.finish(&job, copied(answer))? })))
            }
            Next::Restore(restore) => {
                let safety = self.protection.restore_finish(engine, &restore, copied(answer), delivering)?;
                ok(json!({ "safety": safety }))
            }
        }
    }

    fn phone(&self, phone: &Phone) -> Value {
        phone.snapshot(&self.phone_last.lock().unwrap())
    }
    fn home(engine: &Engine) -> Result<PathBuf> {
        engine.home.clone().ok_or_else(|| Error::invalid_state("This runtime has no data directory"))
    }
    fn desktop_state(&self, engine: &Engine) -> Result<Value> {
        let quiet = engine.quiet(false)?;
        let focus = engine.focus().state()?;
        let hush = quiet.quiet_until.is_some() || focus.as_ref().is_some_and(|focus| !focus.paused);
        let unhandled = if quiet.privacy || hush { Vec::new() } else { engine.unhandled_reminders()? };
        let focus = focus.map(|focus| {
            json!({ "id": focus.value["id"], "version": focus.value["version"],
                "title": if quiet.privacy { json!("") } else { focus.value["title"].clone() },
                "durationSeconds": focus.value["durationSeconds"], "remainingSeconds": focus.remaining_seconds, "autoPause": focus.value["autoPause"], "paused": focus.paused })
        });
        Ok(json!({ "privacy": quiet.privacy, "quiet": hush, "unhandled": unhandled, "focus": focus }))
    }
    fn policy(&self, engine: &Engine) -> Result<Value> {
        let (policy, quiet) = (Policy::load(&Self::home(engine)?)?, engine.quiet(false)?);
        let starts = if quiet.quiet_until.is_none() { policy.next_workday_start(engine.now_ms()) } else { None };
        Ok(json!({ "policy": policy, "quietUntil": quiet.quiet_until.map(iso), "quietStartsAt": starts,
            "focusUntil": quiet.focus_until.map(iso), "timezone": engine.timezone }))
    }

    // ---- focus ---------------------------------------------------------------------------------

    fn focus(&mut self, engine: &Engine, request: &Request, parts: &[&str], body: &Value) -> Handler<'static> {
        let focus = engine.focus();
        match (request.method, parts) {
            ("GET", []) => ok(self.settle_focus(engine, None)?),
            ("POST", ["start"]) => {
                let mut input = Reader::new(body);
                let start = Start {
                    minutes: input.required("minutes", input::int(1, MAX_MINUTES)),
                    task_id: input.nullable("taskId", input::text(1, usize::MAX)).flatten(),
                    auto_pause: input.optional("autoPause", input::boolean).unwrap_or(true),
                    language: input.optional("language", input::one_of(&["zh-CN", "en"])).unwrap_or_else(|| "zh-CN".into()),
                };
                input.finish()?;
                self.settle_focus(engine, None)?;
                focus.start(start)?;
                ok(self.watch_focus(engine)?)
            }
            ("POST", [action @ ("pause" | "resume" | "finish" | "extend")]) => {
                let mut input = Reader::new(body);
                let id = input.required("id", input::text(1, usize::MAX));
                let version = input.required("expectedVersion", input::int(1, i64::MAX));
                let minutes = if *action == "extend" { input.required("minutes", input::int(1, MAX_MINUTES)) } else { 0 };
                input.finish()?;
                self.settle_focus(engine, None)?;
                focus.act(action, &id, version, minutes)?;
                ok(self.watch_focus(engine)?)
            }
            ("POST", ["away"]) => {
                let seconds = body["seconds"].as_f64().filter(|n| *n >= 0.0 && *n <= 9_007_199_254_740.991);
                let mut input = Reader::new(body);
                if input.raw("seconds").is_none() || seconds.is_none() {
                    input.issue("seconds", "Invalid input: expected number");
                }
                input.finish()?;
                focus.away(seconds.unwrap_or(0.0), None)?;
                ok(self.settle_focus(engine, None)?)
            }
            ("GET", ["estimates"]) => {
                self.settle_focus(engine, None)?;
                ok(focus.estimates()?)
            }
            ("PUT", ["estimates", id]) => {
                let mut input = Reader::new(body);
                let minutes = input.required("minutes", input::int(0, 43_200));
                input.finish()?;
                let task = engine.task(id)?;
                if task.estimate_minutes != Some(minutes) {
                    let patch = UpdateTask {
                        estimate_minutes: Some(Some(minutes)),
                        expected_version: Some(task.version),
                        ..UpdateTask::default()
                    };
                    engine.update_task(id, &patch)?;
                }
                ok(json!({ "id": id, "minutes": minutes }))
            }
            _ => Self::unknown(request),
        }
    }
    /// End what is over, notice a machine that slept, and look again soon enough.
    fn settle_focus(&mut self, engine: &Engine, deleted: Option<&str>) -> Result<Value> {
        if let Some((wall, at, id, version)) = &self.focus_seen {
            let gap = engine.now_ms() - at;
            if self.clock.now_ms() - wall >= SLEPT_MS && gap >= SLEPT_MS {
                engine.focus().away(gap as f64 / 1000.0, Some((id, *version)))?;
            }
        }
        engine.focus().reconcile(deleted)?;
        self.watch_focus(engine)
    }
    fn watch_focus(&mut self, engine: &Engine) -> Result<Value> {
        let view = engine.focus().snapshot()?;
        let (now, session) = (engine.now_ms(), &view["active"]);
        let running = session.is_object() && session["paused"] == false;
        self.focus_seen = (running && session["autoPause"] == true).then(|| {
            let id = session["id"].as_str().unwrap_or_default().to_string();
            (self.clock.now_ms(), now, id, session["version"].as_i64().unwrap_or(0))
        });
        let look = running.then_some(now + FOCUS_LOOK_MS);
        self.focus_next = engine.focus().wake_at(!self.focus_alerting)?.into_iter().chain(look).min();
        Ok(view)
    }

    // ---- chores --------------------------------------------------------------------------------

    /// Once, before the first request.
    pub fn start(&mut self, engine: &Engine) {
        if let Err(error) = self.protection.start(engine) {
            self.log.push(format!("automatic backups unavailable: {error}"));
        }
        self.look_at_focus(engine, None);
    }
    /// When `chores` next has something to do.
    pub fn chores_at(&self) -> Option<i64> {
        let planner = self.planner_retry.or(self.planner.next_at());
        [self.focus_next, planner, self.protection.next_auto()].into_iter().flatten().min()
    }
    /// What is due now. Each one is done outside and reported to `chore_done`.
    pub fn chores(&mut self, engine: &Engine) -> Vec<Chore> {
        let now = engine.now_ms();
        let mut chores = Vec::new();
        if self.focus_next.is_some_and(|at| at <= now) {
            self.look_at_focus(engine, None);
        }
        if !self.focus_alerting {
            match engine.focus().claim_alert() {
                Ok(Some(alert)) => {
                    self.focus_alerting = true;
                    chores.push(self.focus_alert(engine, &alert));
                    self.look_at_focus(engine, None);
                }
                Ok(None) => {}
                Err(error) => self.log.push(format!("Could not read the focus alert: {error}")),
            }
        }
        chores.extend(self.wrap_up(engine));
        if self.protection.next_auto().is_some_and(|at| at <= now) {
            match self.protection.auto_begin(engine) {
                Ok(job) => chores.push(Chore::Backup(job)),
                Err(_) => self.log.push("Automatic backup deferred; retrying in one hour".into()),
            }
        }
        self.settle_events(engine);
        chores
    }
    pub fn chore_done(&mut self, engine: &Engine, chore: Chore, answer: Answer) {
        match (chore, answer) {
            (Chore::Focus { id, .. }, answer) => {
                self.focus_alerting = false;
                let told = answer.is_ok_and(|_| engine.focus().acknowledge_alert(&id).is_ok());
                if !told {
                    self.log.push("Could not deliver focus notification".into());
                }
                self.look_at_focus(engine, None);
            }
            (Chore::Wrap(_), Err(_)) => self.log.push("Could not deliver planner reminder".into()),
            (Chore::Wrap(_), Ok(_)) => {}
            (Chore::Backup(job), answer) => {
                if self.protection.auto_finish(engine, &job, answer.map(|_| ()).map_err(Error::internal)).is_err() {
                    self.log.push("Automatic backup deferred; retrying in one hour".into());
                }
            }
        }
        self.settle_events(engine);
    }
    fn focus_alert(&self, engine: &Engine, alert: &Value) -> Chore {
        let title = alert["title"].as_str().filter(|_| !engine.quiet(false).is_ok_and(|quiet| quiet.privacy));
        let english = json!({ "title": "Focus complete", "body": title.unwrap_or("Time for a break.") });
        let local = if alert["language"] == "en" {
            english.clone()
        } else {
            json!({ "title": "专注时间到", "body": title.unwrap_or("休息一下吧。") })
        };
        let id = alert["id"].as_str().unwrap_or_default().to_string();
        let mut payload = json!({
            "id": format!("todocue-focus-{id}"), "thread": "todocue.focus", "language": alert["language"], "sound": true,
            "title": local["title"], "body": local["body"], "english": english,
        });
        if alert["taskId"].is_string() {
            payload["taskId"] = alert["taskId"].clone();
        }
        Chore::Focus { id, payload }
    }
    fn wrap_up(&mut self, engine: &Engine) -> Option<Chore> {
        let now = engine.now_ms();
        if self.planner_retry.or(self.planner.next_at()).is_none_or(|at| at > now) {
            return None;
        }
        self.plan_day(engine)
    }
    fn plan_day(&mut self, engine: &Engine) -> Option<Chore> {
        match self.planner.tick(engine) {
            Ok(due) => {
                self.planner_retry = None;
                due.then(|| Planner::notification(engine).ok().flatten()).flatten().map(Chore::Wrap)
            }
            Err(_) => {
                self.log.push("Could not persist planner reminder schedule".into());
                // The stored time may already be past: later, instead of again at once.
                self.planner_retry = Some(engine.now_ms() + MINUTE_MS);
                None
            }
        }
    }
    fn look_at_focus(&mut self, engine: &Engine, deleted: Option<&str>) {
        if self.settle_focus(engine, deleted).is_err() {
            self.log.push("Could not reconcile focus timer".into());
            self.focus_next = Some(engine.now_ms() + 5_000);
        }
    }

    /// React to what changed. The host calls this after using the engine in any other way.
    pub fn settle_events(&mut self, engine: &Engine) {
        loop {
            let events = std::mem::take(&mut *self.inbox.lock().unwrap());
            if events.is_empty() {
                return;
            }
            for event in events {
                match event.kind {
                    "task.deleted" => self.look_at_focus(engine, event.id.as_deref()),
                    "task.updated" | "day.changed" => self.look_at_focus(engine, None),
                    _ => {}
                }
                if event.kind == "day.changed" && self.planner.next_at().is_some() {
                    // A new day may move the next wrap-up; one that is due is sent by `chores`.
                    if self.planner.next_at().is_some_and(|at| at > engine.now_ms()) {
                        self.plan_day(engine);
                    }
                } else if !matches!(event.kind, "runtime.started" | "day.changed") {
                    self.protection.changed(engine.now_ms());
                }
                self.recent.push_back(event);
                if self.recent.len() > EVENTS_KEPT {
                    self.recent.pop_front();
                }
            }
        }
    }
    fn greeting(&self, last: Option<&str>) -> String {
        let mut text = String::from("retry: 2000\n: connected\n\n");
        if let Some(since) = last.filter(|id| !id.is_empty() && id.bytes().all(|b| b.is_ascii_digit())) {
            let since = since.parse::<i64>().unwrap_or(i64::MAX);
            for event in self.recent.iter().filter(|event| event.seq > since) {
                text += &frame(event, true);
            }
        }
        // Always say which process this is.
        let pid = Some(std::process::id().to_string());
        let started = Event { seq: 0, kind: "runtime.started", at: iso(self.clock.now_ms()), id: pid, related: None };
        text + &frame(&started, false)
    }

    // ---- doctor --------------------------------------------------------------------------------

    fn doctor(&self, engine: &Engine, n: &Value, clockwork: Clockwork) -> Result<Value> {
        let (counts, health) = (engine.counts()?, engine.reminder_diagnostics(2 * MINUTE_MS, 24 * HOUR_MS)?);
        let number = |value: &Value| value.as_i64().unwrap_or(0);
        let late = clockwork.next_tick.or(clockwork.last_tick).map_or(0, |at| engine.now_ms() - at);
        let stalled = late > MINUTE_MS;
        let available = n["available"] == true;
        let authorization = n["authorization"].as_str().unwrap_or("unknown");
        let allowed = matches!(authorization, "authorized" | "provisional");
        let row = |name: &str, level: &str, detail: String| {
            json!({ "name": name, "ok": level == "ok", "level": level, "detail": detail })
        };
        let warn = |ok: bool| if ok { "ok" } else { "warn" };
        let mut checks = vec![
            row("database", "ok", format!("{} (schema v{})", self.info.database, self.info.schema_version)),
            row(
                "notifier",
                warn(available),
                if available {
                    format!("helper at {}", n["path"].as_str().unwrap_or("null"))
                } else {
                    n["detail"].as_str().unwrap_or("helper not available").into()
                },
            ),
            row(
                "notificationAuthorization",
                if allowed { "ok" } else if authorization == "denied" { "error" } else { "warn" },
                match (authorization, n["detail"].as_str()) {
                    ("denied", Some("DisabledByGroupPolicy")) => {
                        "Windows notifications are blocked by group policy; contact your administrator".into()
                    }
                    ("denied", Some("DisabledByManifest")) => {
                        "Windows notifications are disabled by the app manifest; reinstall TodoCue".into()
                    }
                    ("denied", _) if cfg!(windows) || n["registered"].is_boolean() => {
                        "notifications disabled in Windows; enable notifications for Windows and TodoCue under Settings > System > Notifications (or run `todocue doctor --open-notification-settings`)".into()
                    }
                    ("denied", _) => "notifications denied; macOS only prompts once per app, so enable TodoCueNotifier in System Settings > Notifications (or run `todocue doctor --open-notification-settings`). Tasks still work, reminders will not show".into(),
                    ("notDetermined", _) => "not requested yet; run `todocue doctor --request-notifications`".into(),
                    _ => format!("authorization: {authorization}"),
                },
            ),
        ];
        if n["degraded"] == true {
            checks.push(row("notifierDegraded", "warn", "TodoCueNotifier is missing, so reminders use the osascript fallback: they appear under Script Editor, cannot be clicked through, and may not show at all. Reinstall TodoCue.".into()));
        }
        if n["visible"] == false && (allowed || n["registered"] == false) {
            let detail = if n["registered"] == false {
                "the toast app identity is not registered, so Windows may discard reminders silently; reinstall TodoCue".into()
            } else {
                let style = n["alertStyle"].as_str().unwrap_or("unknown");
                format!("notifications are allowed but nothing would be shown (alert style: {style}); change the style in System Settings > Notifications")
            };
            checks.push(row("notificationsInvisible", "error", detail));
        }
        let failed = number(&counts["failedReminders"]);
        let hint = if failed > 0 { " (the app's notification banner can re-send recent ones)" } else { "" };
        checks.push(row(
            "failedReminders",
            warn(failed == 0),
            format!("{failed} failed reminder(s); see todocue reminders --status failed{hint}"),
        ));
        let (overdue, retrying) = (number(&health["overduePending"]), number(&health["retrying"]));
        let detail = if stalled {
            format!("the scheduler is {}s overdue; reminders are not being delivered", (late + 500) / 1000)
        } else if overdue > 0 || retrying > 0 {
            let last = health["lastError"]["message"].as_str().map(|error| format!("; last error: {error}")).unwrap_or_default();
            format!("{overdue} reminder(s) overdue, {retrying} being retried{last}")
        } else {
            "reminders are being delivered".into()
        };
        checks.push(row("reminderDelivery", if stalled { "error" } else { warn(overdue + retrying == 0) }, detail));
        checks.extend((self.info.checks)());

        let mut notifier = json!({ "path": n["path"], "available": available, "authorization": authorization,
            "detail": n["detail"], "alertStyle": n["alertStyle"] });
        for key in ["visible", "degraded", "registered"] {
            if n[key].is_boolean() {
                notifier[key] = n[key].clone();
            }
        }
        Ok(json!({
            "runtimeVersion": VERSION, "nodeVersion": "none (Rust runtime)",
            "home": engine.home.as_ref().map(|home| home.to_string_lossy()).unwrap_or_default(),
            "databasePath": self.info.database, "schemaVersion": self.info.schema_version, "timezone": engine.timezone,
            "baseUrl": self.info.base_url, "pid": std::process::id(),
            "uptimeSeconds": (self.clock.now_ms() - self.started + 500) / 1000, "notifier": notifier,
            "reminders": { "failed": health["recentFailed"], "retrying": retrying, "overduePending": overdue,
                "lastError": health["lastError"], "lastTickAt": clockwork.last_tick.map(iso) },
            "counts": counts, "checks": checks,
        }))
    }
}

/// `{device}` is unknown, `{message, state}` does not go now, `{message, reason}` did not work.
fn not_synced(text: &str) -> Error {
    let refusal: Value = serde_json::from_str(text).unwrap_or_default();
    let message = refusal["message"].as_str().unwrap_or(text);
    if let Some(device) = refusal["device"].as_str() {
        Error::not_found("device", device)
    } else if refusal["state"] == true {
        Error::invalid_state(message)
    } else if refusal["reason"].is_string() {
        Error::validation(message).with(json!({ "reason": refusal["reason"] }))
    } else {
        Error::new(Code::Unavailable, message)
    }
}

fn policy_changes(value: &Value) -> Result<Changes> {
    let mut input = Reader::new(value);
    let changes = Changes {
        privacy: input.optional("privacy", input::boolean),
        until: input.nullable("until", input::instant),
        minutes: input.optional("minutes", |value| match value.as_i64() {
            Some(minutes @ (30 | 60)) => Ok(minutes),
            _ => Err("Invalid input".into()),
        }),
        workdays: input.nullable("workdays", |value| {
            let mut hours = Reader::new(value);
            let parsed = Hours { start: hours.required("start", input::clock), end: hours.required("end", input::clock) };
            hours.finish().map(|_| parsed).map_err(|_| "expected HH:mm".into())
        }),
        meeting_quiet: input.optional("meetingQuiet", input::boolean),
    };
    if value.as_object().is_none_or(Map::is_empty) || changes.minutes.is_some() && changes.until.is_some() {
        input.issue("", "Provide a policy change and at most one of minutes or until");
    }
    input.finish().map(|_| changes)
}
