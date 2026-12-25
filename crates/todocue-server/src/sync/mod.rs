//! Carries the core's sync records between computers through a folder or a WebDAV server
//! (`docs/design/sync.md`). A computer only ever writes files of its own, so no two write the same
//! one: `<id>.all` has everything it knows, `<id>.new` what it changed since. The same files as
//! `packages/server/src/sync/syncer.ts` reads and writes.

mod storage;
mod vault;

use crate::home;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::{BTreeMap, HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicBool, Ordering},
        Arc, Condvar, Mutex, MutexGuard, PoisonError,
    },
    time::Duration,
};
use storage::{Entry, Storage};
use todocue_core::{
    files, ids,
    phone::is_local_host,
    sync::{Ask, File, Place, Records},
    time::{iso, Clock, SystemClock, DAY_MS, MINUTE_MS},
    Engine,
};
use vault::Vault;

const FILE: &str = "sync.json";
const FORMAT: i64 = 1;
/// Changes usually come in twos and threes: wait for the last one.
const SETTLE_MS: i64 = 3_000;
const POLL_FOLDER_MS: i64 = 30_000;
const POLL_WEB_MS: i64 = MINUTE_MS;
const RETRY_MS: [i64; 4] = [30_000, MINUTE_MS, 2 * MINUTE_MS, 5 * MINUTE_MS];
/// `.new` is folded into `.all` when it holds this many records, or after this long.
const FOLD_AT: usize = 300;
const FOLD_AFTER_MS: i64 = 7 * DAY_MS;
/// An attachment nobody mentions is removed after this long; before, it may be from somebody not heard yet.
const FORGET_FILE_MS: i64 = 30 * DAY_MS;
/// Late reminders wait this long for news that they were already seen elsewhere.
const FIRST: Duration = Duration::from_secs(12);
/// Whoever asked for a round sees how it went, unless it takes longer than this.
const PATIENCE: Duration = Duration::from_secs(10);
const CLOCK_AHEAD_MS: i64 = 5 * MINUTE_MS;

/// Why it did not work, as something the person can act on (`SyncErrorCode`).
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Reason {
    Folder,
    Offline,
    Auth,
    Passphrase,
    Newer,
    Full,
    Address,
    Other,
}
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Problem {
    #[serde(rename = "code")]
    pub reason: Reason,
    pub detail: String,
}
impl Problem {
    pub fn new(reason: Reason, detail: impl Into<String>) -> Self {
        Self { reason, detail: detail.into() }
    }
}
type Result<T> = std::result::Result<T, Problem>;
fn broken(error: impl std::fmt::Display) -> Problem {
    Problem::new(Reason::Other, error.to_string())
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Saved {
    device: Device,
    #[serde(flatten, skip_serializing_if = "Option::is_none")]
    place: Option<Place>,
    #[serde(skip_serializing_if = "Option::is_none")]
    vault: Option<Key>,
    /// What `.all` covers and when it was written; what `.new` last held.
    #[serde(skip_serializing_if = "Option::is_none")]
    base: Option<Base>,
    #[serde(skip_serializing_if = "Option::is_none")]
    sent: Option<String>,
}
#[derive(Clone, Debug, Default, Deserialize, Serialize)]
struct Device {
    id: String,
    host: String,
}
#[derive(Clone, Debug, Deserialize, Serialize)]
struct Key {
    id: String,
    key: String,
    /// The vault.json it came from, to put back if somebody deletes it.
    #[serde(default)]
    file: String,
}
#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
struct Base {
    rev: i64,
    at: i64,
}

#[derive(Deserialize, Serialize)]
struct DeviceFile {
    format: i64,
    device: Name,
    at: String,
    /// It stopped syncing; what it knew stays.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    left: bool,
    records: Records,
}
#[derive(Clone, Deserialize, Serialize)]
struct Name {
    id: String,
    name: String,
}
/// Only what decides whether the rest can be read.
#[derive(Deserialize)]
struct Format {
    format: i64,
}

struct Known {
    name: String,
    at: String,
    left: bool,
}

/// Everything about the place being synced with; gone when syncing is off.
struct Link {
    storage: Storage,
    vault: Vault,
}

#[derive(Default)]
struct State {
    saved: Saved,
    link: Option<Arc<Link>>,
    seen: HashMap<String, String>,
    devices: BTreeMap<String, Known>,
    uploaded: Option<HashSet<String>>,
    waiting_files: usize,
    vault_seen: i64,
    last_at: Option<String>,
    problem: Option<Problem>,
    failures: usize,
    working: bool,
}

#[derive(Default)]
struct Signal {
    /// When the next round is due, and whether somebody is waiting for one.
    due: Option<i64>,
    asked: bool,
    /// Rounds that have started, and the last one that has ended.
    started: u64,
    ended: u64,
    stop: bool,
}

/// Lets a round use the engine without holding it while it waits for the network.
pub trait Access {
    fn with<T>(&self, work: impl FnOnce(&Engine) -> T) -> T;
}

pub struct Syncer {
    home: PathBuf,
    host: String,
    state: Mutex<State>,
    /// One round, or one change of the settings, at a time.
    turn: Mutex<()>,
    signal: Mutex<Signal>,
    wake: Condvar,
    on: AtomicBool,
    /// Something here may not have been sent yet.
    dirty: AtomicBool,
}

fn now() -> i64 {
    SystemClock.now_ms()
}
fn hold<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Syncer {
    pub fn new(home: &Path) -> Self {
        let host = host_name();
        let saved = files::read_json(&home.join(FILE)).and_then(|saved| serde_json::from_value::<Saved>(saved).ok());
        let saved = match saved {
            Some(saved) if saved.device.host == host && !saved.device.id.is_empty() => saved,
            // A data directory copied to another computer brings this file along: that one needs a name of its own.
            other => Saved { device: new_device(&host), base: None, sent: None, ..other.unwrap_or_default() },
        };
        let syncer = Self {
            home: home.into(),
            host,
            state: Mutex::new(State { saved, ..State::default() }),
            turn: Mutex::default(),
            signal: Mutex::default(),
            wake: Condvar::new(),
            on: AtomicBool::new(false),
            dirty: AtomicBool::new(true),
        };
        syncer.link();
        syncer
    }
    fn link(&self) {
        let mut state = hold(&self.state);
        let link = state.saved.place.as_ref().zip(state.saved.vault.as_ref()).and_then(|(place, key)| {
            let bytes = STANDARD.decode(&key.key).ok()?;
            Some(Arc::new(Link { storage: storage_of(place), vault: Vault { id: key.id.clone(), key: bytes.try_into().ok()? } }))
        });
        self.on.store(link.is_some(), Ordering::SeqCst);
        self.dirty.store(true, Ordering::SeqCst);
        state.link = link;
    }
    fn save(&self, state: &State) {
        if let Err(error) = files::write_json(&self.home.join(FILE), &state.saved) {
            self.log(&format!("sync: could not save {FILE}: {}", error.message));
        }
    }
    fn log(&self, message: &str) {
        home::log(Some(&self.home), "warn", message);
    }

    // ---- when ----------------------------------------------------------------------------------

    /// Something changed here. Called while the engine is in use, so it only leaves a note.
    pub fn changed(&self) {
        self.dirty.store(true, Ordering::SeqCst);
        if self.on.load(Ordering::SeqCst) {
            self.plan(SETTLE_MS);
        }
    }
    fn plan(&self, delay: i64) {
        let mut signal = hold(&self.signal);
        let at = now() + delay;
        if signal.due.is_none_or(|due| at < due) {
            signal.due = Some(at);
            self.wake.notify_all();
        }
    }
    /// Runs until `stop`, a round whenever one is due.
    pub fn keep(&self, engine: &impl Access) {
        let mut signal = hold(&self.signal);
        while !signal.stop {
            let left = signal.due.map(|due| due - now());
            if self.on.load(Ordering::SeqCst) && (signal.asked || left.is_some_and(|left| left <= 0)) {
                drop(signal);
                self.round(engine);
                signal = hold(&self.signal);
                continue;
            }
            // The wall clock is looked at now and then: a machine that slept is late.
            let wait = Duration::from_millis(left.unwrap_or(i64::MAX).clamp(1, 30_000) as u64);
            signal = if self.on.load(Ordering::SeqCst) {
                self.wake.wait_timeout(signal, wait).unwrap_or_else(PoisonError::into_inner).0
            } else {
                self.wake.wait(signal).unwrap_or_else(PoisonError::into_inner)
            };
        }
    }
    pub fn stop(&self) {
        hold(&self.signal).stop = true;
        self.wake.notify_all();
    }
    /// Returns once the others were heard, or after a while without an answer.
    pub fn heard(&self) {
        self.wait_for_round(FIRST);
    }
    /// One that starts now: the round under way may have missed the latest change.
    fn wait_for_round(&self, patience: Duration) {
        if !self.on.load(Ordering::SeqCst) {
            return;
        }
        let mut signal = hold(&self.signal);
        signal.asked = true;
        let wanted = signal.started + 1;
        self.wake.notify_all();
        drop(self.wake.wait_timeout_while(signal, patience, |signal| signal.ended < wanted && !signal.stop));
    }

    // ---- what the API offers -------------------------------------------------------------------

    pub fn answer(&self, engine: &impl Access, ask: Ask) -> std::result::Result<Value, String> {
        let done = match ask {
            Ask::Show => Ok(()),
            Ask::Run => {
                self.wait_for_round(PATIENCE);
                Ok(())
            }
            Ask::Connect { place, passphrase } => self.connect(engine, place, &passphrase),
            Ask::Disconnect => {
                self.disconnect(engine);
                Ok(())
            }
            Ask::Remove(id) => self.remove(engine, &id),
        };
        done.map(|()| self.snapshot()).map_err(|refused| refused.to_string())
    }

    fn snapshot(&self) -> Value {
        let state = hold(&self.state);
        let on = state.link.is_some();
        let place = state.saved.place.as_ref().filter(|_| on);
        let me = &state.saved.device.id;
        let ahead = |at: &str| todocue_core::time::ms(at).is_some_and(|at| at > now() + CLOCK_AHEAD_MS);
        let mut others: Vec<(&String, &Known)> = state.devices.iter().filter(|(id, known)| !known.left && *id != me).collect();
        others.sort_by(|a, b| a.1.name.cmp(&b.1.name));
        let own = json!({ "id": me, "name": self.host, "at": state.last_at, "self": true, "clockAhead": false });
        let others = others.into_iter().map(|(id, known)| {
            json!({ "id": id, "name": known.name, "at": known.at, "self": false, "clockAhead": ahead(&known.at) })
        });
        let devices: Vec<Value> = if on { std::iter::once(own).chain(others).collect() } else { Vec::new() };
        let (kind, address, user) = match place {
            None => (None, None, None),
            Some(Place::Folder { folder }) => (Some("folder"), Some(folder), None),
            Some(Place::Webdav { url, user, .. }) => (Some("webdav"), Some(url), Some(user).filter(|user| !user.is_empty())),
        };
        json!({
            "kind": kind, "place": address, "user": user, "working": state.working, "lastAt": state.last_at, "error": state.problem,
            "waitingFiles": state.waiting_files, "devices": devices,
            "suggestions": if on { Vec::new() } else { cloud_folders() },
        })
    }

    fn connect(&self, engine: &impl Access, place: Place, passphrase: &str) -> std::result::Result<(), Refusal> {
        {
            let _turn = hold(&self.turn);
            if self.on.load(Ordering::SeqCst) {
                return Err(Refusal::State("Syncing is already on"));
            }
            let place = checked(place)?;
            let storage = storage_of(&place);
            let (vault, file) = storage.prepare().and_then(|()| unlock(&storage, passphrase)).map_err(Refusal::Problem)?;
            engine.with(|engine| engine.sync().reset()).map_err(|error| Refusal::Problem(broken(error)))?;
            let mut state = hold(&self.state);
            let key = Key { id: vault.id.clone(), key: STANDARD.encode(vault.key), file: STANDARD.encode(file) };
            let saved = Saved { device: state.saved.device.clone(), place: Some(place), vault: Some(key), base: None, sent: None };
            *state = State { saved, ..State::default() };
            self.save(&state);
            drop(state);
            self.link();
        }
        // The first one can take minutes when there are many attachments; it goes on by itself.
        self.wait_for_round(PATIENCE);
        Ok(())
    }

    fn disconnect(&self, engine: &impl Access) {
        if !self.on.load(Ordering::SeqCst) {
            return;
        }
        self.round(engine);
        let _turn = hold(&self.turn);
        let (link, well) = {
            let state = hold(&self.state);
            (state.link.clone(), state.problem.is_none())
        };
        if let Some(link) = link.filter(|_| well) {
            // The others keep what this one knew; it only leaves their list.
            let records = engine.with(|engine| engine.sync().records(0, None)).map_err(broken);
            let said = records.and_then(|(records, ..)| {
                link.storage.write(&self.path("all"), &self.seal(&link, "all", records, true)?)?;
                link.storage.remove(&self.path("new"))
            });
            if let Err(problem) = said {
                self.log(&format!("sync: could not say goodbye ({})", problem.detail));
            }
        }
        let mut state = hold(&self.state);
        *state = State { saved: Saved { device: state.saved.device.clone(), ..Saved::default() }, ..State::default() };
        self.save(&state);
        drop(state);
        if let Err(error) = engine.with(|engine| engine.sync().reset()) {
            self.log(&format!("sync: {}", error.message));
        }
        self.link();
    }

    /// Take a computer that is not coming back off the list.
    fn remove(&self, engine: &impl Access, id: &str) -> std::result::Result<(), Refusal> {
        let known = {
            let state = hold(&self.state);
            state.link.is_some() && state.saved.device.id != id && state.devices.contains_key(id)
        };
        if !known {
            return Err(Refusal::Unknown(id.into()));
        }
        // What it knew is in this computer's records by now; make sure it is also in this one's file.
        self.round(engine);
        let _turn = hold(&self.turn);
        let (link, problem) = {
            let state = hold(&self.state);
            (state.link.clone(), state.problem.clone())
        };
        let Some(link) = link else { return Err(Refusal::Unknown(id.into())) };
        if let Some(problem) = problem {
            return Err(Refusal::Problem(problem));
        }
        self.write_all(engine, &link).map_err(Refusal::Problem)?;
        for part in ["all", "new"] {
            link.storage.remove(&format!("devices/{id}.{part}")).map_err(Refusal::Problem)?;
        }
        hold(&self.state).devices.remove(id);
        Ok(())
    }

    // ---- one round -----------------------------------------------------------------------------

    fn round(&self, engine: &impl Access) {
        let _turn = hold(&self.turn);
        let link = {
            let mut state = hold(&self.state);
            state.working = state.link.is_some();
            state.link.clone()
        };
        let Some(link) = link else { return };
        let number = {
            let mut signal = hold(&self.signal);
            signal.due = None;
            signal.asked = false;
            signal.started += 1;
            signal.started
        };
        let result = self.exchange(engine, &link);
        let delay = {
            let mut state = hold(&self.state);
            state.working = false;
            match result {
                Ok(()) => {
                    state.last_at = Some(iso(now()));
                    state.problem = None;
                    state.failures = 0;
                    if matches!(link.storage, Storage::Folder(_)) { POLL_FOLDER_MS } else { POLL_WEB_MS }
                }
                Err(problem) => {
                    self.dirty.store(true, Ordering::SeqCst);
                    if state.problem.as_ref().is_none_or(|before| before.reason != problem.reason) {
                        self.log(&format!("sync failed: {:?} ({})", problem.reason, problem.detail));
                    }
                    state.failures += 1;
                    state.problem = Some(problem);
                    // A change in the meantime does not make the network come back.
                    hold(&self.signal).due = None;
                    RETRY_MS[(state.failures - 1).min(RETRY_MS.len() - 1)]
                }
            }
        };
        self.plan(delay);
        hold(&self.signal).ended = number;
        self.wake.notify_all();
    }

    fn exchange(&self, engine: &impl Access, link: &Link) -> Result<()> {
        let (me, waiting) = {
            let state = hold(&self.state);
            (state.saved.device.id.clone(), state.waiting_files > 0)
        };
        let dirty = self.dirty.swap(false, Ordering::SeqCst);
        let listed = link.storage.list("devices");
        let heard = listed.as_ref().map_err(Clone::clone).and_then(|listed| self.listen(link, &me, listed));
        let (records, tags, problem) = match heard {
            Ok((records, tags)) => (records, tags, None),
            Err(problem) => (Vec::new(), Vec::new(), Some(problem)),
        };
        let own = format!("{me}.all");
        let published = listed.as_ref().is_ok_and(|listed| listed.iter().any(|entry| entry.name == own));
        if records.is_empty() && problem.is_none() && !dirty && !waiting && published {
            return self.keep_vault(link);
        }
        // Another database in place of the one that was sent from: what it has is not known out there.
        if engine.with(|engine| engine.sync().rev()).map_err(broken)? == 0 {
            hold(&self.state).saved.base = None;
        }
        // Also without an answer: what changed here must be noted while it is known when.
        let outcome = engine.with(|engine| engine.sync().exchange(&me, &records)).map_err(broken)?;
        hold(&self.state).seen.extend(tags);
        if let Some(problem) = problem {
            return Err(problem);
        }
        self.carry_files(engine, link, &outcome.wanted, &outcome.held)?;
        self.publish(engine, link, &me, &listed?)?;
        self.keep_vault(link)
    }

    /// Looked at once a day: without vault.json no further computer could join.
    fn keep_vault(&self, link: &Link) -> Result<()> {
        let (file, seen) = {
            let state = hold(&self.state);
            (state.saved.vault.as_ref().map(|key| key.file.clone()).unwrap_or_default(), state.vault_seen)
        };
        if file.is_empty() || now() - seen < DAY_MS {
            return Ok(());
        }
        if link.storage.read("vault.json")?.is_none() {
            link.storage.create("vault.json", &STANDARD.decode(&file).map_err(broken)?)?;
        }
        hold(&self.state).vault_seen = now();
        Ok(())
    }

    /// Files of other computers that are new or have changed, and their tags.
    fn listen(&self, link: &Link, me: &str, listed: &[Entry]) -> Result<(Vec<Records>, Vec<(String, String)>)> {
        let (mut heard, mut tags, mut strange) = (Vec::new(), Vec::new(), false);
        let mut present = HashSet::new();
        for Entry { name, tag, .. } in listed {
            let Some((id, part)) = own_name(name).filter(|(id, _)| *id != me) else { continue };
            present.insert(id.to_string());
            if hold(&self.state).seen.get(name) == Some(tag) {
                continue;
            }
            let path = format!("devices/{name}");
            let Some(sealed) = link.storage.read(&path)? else { continue };
            // Half copied by the cloud drive, most likely: it is read again next time.
            let Some(plain) = link.vault.unseal(&path, &sealed) else {
                strange = true;
                continue;
            };
            let format: Format = serde_json::from_slice(&plain).map_err(broken)?;
            if format.format > FORMAT {
                return Err(Problem::new(Reason::Newer, format!("format {}", format.format)));
            }
            let content: DeviceFile = serde_json::from_slice(&plain).map_err(broken)?;
            let mut state = hold(&self.state);
            let before = state.devices.get(id);
            let left = if part == "all" { content.left } else { before.is_some_and(|before| before.left) };
            let at = before.map(|before| before.at.clone()).filter(|at| *at > content.at).unwrap_or(content.at);
            state.devices.insert(id.into(), Known { name: content.device.name, at, left });
            heard.push(content.records);
            tags.push((name.clone(), tag.clone()));
        }
        let mut state = hold(&self.state);
        state.devices.retain(|id, _| present.contains(id));
        if strange && heard.is_empty() && state.devices.is_empty() && state.saved.base.is_none() {
            return Err(Problem::new(Reason::Passphrase, "the other computers use another passphrase"));
        }
        Ok((heard, tags))
    }

    fn carry_files(&self, engine: &impl Access, link: &Link, wanted: &[File], held: &[File]) -> Result<()> {
        if !held.is_empty() && hold(&self.state).uploaded.is_none() {
            let names = link.storage.list("files")?.into_iter().map(|entry| entry.name).collect();
            hold(&self.state).uploaded = Some(names);
        }
        for File { id, sha256 } in held {
            let name = link.vault.file_name(sha256);
            if hold(&self.state).uploaded.as_ref().is_some_and(|names| names.contains(&name)) {
                continue;
            }
            if let Some(content) = engine.with(|engine| engine.sync().content(id)).map_err(broken)? {
                let path = format!("files/{name}");
                link.storage.write(&path, &link.vault.seal(&path, &content))?;
            }
            if let Some(names) = &mut hold(&self.state).uploaded {
                names.insert(name);
            }
        }
        let mut left = 0;
        for File { id, sha256 } in wanted {
            let path = format!("files/{}", link.vault.file_name(sha256));
            let content = link.storage.read(&path)?.and_then(|sealed| link.vault.unseal(&path, &sealed));
            let content = content.filter(|content| ids::hex(&Sha256::digest(content)) == *sha256);
            let stored = match content {
                Some(content) => engine.with(|engine| engine.sync().store(id, &content)).map_err(broken)?,
                None => false,
            };
            left += usize::from(!stored);
        }
        hold(&self.state).waiting_files = left;
        Ok(())
    }

    fn publish(&self, engine: &impl Access, link: &Link, me: &str, listed: &[Entry]) -> Result<()> {
        let (base, sent) = {
            let state = hold(&self.state);
            (state.saved.base, state.saved.sent.clone())
        };
        let own = format!("{me}.all");
        let Some(base) = base.filter(|_| listed.iter().any(|entry| entry.name == own)) else {
            return self.write_all(engine, link);
        };
        let (records, count, rev) = engine.with(|engine| engine.sync().records(base.rev, Some(me))).map_err(broken)?;
        if count >= FOLD_AT || (now() - base.at > FOLD_AFTER_MS && rev > base.rev) {
            return self.write_all(engine, link);
        }
        let digest = ids::hex(&Sha256::digest(serde_json::to_string(&records).map_err(broken)?));
        if count == 0 || sent.as_ref() == Some(&digest) {
            return Ok(());
        }
        link.storage.write(&self.path("new"), &self.seal(link, "new", records, false)?)?;
        let mut state = hold(&self.state);
        state.saved.sent = Some(digest);
        self.save(&state);
        Ok(())
    }
    fn write_all(&self, engine: &impl Access, link: &Link) -> Result<()> {
        let (records, _, rev) = engine.with(|engine| engine.sync().records(0, None)).map_err(broken)?;
        let alive = mentioned(link, &records);
        link.storage.write(&self.path("all"), &self.seal(link, "all", records, false)?)?;
        link.storage.remove(&self.path("new"))?;
        {
            let mut state = hold(&self.state);
            state.saved.base = Some(Base { rev, at: now() });
            state.saved.sent = None;
            self.save(&state);
        }
        // Attachments that no computer has any more.
        for Entry { name, modified, .. } in link.storage.list("files")? {
            let ours = name.len() == 40 && name.bytes().all(|b| b.is_ascii_hexdigit());
            if ours && !alive.contains(&name) && modified > 0 && now() - modified > FORGET_FILE_MS {
                link.storage.remove(&format!("files/{name}"))?;
            }
        }
        Ok(())
    }

    fn path(&self, part: &str) -> String {
        format!("devices/{}.{part}", hold(&self.state).saved.device.id)
    }
    fn seal(&self, link: &Link, part: &str, records: Records, left: bool) -> Result<Vec<u8>> {
        let device = Name { id: hold(&self.state).saved.device.id.clone(), name: self.host.clone() };
        let file = DeviceFile { format: FORMAT, device, at: iso(now()), left, records };
        Ok(link.vault.seal(&self.path(part), &serde_json::to_vec(&file).map_err(broken)?))
    }
}

/// Why a request was turned down, on its way through `api.rs` as text.
enum Refusal {
    Problem(Problem),
    State(&'static str),
    Unknown(String),
}
impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let value = match self {
            Self::Problem(Problem { reason: Reason::Address, detail }) => json!({ "message": detail, "reason": "address" }),
            Self::Problem(Problem { reason, detail }) => {
                json!({ "message": format!("Syncing could not be turned on: {detail}"), "reason": reason })
            }
            Self::State(message) => json!({ "message": message, "state": true }),
            Self::Unknown(id) => json!({ "device": id }),
        };
        write!(f, "{value}")
    }
}

fn mentioned(link: &Link, records: &Records) -> HashSet<String> {
    let purged = |task: &str| records.get("task").and_then(|tasks| tasks.get(task)?.get("gone")).is_some_and(|gone| gone.0["all"] == true);
    let files = records.get("file").into_iter().flatten().filter_map(|(_, data)| {
        let meta = &data.get("meta")?.0;
        (!purged(meta["task"].as_str()?)).then(|| link.vault.file_name(meta["sha256"].as_str().unwrap_or("")))
    });
    files.collect()
}

/// The vault that is there, or a new one when this is the first computer.
fn unlock(storage: &Storage, passphrase: &str) -> Result<(Vault, Vec<u8>)> {
    if let Some(found) = storage.read("vault.json")? {
        return Ok((Vault::open(&found, passphrase)?, found));
    }
    // Files without their vault: a cloud drive that is still downloading, not an empty place.
    if storage.list("devices")?.iter().any(|entry| own_name(&entry.name).is_some()) {
        return Err(Problem::new(Reason::Folder, "vault.json has not arrived yet"));
    }
    let (vault, file) = Vault::create(passphrase)?;
    if storage.create("vault.json", &file)? {
        return Ok((vault, file));
    }
    let file = storage.read("vault.json")?.unwrap_or_default();
    Ok((Vault::open(&file, passphrase)?, file))
}

/// `<16 hex digits>.all` or `.new`.
fn own_name(name: &str) -> Option<(&str, &str)> {
    let (id, part) = name.split_once('.')?;
    let hex = id.len() == 16 && id.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    (hex && matches!(part, "all" | "new")).then_some((id, part))
}
fn new_device(host: &str) -> Device {
    Device { id: ids::hex(&ids::random::<8>()), host: host.into() }
}
fn storage_of(place: &Place) -> Storage {
    match place {
        Place::Folder { folder } => Storage::Folder(folder.into()),
        Place::Webdav { url, user, password } => Storage::web_dav(url, user, password),
    }
}
fn checked(place: Place) -> std::result::Result<Place, Refusal> {
    let refuse = |reason, detail: &str| Err(Refusal::Problem(Problem::new(reason, detail)));
    match place {
        Place::Folder { folder } => {
            let path = Path::new(&folder);
            if !path.is_absolute() || path.parent().is_none() {
                return refuse(Reason::Folder, "Give the full path of a folder");
            }
            let folder = std::path::absolute(path).unwrap_or_else(|_| path.into()).to_string_lossy().trim_end_matches(['/', '\\']).to_string();
            Ok(Place::Folder { folder })
        }
        Place::Webdav { url, user, password } => {
            let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"));
            let server = rest.and_then(|rest| rest.split('/').next()).unwrap_or("");
            let (host, port) = server.split_once(':').unwrap_or((server, "443"));
            let named = !host.is_empty() && host.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'.' || b == b'-');
            if !named || port.parse::<u16>().is_err() || url.contains(|c: char| c.is_whitespace() || matches!(c, '?' | '#')) {
                return refuse(Reason::Address, "Give the full address, starting with https://");
            }
            if url.starts_with("http://") && !is_local_host(&host.to_ascii_lowercase()) {
                return refuse(Reason::Address, "The address must start with https://");
            }
            Ok(Place::Webdav { url: url.trim_end_matches('/').into(), user, password })
        }
    }
}

/// What the person calls this computer.
fn host_name() -> String {
    #[cfg(windows)]
    {
        use windows_sys::Win32::System::SystemInformation::{ComputerNameDnsHostname, GetComputerNameExW};
        let (mut name, mut length) = ([0u16; 256], 256u32);
        // SAFETY: the buffer is as long as it is said to be.
        if unsafe { GetComputerNameExW(ComputerNameDnsHostname, name.as_mut_ptr(), &mut length) } != 0 {
            return String::from_utf16_lossy(&name[..length as usize]);
        }
    }
    std::env::var("COMPUTERNAME").or_else(|_| std::env::var("HOSTNAME")).unwrap_or_else(|_| "TodoCue".into())
}

/// Cloud drives that keep a folder on this computer.
fn cloud_folders() -> Vec<Value> {
    let user = PathBuf::from(std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).unwrap_or_default());
    let set = |name: &str| std::env::var_os(name).map(PathBuf::from);
    let places = [
        ("OneDrive", set("OneDriveConsumer").or_else(|| set("OneDrive"))),
        ("OneDrive", set("OneDriveCommercial")),
        ("OneDrive", Some(user.join("OneDrive"))),
        ("坚果云", Some(user.join("Nutstore Files"))),
        ("坚果云", Some(user.join("Nutstore"))),
        ("iCloud", Some(user.join("iCloudDrive"))),
        ("Dropbox", Some(user.join("Dropbox"))),
        ("Google Drive", Some(user.join("Google Drive"))),
    ];
    let mut seen = HashSet::new();
    places
        .into_iter()
        .filter_map(|(name, folder)| Some((name, folder?)))
        .filter(|(_, folder)| folder.is_dir() && seen.insert(folder.clone()))
        .map(|(name, folder)| json!({ "name": name, "folder": folder.join("TodoCue").to_string_lossy() }))
        .collect()
}
