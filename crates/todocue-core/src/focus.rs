//! Focus sessions: one at a time, kept in the database so a restart does not lose it.

use crate::{
    db::optional,
    engine::Engine,
    error::{Error, Result},
    ids,
    time::{ms, MINUTE_MS},
};
use rusqlite::{params, TransactionBehavior};
use serde::{Deserialize, Serialize};
use serde_json::{json, Map, Value};

const KEY: &str = "focus.session";
pub const MAX_MINUTES: i64 = 1440;

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Session {
    id: String,
    version: i64,
    task_id: Option<String>,
    language: String,
    auto_pause: bool,
    duration_ms: i64,
    elapsed_ms: i64,
    running_since: Option<i64>,
    paused_by: Option<String>,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Finished {
    #[serde(flatten)]
    session: Session,
    reason: String,
    ended_at: i64,
    notify_at: Option<i64>,
    attempts: i64,
}
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
struct Sessions {
    active: Option<Session>,
    last: Option<Finished>,
}
struct FocusTask {
    title: String,
    status: String,
    estimate: Option<i64>,
    spent: i64,
}

impl Session {
    fn deadline(&self) -> Option<i64> {
        self.running_since.map(|since| since + self.duration_ms - self.elapsed_ms)
    }
    fn elapsed(&self, now: i64) -> i64 {
        self.duration_ms.min(self.elapsed_ms + self.running_since.map_or(0, |since| (now - since).max(0)))
    }
    fn describe(&self, task: Option<&FocusTask>, elapsed: i64, spent: i64) -> Value {
        let free = if self.language == "en" { "Free focus" } else { "自由专注" };
        json!({
            "id": self.id, "taskId": self.task_id, "title": task.map_or(free, |task| &task.title),
            "durationSeconds": self.duration_ms / 1000, "elapsedSeconds": elapsed / 1000,
            "spentSeconds": spent / 1000, "estimateMinutes": task.and_then(|task| task.estimate),
        })
    }
}

/// The running session as the clients see it.
#[derive(Clone, Debug)]
pub struct FocusState {
    pub value: Value,
    pub paused: bool,
    pub ends_at: Option<i64>,
    pub remaining_seconds: i64,
}

pub struct Start {
    pub task_id: Option<String>,
    pub minutes: i64,
    pub auto_pause: bool,
    pub language: String,
}

pub struct Focus<'e>(&'e Engine);

impl Engine {
    pub fn focus(&self) -> Focus<'_> {
        Focus(self)
    }
}

impl Focus<'_> {
    fn read(&self) -> Result<Sessions> {
        Ok(self.0.setting(KEY)?.map(|text| serde_json::from_str(&text)).transpose()?.unwrap_or_default())
    }
    fn write(&self, sessions: &Sessions) -> Result<()> {
        self.0.set_setting(KEY, &serde_json::to_string(sessions)?)
    }
    /// Takes the write lock before reading, so two processes cannot both act on one session.
    fn locked<T>(&self, work: impl FnOnce() -> Result<T>) -> Result<T> {
        if !self.0.db.is_autocommit() {
            return work();
        }
        let tx = rusqlite::Transaction::new_unchecked(&self.0.db, TransactionBehavior::Immediate)?;
        let value = work()?;
        tx.commit()?;
        Ok(value)
    }
    fn task(&self, id: Option<&String>) -> Result<Option<FocusTask>> {
        let Some(id) = id else { return Ok(None) };
        self.0.one(
            "SELECT title, status, estimate_minutes, COALESCE(focus_spent_ms, 0)
    FROM tasks LEFT JOIN task_stats ON task_stats.task_id = tasks.id WHERE tasks.id = ?",
            [id],
            |row| Ok(FocusTask { title: row.get(0)?, status: row.get(1)?, estimate: row.get(2)?, spent: row.get(3)? }),
        )
    }
    fn add_spent(&self, prefix: &str, task: &str, ms: i64) -> Result<()> {
        self.0.run(
            &format!(
                "INSERT INTO {prefix}task_stats (task_id, focus_spent_ms) VALUES (?, ?)
    ON CONFLICT(task_id) DO UPDATE SET focus_spent_ms = focus_spent_ms + excluded.focus_spent_ms"
            ),
            params![task, ms.max(0)],
        )?;
        Ok(())
    }

    fn state_of(&self, session: Option<&Session>) -> Result<Option<FocusState>> {
        let Some(session) = session else { return Ok(None) };
        let elapsed = session.elapsed(self.0.now_ms());
        if elapsed >= session.duration_ms {
            return Ok(None);
        }
        let task = self.task(session.task_id.as_ref())?;
        if session.task_id.is_some() && task.as_ref().is_none_or(|task| task.status != "todo") {
            return Ok(None);
        }
        let mut value = session.describe(task.as_ref(), elapsed, task.as_ref().map_or(0, |task| task.spent) + elapsed);
        let paused = session.running_since.is_none();
        let remaining_seconds = (session.duration_ms - elapsed + 999) / 1000;
        for (key, field) in [
            ("version", json!(session.version)),
            ("autoPause", json!(session.auto_pause)),
            ("paused", json!(paused)),
            ("pausedBy", json!(session.paused_by)),
            ("endsAt", json!(session.deadline())),
            ("remainingSeconds", json!(remaining_seconds)),
        ] {
            value[key] = field;
        }
        Ok(Some(FocusState { value, paused, ends_at: session.deadline(), remaining_seconds }))
    }
    pub fn state(&self) -> Result<Option<FocusState>> {
        self.state_of(self.read()?.active.as_ref())
    }
    pub fn snapshot(&self) -> Result<Value> {
        let sessions = self.read()?;
        let last = match &sessions.last {
            None => Value::Null,
            Some(last) => {
                let task = self.task(last.session.task_id.as_ref())?;
                if last.session.task_id.is_some() && task.is_none() {
                    Value::Null
                } else {
                    let elapsed = last.session.elapsed_ms;
                    let mut value =
                        last.session.describe(task.as_ref(), elapsed, task.as_ref().map_or(elapsed, |task| task.spent));
                    value["reason"] = json!(last.reason);
                    value["endedAt"] = json!(last.ended_at);
                    value
                }
            }
        };
        let active = self.state_of(sessions.active.as_ref())?.map(|state| state.value);
        Ok(json!({ "active": active, "last": last }))
    }

    /// `change` returns the id of the session it touched; nothing is written or announced otherwise.
    fn update(&self, change: impl FnOnce(&mut Sessions, i64) -> Result<Option<String>>) -> Result<()> {
        let changed = self.locked(|| {
            let mut sessions = self.read()?;
            let id = change(&mut sessions, self.0.now_ms())?;
            if id.is_some() {
                self.write(&sessions)?;
            }
            Ok(id)
        })?;
        if let Some(id) = changed {
            self.0.emit("focus.updated", Some(&id), None);
            self.0.emit("reminder.updated", Some("focus"), None);
        }
        Ok(())
    }

    pub fn start(&self, input: Start) -> Result<()> {
        self.update(|sessions, now| {
            if sessions.active.is_some() {
                return Err(Error::invalid_state("Finish the current focus session first"));
            }
            if !(1..=MAX_MINUTES).contains(&input.minutes) {
                return Err(Error::validation("Invalid focus duration"));
            }
            if let Some(id) = &input.task_id {
                let task = self.task(Some(id))?.ok_or_else(|| Error::not_found("task", id))?;
                if task.status != "todo" {
                    return Err(Error::invalid_state("Focus requires an open task"));
                }
            }
            let id = ids::uuid();
            sessions.active = Some(Session {
                id: id.clone(),
                version: 1,
                task_id: input.task_id,
                language: input.language,
                auto_pause: input.auto_pause,
                duration_ms: input.minutes * MINUTE_MS,
                elapsed_ms: 0,
                running_since: Some(now),
                paused_by: None,
            });
            Ok(Some(id))
        })
    }

    fn finish(&self, sessions: &mut Sessions, now: i64, reason: &str) -> Result<()> {
        let Some(mut session) = sessions.active.take() else { return Ok(()) };
        session.elapsed_ms = session.elapsed(now);
        session.running_since = None;
        if let (Some(id), true) = (&session.task_id, self.task(session.task_id.as_ref())?.is_some()) {
            self.add_spent("", id, session.elapsed_ms)?;
        }
        self.0.log_focus(session.task_id.as_deref(), session.elapsed_ms, now)?;
        sessions.last = Some(Finished {
            session,
            reason: reason.into(),
            ended_at: now,
            notify_at: (reason == "elapsed").then_some(now),
            attempts: 0,
        });
        Ok(())
    }

    /// `pause`, `resume`, `finish` or `extend`.
    pub fn act(&self, action: &str, id: &str, expected: i64, minutes: i64) -> Result<()> {
        self.update(|sessions, now| {
            let session = sessions
                .active
                .as_mut()
                .filter(|session| session.id == id && session.elapsed(now) < session.duration_ms)
                .ok_or_else(|| Error::invalid_state("This focus session has ended"))?;
            if session.version != expected {
                return Err(Error::conflict(id, expected, session.version));
            }
            session.version += 1;
            match action {
                "finish" => self.finish(sessions, now, "finished")?,
                "extend" => {
                    if minutes < 1 || minutes + session.duration_ms / MINUTE_MS > MAX_MINUTES {
                        return Err(Error::validation("Invalid focus extension"));
                    }
                    session.duration_ms += minutes * MINUTE_MS;
                }
                "pause" => {
                    if session.running_since.is_none() {
                        return Err(Error::invalid_state("Focus is already paused"));
                    }
                    session.elapsed_ms = session.elapsed(now);
                    session.running_since = None;
                    session.paused_by = Some("user".into());
                }
                _ => {
                    if session.running_since.is_some() {
                        return Err(Error::invalid_state("Focus is already running"));
                    }
                    session.running_since = Some(now);
                    session.paused_by = None;
                }
            }
            Ok(Some(id.to_string()))
        })
    }

    /// The person left: take back the idle time and pause. `sleeping` names the session seen before
    /// the machine slept, so a stale observation cannot pause a newer one.
    pub fn away(&self, seconds: f64, sleeping: Option<(&str, i64)>) -> Result<()> {
        let idle = (seconds * 1000.0).round();
        if seconds < 0.0 || !idle.is_finite() || idle > 9_007_199_254_740_991.0 {
            return Err(Error::validation("Invalid idle time"));
        }
        self.update(|sessions, now| {
            let Some(active) = sessions.active.as_mut().filter(|session| session.auto_pause) else { return Ok(None) };
            let Some(since) = active.running_since else { return Ok(None) };
            let stopped = now - idle as i64;
            let stale = match sleeping {
                Some((id, version)) => active.id != id || active.version != version,
                None => stopped < since - 2000 || active.deadline().is_some_and(|deadline| now >= deadline),
            };
            if stale {
                return Ok(None);
            }
            active.elapsed_ms = active.elapsed(stopped);
            active.running_since = None;
            active.paused_by = Some("away".into());
            active.version += 1;
            Ok(Some(active.id.clone()))
        })
    }

    /// End a session whose time is up or whose task was closed or deleted.
    pub fn reconcile(&self, deleted: Option<&str>) -> Result<()> {
        let active = self.read()?.active;
        if deleted.is_none() && (active.is_none() || self.state_of(active.as_ref())?.is_some()) {
            return Ok(());
        }
        self.update(|sessions, now| {
            let mut changed = None;
            if deleted.is_some() && sessions.last.as_ref().is_some_and(|last| last.session.task_id.as_deref() == deleted) {
                changed = sessions.last.take().map(|last| last.session.id);
            }
            let Some(session) = sessions.active.clone() else { return Ok(changed) };
            let task = self.task(session.task_id.as_ref())?;
            match (&session.task_id, task) {
                (Some(id), None) => {
                    let trashed: Option<String> =
                        optional(self.0.db.query_row("SELECT deleted_at FROM trash_tasks WHERE id = ?", [id], |row| row.get(0)))?;
                    if let Some(at) = trashed.as_deref().and_then(ms) {
                        self.add_spent("trash_", id, session.elapsed(at))?;
                        self.0.log_focus(Some(id), session.elapsed(at), at)?;
                    }
                    sessions.active = None;
                }
                (Some(_), Some(task)) if task.status != "todo" => self.finish(sessions, now, "task")?,
                _ => match session.deadline().filter(|due| now >= *due) {
                    Some(due) => self.finish(sessions, due, "elapsed")?,
                    None => return Ok(changed),
                },
            }
            Ok(Some(session.id))
        })
    }

    /// Estimates and time spent, in minutes, for every task that has either.
    pub fn estimates(&self) -> Result<Value> {
        let active = self.read()?.active;
        let task = active.as_ref().and_then(|session| session.task_id.clone());
        let rows: Vec<(String, Option<i64>, Option<i64>)> = self.0.all(
            "SELECT id, estimate_minutes, focus_spent_ms FROM tasks
      LEFT JOIN task_stats ON task_stats.task_id = tasks.id
      WHERE estimate_minutes IS NOT NULL OR focus_spent_ms > 0 OR tasks.id = ?",
            [&task],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;
        let (mut estimates, mut spent) = (Map::new(), Map::new());
        for (id, estimate, value) in rows {
            let running = active.as_ref().filter(|_| task.as_ref() == Some(&id)).map_or(0, |s| s.elapsed(self.0.now_ms()));
            let total = value.unwrap_or(0) + running;
            if total > 0 {
                spent.insert(id.clone(), json!((total as f64 / 600.0).round() / 100.0));
            }
            if let Some(minutes) = estimate {
                estimates.insert(id, json!(minutes));
            }
        }
        Ok(json!({ "estimates": estimates, "spentMinutes": spent }))
    }

    pub fn wake_at(&self, include_alert: bool) -> Result<Option<i64>> {
        let sessions = self.read()?;
        let alert = sessions.last.filter(|_| include_alert).and_then(|last| last.notify_at);
        Ok(sessions.active.and_then(|session| session.deadline()).into_iter().chain(alert).min())
    }
    /// Take the "time is up" notification to deliver, at most three tries.
    pub fn claim_alert(&self) -> Result<Option<Value>> {
        let now = self.0.now_ms();
        let waiting = |last: &Finished| last.notify_at.is_some_and(|at| at <= now);
        if !self.read()?.last.as_ref().is_some_and(waiting) {
            return Ok(None);
        }
        self.locked(|| {
            let mut sessions = self.read()?;
            let Some(last) = sessions.last.as_mut().filter(|last| waiting(last)) else { return Ok(None) };
            let task = self.task(last.session.task_id.as_ref())?;
            let stale = now - last.ended_at >= 3_600_000 || last.session.task_id.is_some() && task.is_none();
            last.attempts += 1;
            last.notify_at = (!stale && last.attempts < 3).then(|| now + last.attempts * MINUTE_MS);
            let alert = json!({
                "id": last.session.id, "taskId": last.session.task_id, "language": last.session.language,
                "title": task.map(|task| task.title),
            });
            self.write(&sessions)?;
            Ok((!stale).then_some(alert))
        })
    }
    pub fn acknowledge_alert(&self, id: &str) -> Result<()> {
        self.locked(|| {
            let mut sessions = self.read()?;
            if let Some(last) = sessions.last.as_mut().filter(|last| last.session.id == id && last.notify_at.is_some()) {
                last.notify_at = None;
                self.write(&sessions)?;
            }
            Ok(())
        })
    }
}
