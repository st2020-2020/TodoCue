//! One engine behind one lock, a thread that waits for the next thing to do, and notifications sent
//! while nobody holds the lock.

use crate::{
    home::{self, Home, DEFAULT_PORT},
    http,
    meeting::Meeting,
    notifier::{Helper, Notifier},
    phone::Outbox,
    sync::{Access, Syncer},
    web,
};
use serde_json::{json, Value};
use std::{
    net::{Ipv4Addr, TcpListener},
    path::PathBuf,
    sync::{
        atomic::{AtomicBool, Ordering},
        mpsc::{sync_channel, Receiver, SyncSender},
        Arc, Condvar, Mutex, MutexGuard,
    },
    thread::{self, JoinHandle},
    time::Duration,
};
use todocue_core::{
    api::{frame, Answer, Ask, Chore, Clockwork, Info, Request, Response, Service, Step},
    db,
    error::Result,
    scheduler::{self, Scheduler},
    time::SystemClock,
    Engine, Error, VERSION,
};

/// The clock is looked at this often, to notice a machine that slept past a deadline.
const LOOK: Duration = Duration::from_secs(10);
/// After a failed pass, the wait before the next.
const RETRY_MS: i64 = 5_000;
/// Events a slow reader may fall behind before it is dropped; it reconnects and catches up.
const STREAM_BACKLOG: usize = 1024;

pub struct Options {
    pub home: Home,
    /// `None`: `TODOCUE_PORT` or the default, or any free port when that one is taken.
    pub port: Option<u16>,
    pub timezone: Option<String>,
    pub notifier: Option<Arc<dyn Notifier>>,
}

pub enum Reply {
    Whole(Response),
    /// Frames to write now, then as they come.
    Stream(String, Receiver<String>),
}

struct Core {
    engine: Engine,
    service: Service,
    scheduler: Scheduler,
    last_tick: Option<i64>,
    next_tick: Option<i64>,
    delivering: bool,
}

pub(crate) struct Shared {
    core: Mutex<Core>,
    wake: Condvar,
    /// Something the scheduler planned around has changed.
    changed: Arc<AtomicBool>,
    pub(crate) stopping: AtomicBool,
    streams: Arc<Mutex<Vec<SyncSender<String>>>>,
    notifier: Arc<dyn Notifier>,
    meeting: Meeting,
    phone: Outbox,
    sync: Arc<Syncer>,
    home: PathBuf,
}

pub struct Host {
    shared: Arc<Shared>,
    pub base_url: String,
    pub token: String,
    home: Home,
    threads: Vec<JoinHandle<()>>,
    /// Apart from the others: it may be waiting for somebody else's server.
    syncing: Option<JoinHandle<()>>,
}

impl Host {
    /// Records why it failed, for the desktop app, and clears that once it works.
    pub fn start(options: Options) -> Result<Self> {
        let home = options.home.clone();
        let started = Self::start_once(options);
        match &started {
            Ok(_) => home.clear_failure(),
            Err(error) => home.record_failure(error),
        }
        started
    }

    fn start_once(options: Options) -> Result<Self> {
        let Options { home, port, timezone, notifier } = options;
        home.prepare()?;
        if let Some((pid, base)) = home.running() {
            return Err(Error::internal(format!("TodoCue runtime already running (pid {pid}) at {base}")));
        }
        let opened = db::open(Some(&home.database()), Some(&home.file("backups")))?;
        if let Some(backup) = &opened.backup {
            home::log(Some(&home.0), "info", &format!("backup written to {}", backup.display()));
        }
        let mut engine = Engine::new(opened.db, Box::new(SystemClock), timezone.as_deref())?;
        engine.home = Some(home.0.clone());

        let wanted = port.or_else(|| std::env::var("TODOCUE_PORT").ok()?.parse().ok()).unwrap_or(DEFAULT_PORT);
        // The port can be taken, or inside a range Windows reserves for Hyper-V, WSL or Docker.
        // Clients read the real address from connection.json.
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, wanted))
            .or_else(|_| TcpListener::bind((Ipv4Addr::LOCALHOST, 0)))?;
        let base_url = format!("http://{}", listener.local_addr()?);
        let token = home.token()?;

        let changed = Arc::new(AtomicBool::new(true));
        let streams: Arc<Mutex<Vec<SyncSender<String>>>> = Arc::default();
        let sync = Arc::new(Syncer::new(&home.0));
        let (dirty, readers, syncer) = (changed.clone(), streams.clone(), sync.clone());
        engine.listen(Box::new(move |event| {
            if event.kind != "day.changed" && event.kind != "runtime.started" {
                dirty.store(true, Ordering::SeqCst);
                syncer.changed();
            }
            let mut readers = readers.lock().unwrap();
            if !readers.is_empty() {
                let text = frame(event, true);
                readers.retain(|reader| reader.try_send(text.clone()).is_ok());
            }
        }));
        let info = Info {
            token: token.clone(),
            database: home.database().to_string_lossy().into(),
            schema_version: opened.schema_version,
            base_url: base_url.clone(),
            checks: installation(&home),
        };
        let mut service = Service::new(&engine, info, Box::new(SystemClock));
        let mut scheduler = Scheduler::new(&engine, scheduler::Options::default());
        scheduler.start(&engine)?;
        service.start(&engine);
        let started_at = engine.now();
        home.publish(&base_url, &token, &started_at)?;
        engine.emit("runtime.started", Some(&std::process::id().to_string()), None);

        let phone = Outbox::new(&home.0, service.phone_last.clone());
        let core = Core { engine, service, scheduler, last_tick: None, next_tick: None, delivering: false };
        let shared = Arc::new(Shared {
            core: Mutex::new(core),
            wake: Condvar::new(),
            changed,
            stopping: AtomicBool::new(false),
            streams,
            notifier: notifier.unwrap_or_else(|| Arc::new(Helper::new(&home.0))),
            meeting: Meeting::default(),
            phone,
            sync,
            home: home.0.clone(),
        });
        shared.log("info", &format!("TodoCue runtime {VERSION} listening on {base_url} (pid {})", std::process::id()));
        let (worker, server, carrier) = (shared.clone(), shared.clone(), shared.clone());
        let syncing = thread::Builder::new().name("todocue-sync".into()).spawn(move || carrier.sync.keep(&*carrier))?;
        let threads = vec![
            thread::Builder::new().name("todocue-clock".into()).spawn(move || worker.keep_time())?,
            thread::Builder::new().name("todocue-http".into()).spawn(move || http::serve(&listener, &server))?,
        ];
        Ok(Self { shared, base_url, token, home, threads, syncing: Some(syncing) })
    }

    /// Answer without the network, for a caller in the same process. It must send the token too.
    pub fn request(&self, request: &Request) -> Reply {
        self.shared.request(request)
    }
    pub fn stop(mut self) {
        self.shut_down();
    }
    fn shut_down(&mut self) {
        if self.shared.stopping.swap(true, Ordering::SeqCst) {
            return;
        }
        // Closing the channels ends the event streams.
        self.shared.streams.lock().unwrap().clear();
        self.shared.wake.notify_all();
        self.shared.sync.stop();
        // `accept` has no timeout: a last connection wakes it.
        let _ = std::net::TcpStream::connect(self.base_url.trim_start_matches("http://"));
        for thread in self.threads.drain(..) {
            let _ = thread.join();
        }
        // What it was sending is sent again next time.
        let patience = std::time::Instant::now() + Duration::from_secs(2);
        while self.syncing.as_ref().is_some_and(|thread| !thread.is_finished()) && std::time::Instant::now() < patience {
            thread::sleep(Duration::from_millis(20));
        }
        if let Some(thread) = self.syncing.take().filter(JoinHandle::is_finished) {
            let _ = thread.join();
        }
        self.home.withdraw();
        self.shared.log("info", "runtime stopped");
    }
}
impl Drop for Host {
    fn drop(&mut self) {
        self.shut_down();
    }
}

/// `doctor`'s row about how this runtime is started.
fn installation(home: &Home) -> Box<dyn Fn() -> Vec<Value> + Send> {
    let manifest = home.file("windows-runtime.json");
    Box::new(move || {
        let row = |ok: bool, detail: &str| {
            json!({ "name": "windowsUserTask", "ok": ok, "level": if ok { "ok" } else { "warn" }, "detail": detail })
        };
        match (cfg!(windows), manifest.is_file()) {
            (false, _) => Vec::new(),
            (true, true) => vec![row(true, "Windows user runtime; use todocue service status for live state")],
            (true, false) => vec![row(false, "not installed; open the TodoCue app once, or run `todocue service install`")],
        }
    })
}

impl Access for Shared {
    fn with<T>(&self, work: impl FnOnce(&Engine) -> T) -> T {
        let mut core = self.core();
        let result = work(&core.engine);
        self.after(&mut core);
        result
    }
}

impl Shared {
    fn log(&self, level: &str, message: &str) {
        home::log(Some(&self.home), level, message);
    }
    /// A thread that panicked must not take the runtime with it: every change is a transaction, so
    /// the data behind the lock is whole.
    fn core(&self) -> MutexGuard<'_, Core> {
        self.core.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
    }
    /// Let the service react to what just happened, write its log, and wake the clock if the plan
    /// may have changed.
    fn after(&self, core: &mut Core) {
        core.service.settle_events(&core.engine);
        let lines: Vec<String> = core.service.log.drain(..).chain(core.scheduler.log.drain(..)).collect();
        for line in lines {
            self.log("info", &line);
        }
        self.wake.notify_all();
    }

    // ---- requests ------------------------------------------------------------------------------

    pub(crate) fn request(&self, request: &Request) -> Reply {
        let mut core = self.core();
        let clockwork = Clockwork { last_tick: core.last_tick, next_tick: core.next_tick, delivering: core.delivering };
        let Core { engine, service, .. } = &mut *core;
        let mut step = service.handle(engine, request, clockwork);
        loop {
            match step {
                Step::Done(response) => {
                    self.after(&mut core);
                    return Reply::Whole(response);
                }
                Step::Events(greeting) => {
                    // Joined under the lock: nothing can happen between the greeting and the stream.
                    let (sender, receiver) = sync_channel(STREAM_BACKLOG);
                    self.streams.lock().unwrap().push(sender);
                    return Reply::Stream(greeting, receiver);
                }
                Step::Ask(ask, then) => {
                    self.after(&mut core);
                    drop(core);
                    let answer = self.perform(ask);
                    core = self.core();
                    let Core { engine, service, delivering, .. } = &mut *core;
                    step = service.resume(engine, *then, answer, *delivering);
                }
            }
        }
    }
    /// Without the lock.
    fn perform(&self, ask: Ask) -> Answer {
        match ask {
            Ask::Deliver(payload) => self.deliver(&payload).map(|channel| json!(channel)),
            Ask::Status => Ok(self.notifier.status()),
            Ask::Authorize => Ok(self.notifier.authorize()),
            Ask::OpenSettings => Ok(self.notifier.open_settings()),
            Ask::Sync(ask) => self.sync.answer(self, ask),
            Ask::Push(push) => web::json(&push.url, &push.body).map(|(status, text)| json!({ "status": status, "text": text })),
            Ask::Copy(job) => job.run().map(|()| Value::Null).map_err(|error| error.message),
        }
    }
    fn deliver(&self, payload: &Value) -> std::result::Result<String, String> {
        let about = payload["taskId"].is_string() || payload["periodicId"].is_string();
        // Without buttons the notification still goes out, read-only.
        let grant = (about && self.notifier.takes_buttons())
            .then(|| self.core().engine.toasts().grant(payload).ok().flatten())
            .flatten();
        let sent = self.notifier.deliver(payload, grant.as_ref().map(|grant| &grant.tickets));
        if let Some(grant) = grant.filter(|_| !sent.as_ref().is_ok_and(|sent| sent.buttons)) {
            let _ = self.core().engine.toasts().revoke(&grant);
        }
        sent.map(|sent| sent.channel)
    }

    // ---- the clock -----------------------------------------------------------------------------

    fn keep_time(self: &Arc<Self>) {
        let mut catch_up = true;
        let mut core = self.core();
        while !self.stopping.load(Ordering::SeqCst) {
            let now = core.engine.now_ms();
            let late = catch_up || core.scheduler.jumped(now);
            if late || core.next_tick.is_some_and(|at| at <= now) {
                drop(core);
                if late {
                    // What was missed may have been seen on another computer.
                    self.sync.heard();
                }
                let passed = self.pass(catch_up);
                core = self.core();
                catch_up = false;
                core.next_tick = None;
                if let Err(error) = passed {
                    self.log("error", &format!("scheduler tick failed: {error}"));
                    core.next_tick = Some(core.engine.now_ms() + RETRY_MS);
                }
            }
            core.scheduler.observe(now);
            self.phone.look(&core.engine, now);
            if self.changed.swap(false, Ordering::SeqCst) || core.next_tick.is_none() {
                let meeting = self.meeting.now();
                let Core { engine, scheduler, next_tick, .. } = &mut *core;
                *next_tick = Some(scheduler.plan(engine, meeting).unwrap_or_else(|error| {
                    self.log("error", &format!("scheduler planning failed: {error}"));
                    engine.now_ms() + RETRY_MS
                }));
            }
            if core.service.chores_at().is_some_and(|at| at <= now) {
                self.chores(&mut core);
            }
            let next = core.next_tick.into_iter().chain(core.service.chores_at()).min();
            let left = next.map_or(LOOK, |at| Duration::from_millis((at - core.engine.now_ms()).max(1) as u64));
            if !self.changed.load(Ordering::SeqCst) {
                let waited = self.wake.wait_timeout(core, left.min(LOOK));
                core = waited.unwrap_or_else(std::sync::PoisonError::into_inner).0;
            }
        }
    }

    /// One scheduler pass. Periodic cues and task reminders go out side by side, so one helper that
    /// hangs does not hold back the other.
    fn pass(&self, catch_up: bool) -> Result<()> {
        let pass = {
            let mut core = self.core();
            core.last_tick = Some(core.engine.now_ms());
            core.delivering = true;
            let Core { engine, scheduler, .. } = &mut *core;
            let pass = scheduler.begin(engine, catch_up);
            self.after(&mut core);
            pass
        };
        let sent = pass.and_then(|pass| {
            thread::scope(|scope| {
                let periodic = scope.spawn(|| self.send_periodic(pass.periodic));
                let tasks = self.send_groups(pass.groups);
                periodic.join().unwrap_or_else(|_| Err(Error::internal("periodic delivery panicked"))).and(tasks)
            })
        });
        let mut core = self.core();
        core.delivering = false;
        let Core { engine, scheduler, .. } = &mut *core;
        scheduler.end(engine);
        self.after(&mut core);
        sent
    }
    fn send_groups(&self, groups: Vec<scheduler::Group>) -> Result<()> {
        for group in groups {
            let meeting = self.meeting.now();
            let ready = {
                let core = self.core();
                core.scheduler.prepare(&core.engine, group, meeting)?
            };
            let Some(ready) = ready else { continue };
            self.phone.add(&ready);
            let sent = self.deliver(&ready.payload);
            let mut core = self.core();
            let Core { engine, scheduler, .. } = &mut *core;
            scheduler.settle(engine, &ready, sent.as_deref().map_err(String::as_str))?;
            self.after(&mut core);
        }
        Ok(())
    }
    fn send_periodic(&self, deliveries: Vec<todocue_core::periodic::Delivery>) -> Result<()> {
        for delivery in deliveries {
            let payload = self.core().engine.periodic().notification(&delivery)?;
            let Some(payload) = payload else { continue };
            let sent = self.deliver(&payload);
            let mut core = self.core();
            core.engine.periodic().delivered(&delivery, sent.as_deref().map_err(String::as_str))?;
            self.after(&mut core);
        }
        Ok(())
    }

    fn chores(self: &Arc<Self>, core: &mut Core) {
        let Core { engine, service, .. } = &mut *core;
        for chore in service.chores(engine) {
            let shared = self.clone();
            // A backup or a slow helper must not stop the clock.
            let work = move || {
                let answer = match &chore {
                    Chore::Wrap(payload) | Chore::Focus { payload, .. } => shared.perform(Ask::Deliver(payload.clone())),
                    Chore::Backup(job) => shared.perform(Ask::Copy(job.clone())),
                };
                let mut core = shared.core();
                let Core { engine, service, .. } = &mut *core;
                service.chore_done(engine, chore, answer);
                shared.after(&mut core);
            };
            if let Err(error) = thread::Builder::new().name("todocue-chore".into()).spawn(work) {
                self.log("error", &format!("could not start a background job: {error}"));
            }
        }
    }
}

