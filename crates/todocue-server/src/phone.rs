//! Sends reminders on to the phone: at once, or, when the person only wants them while away, once
//! nobody has touched the computer for a few minutes and the reminder is still waiting.

use crate::{home, post};
use serde_json::{json, Value};
use std::{
    collections::VecDeque,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    thread,
};
use todocue_core::{
    phone::{accepted, Phone, Push},
    scheduler::Ready,
    time::{iso, Clock, SystemClock, MINUTE_MS},
    Engine,
};

/// This long without a key or the mouse means nobody is there.
const AWAY_MS: i64 = 3 * MINUTE_MS;
/// A reminder nobody walked away from within this time was seen on the computer.
const WAIT_MS: i64 = 30 * MINUTE_MS;
/// Reminders remembered, so a retried delivery does not reach the phone twice.
const REMEMBERED: usize = 200;

struct Waiting {
    push: Push,
    /// Task and reminder time; still open means still waiting for an answer.
    tasks: Vec<(String, String)>,
    until: i64,
}

pub struct Outbox {
    home: PathBuf,
    /// How the latest one went, shown in the settings.
    last: Arc<Mutex<Value>>,
    waiting: Mutex<Vec<Waiting>>,
    seen: Mutex<VecDeque<String>>,
}

impl Outbox {
    pub fn new(home: &Path, last: Arc<Mutex<Value>>) -> Self {
        Self { home: home.into(), last, waiting: Mutex::default(), seen: Mutex::default() }
    }

    pub fn add(&self, ready: &Ready) {
        let Some(reminded) = ready.reminded() else { return };
        let phone = Phone::load(&self.home);
        let Some(push) = phone.push(&self.home, &ready.payload, reminded.urgent) else { return };
        {
            let mut seen = self.seen.lock().unwrap();
            let fresh: Vec<String> = reminded.keys.into_iter().filter(|key| !seen.contains(key)).collect();
            if fresh.is_empty() {
                return;
            }
            seen.extend(fresh);
            while seen.len() > REMEMBERED {
                seen.pop_front();
            }
        }
        if phone.when_away && idle_ms() < AWAY_MS {
            let until = SystemClock.now_ms() + WAIT_MS;
            self.waiting.lock().unwrap().push(Waiting { push, tasks: reminded.tasks, until });
        } else {
            self.send(push);
        }
    }

    /// Called every few seconds.
    pub fn look(&self, engine: &Engine, now: i64) {
        if !self.waiting.lock().unwrap().is_empty() {
            for push in self.due(engine, now, idle_ms()) {
                self.send(push);
            }
        }
    }
    fn due(&self, engine: &Engine, now: i64, idle: i64) -> Vec<Push> {
        let mut due = Vec::new();
        self.waiting.lock().unwrap().retain(|waiting| {
            let open = |(task, at): &(String, String)| {
                engine.exists("SELECT 1 FROM tasks WHERE id = ? AND status = 'todo' AND reminder_at = ?", [task, at]).unwrap_or(false)
            };
            if now > waiting.until || !waiting.tasks.iter().any(open) {
                return false;
            }
            if idle >= AWAY_MS {
                due.push(waiting.push.clone());
            }
            idle < AWAY_MS
        });
        due
    }

    fn send(&self, push: Push) {
        let (home, last) = (self.home.clone(), self.last.clone());
        let work = move || {
            let sent = post::json(&push.url, &push.body).and_then(|(status, text)| accepted(status, &text));
            if let Err(error) = &sent {
                // Never the address: whoever reads the log could write to the phone.
                home::log(Some(&home), "warn", &format!("phone reminder failed: {error}"));
            }
            let at = iso(SystemClock.now_ms());
            *last.lock().unwrap() = json!({ "at": at, "ok": sent.is_ok(), "error": sent.err() });
        };
        let _ = thread::Builder::new().name("todocue-phone".into()).spawn(work);
    }
}

/// Since the last key press or mouse move in this session. Elsewhere nobody can tell: always away.
fn idle_ms() -> i64 {
    #[cfg(windows)]
    {
        use windows_sys::Win32::{
            System::SystemInformation::GetTickCount,
            UI::Input::KeyboardAndMouse::{GetLastInputInfo, LASTINPUTINFO},
        };
        let mut info = LASTINPUTINFO { cbSize: std::mem::size_of::<LASTINPUTINFO>() as u32, dwTime: 0 };
        // SAFETY: a plain out-parameter of the size it is told.
        unsafe { if GetLastInputInfo(&mut info) != 0 { i64::from(GetTickCount().wrapping_sub(info.dwTime)) } else { 0 } }
    }
    #[cfg(not(windows))]
    i64::MAX
}

#[cfg(test)]
mod tests {
    use super::*;
    use todocue_core::{db, engine::CreateTask};

    #[test]
    fn waits_until_nobody_is_there_and_forgets_what_was_answered() {
        let engine = Engine::new(db::open(None, None).unwrap().db, Box::new(SystemClock), Some("Asia/Shanghai")).unwrap();
        let at = iso(SystemClock.now_ms() + MINUTE_MS);
        let create = |title: &str| {
            let input = CreateTask::parse(&json!({ "title": title, "reminderAt": at })).unwrap();
            engine.create_task(&input, None).unwrap().0.id
        };
        let (left, answered) = (create("还在等"), create("做完了"));
        let outbox = Outbox::new(Path::new("."), Arc::default());
        for task in [&left, &answered] {
            let push = Push { url: task.clone(), body: String::new() };
            outbox.waiting.lock().unwrap().push(Waiting { push, tasks: vec![(task.clone(), at.clone())], until: 1000 });
        }
        engine.complete_task(&answered, None).unwrap();
        assert!(outbox.due(&engine, 0, AWAY_MS - 1).is_empty(), "somebody is still there");
        let sent: Vec<String> = outbox.due(&engine, 1, AWAY_MS).into_iter().map(|push| push.url).collect();
        assert_eq!(sent, [left.clone()]);
        assert!(outbox.due(&engine, 2, AWAY_MS).is_empty(), "only once");
        let push = Push { url: left.clone(), body: String::new() };
        outbox.waiting.lock().unwrap().push(Waiting { push, tasks: vec![(left, at)], until: 1000 });
        assert!(outbox.due(&engine, 1001, AWAY_MS).is_empty(), "too late to matter");
    }
}
