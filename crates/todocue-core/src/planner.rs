//! The end-of-day wrap-up: when it is due, kept in `planner.json` (the Windows host reads
//! `enabled` and `nextAt` from it).

use crate::{
    engine::Engine,
    error::Result,
    files,
    input::{self, Reader},
    policy::Policy,
    time::{self, iso, ms},
};
use serde_json::{json, Map, Value};
use std::path::PathBuf;

pub const FILE: &str = "planner.json";

#[derive(Clone, Debug, PartialEq)]
struct Settings {
    enabled: bool,
    time: String,
    work_end: String,
    weekdays: Vec<i64>,
}
impl Default for Settings {
    fn default() -> Self {
        Self { enabled: false, time: "17:30".into(), work_end: "18:00".into(), weekdays: (1..=5).collect() }
    }
}
fn weekdays(value: &Value) -> input::Check<Vec<i64>> {
    let days = input::list(1, 7, input::int(1, 7))(value)?;
    let mut unique = days.clone();
    unique.sort_unstable();
    unique.dedup();
    if unique.len() == days.len() { Ok(days) } else { Err("Invalid input".into()) }
}
impl Settings {
    fn json(&self) -> Value {
        json!({ "enabled": self.enabled, "time": self.time, "workEnd": self.work_end, "weekdays": self.weekdays })
    }
    /// The next local wrap-up after `now`, skipping the day already handled.
    fn next(&self, now: i64, zone: &str, handled: Option<&str>) -> Option<String> {
        let today = time::local_date(now, zone);
        (0..=7)
            .filter(|_| self.enabled)
            .map(|offset| time::add_days(&today, offset))
            .filter(|day| Some(day.as_str()) != handled && self.weekdays.contains(&time::weekday(day)))
            .filter_map(|day| time::local_to_ms(&day, &self.time, zone).ok())
            .find(|at| *at > now)
            .map(iso)
    }
}

pub struct Planner {
    file: Option<PathBuf>,
    settings: Settings,
    handled: Option<String>,
    next: Option<String>,
}

impl Planner {
    pub fn load(engine: &Engine) -> Self {
        let file = engine.home.as_ref().map(|home| home.join(FILE));
        let mut planner = Self { file, settings: Settings::default(), handled: None, next: None };
        let Some(saved) = planner.file.as_deref().and_then(files::read_json) else { return planner };
        let mut input = Reader::new(&saved);
        let settings = Settings {
            enabled: input.required("enabled", input::boolean),
            time: input.required("time", input::clock),
            work_end: input.required("workEnd", input::clock),
            weekdays: input.required("weekdays", weekdays),
        };
        let handled = input.nullable("lastDate", input::date).flatten();
        let next = input.nullable("nextAt", input::string).flatten();
        if input.finish().is_ok() && next.as_deref().is_none_or(|next| next.ends_with('Z') && ms(next).is_some()) {
            (planner.settings, planner.handled, planner.next) = (settings, handled, next);
        }
        planner
    }
    pub fn next_at(&self) -> Option<i64> {
        self.next.as_deref().and_then(ms)
    }
    pub fn snapshot(&self, engine: &Engine) -> Result<Value> {
        let rows: Vec<(String, i64)> = engine.all(
            "SELECT task_stats.task_id, planner_deferrals FROM task_stats
      JOIN tasks ON tasks.id = task_stats.task_id WHERE tasks.status = 'todo' AND planner_deferrals > 0",
            [],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )?;
        let deferrals: Map<String, Value> = rows.into_iter().map(|(id, count)| (id, json!(count))).collect();
        let privacy = engine.home.as_deref().map(Policy::load).transpose()?.is_some_and(|policy| policy.privacy);
        Ok(json!({ "settings": self.settings.json(), "nextAt": self.next, "privacy": privacy, "deferrals": deferrals }))
    }
    pub fn update(&mut self, engine: &Engine, value: &Value) -> Result<()> {
        let mut input = Reader::new(value);
        let current = self.settings.clone();
        let updated = Settings {
            enabled: input.optional("enabled", input::boolean).unwrap_or(current.enabled),
            time: input.optional("time", input::clock).unwrap_or(current.time),
            work_end: input.optional("workEnd", input::clock).unwrap_or(current.work_end),
            weekdays: input.optional("weekdays", weekdays).unwrap_or(current.weekdays),
        };
        if value.as_object().is_none_or(Map::is_empty) {
            input.issue("", "Invalid input");
        }
        input.finish()?;
        self.commit(engine, updated, self.handled.clone(), true)
    }
    /// Plan again from now. True exactly once per local day, when its time has come; a day missed
    /// entirely is skipped, not replayed.
    pub fn tick(&mut self, engine: &Engine) -> Result<bool> {
        if !self.settings.enabled {
            return Ok(false);
        }
        let (now, zone) = (engine.now_ms(), &engine.timezone);
        let today = time::local_date(now, zone);
        let due = self.handled.as_ref() != Some(&today)
            && self.settings.weekdays.contains(&time::weekday(&today))
            && self.next_at() == time::local_to_ms(&today, &self.settings.time, zone).ok()
            && self.next_at().is_some_and(|next| next <= now);
        let handled = if due { Some(today) } else { self.handled.clone() };
        self.commit(engine, self.settings.clone(), handled, false)?;
        Ok(due)
    }
    fn commit(&mut self, engine: &Engine, settings: Settings, handled: Option<String>, always: bool) -> Result<()> {
        let next = settings.next(engine.now_ms(), &engine.timezone, handled.as_deref());
        if always || next != self.next || handled != self.handled {
            if let Some(file) = &self.file {
                let mut value = settings.json();
                value["lastDate"] = json!(handled);
                value["nextAt"] = json!(next);
                files::write_json(file, &value)?;
            }
        }
        (self.settings, self.handled, self.next) = (settings, handled, next);
        Ok(())
    }
    /// What the wrap-up says, or nothing while it should stay quiet.
    pub fn notification(engine: &Engine) -> Result<Option<Value>> {
        let quiet = engine.quiet(false)?;
        if quiet.privacy || quiet.busy() {
            return Ok(None);
        }
        let today = engine.today_view()?;
        let (done, left) = (today.completed.len(), today.remaining);
        Ok(Some(json!({
            "id": format!("planner-{}", today.date), "thread": "planner", "sound": false,
            "title": "下班前收尾", "body": format!("今天完成 {done} 项，剩余 {left} 项。查看明日计划。"),
            "english": { "title": "Wrap up your day",
                "body": format!("{done} completed, {left} remaining. Review tomorrow’s plan.") },
        })))
    }
}
