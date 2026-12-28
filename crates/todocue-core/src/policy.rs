//! When reminders keep quiet: a pause, work-day hours, a running focus session or a meeting.

use crate::{
    engine::Engine,
    error::{Error, Result},
    files, input,
    time::{self, iso, ms, MINUTE_MS},
};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::Path;

const FILE: &str = "reminder-policy.json";
/// How long a detected meeting holds reminders before it is looked at again.
pub const MEETING_HOLD_MS: i64 = MINUTE_MS;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Hours {
    pub start: String,
    pub end: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Policy {
    pub privacy: bool,
    pub until: Option<String>,
    pub workdays: Option<Hours>,
    pub timezone: String,
    pub skipped_until: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub meeting_quiet: Option<bool>,
}

#[derive(Default)]
pub struct Changes {
    pub privacy: Option<bool>,
    pub meeting_quiet: Option<bool>,
    pub workdays: input::Patch<Hours>,
    pub until: input::Patch<String>,
    pub minutes: Option<i64>,
}

#[derive(Clone, Debug, Default)]
pub struct Quiet {
    pub privacy: bool,
    pub quiet_until: Option<i64>,
    pub focus_until: Option<i64>,
    pub meeting_until: Option<i64>,
}
impl Quiet {
    pub fn busy(&self) -> bool {
        self.quiet_until.or(self.focus_until).or(self.meeting_until).is_some()
    }
}

impl Policy {
    pub fn load(home: &Path) -> Result<Self> {
        match std::fs::read(home.join(FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| Error::validation("Invalid reminder policy")),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(Self {
                privacy: false,
                until: None,
                workdays: None,
                timezone: time::system_timezone(),
                skipped_until: None,
                meeting_quiet: None,
            }),
            Err(error) => Err(error.into()),
        }
    }
    fn workday_end(&self, now: i64) -> Option<String> {
        let Hours { start, end } = self.workdays.as_ref()?;
        let today = time::local_date(now, &self.timezone);
        let overnight = start >= end;
        let days = if overnight { vec![time::add_days(&today, -1), today] } else { vec![today] };
        days.into_iter().filter(|day| time::weekday(day) <= 5).find_map(|day| {
            let from = time::local_to_ms(&day, start, &self.timezone).ok()?;
            let last = if overnight { time::add_days(&day, 1) } else { day };
            let to = time::local_to_ms(&last, end, &self.timezone).ok()?;
            (self.skipped_until.as_deref() != Some(&iso(to)) && from <= now && now < to).then(|| iso(to))
        })
    }
    pub fn quiet_until(&self, now: i64) -> Option<String> {
        self.workday_end(now).max(self.until.clone().filter(|until| ms(until).is_some_and(|until| until > now)))
    }
    pub fn next_workday_start(&self, now: i64) -> Option<String> {
        let start = &self.workdays.as_ref()?.start;
        let today = time::local_date(now, &self.timezone);
        (0..=3)
            .map(|offset| time::add_days(&today, offset))
            .filter(|day| time::weekday(day) <= 5)
            .filter_map(|day| time::local_to_ms(&day, start, &self.timezone).ok())
            .find(|from| *from > now)
            .map(iso)
    }
    pub fn update(home: &Path, now: i64, timezone: &str, changes: Changes) -> Result<Self> {
        let mut policy = Self::load(home)?;
        policy.timezone = time::assert_timezone(timezone)?;
        policy.privacy = changes.privacy.unwrap_or(policy.privacy);
        policy.meeting_quiet = changes.meeting_quiet.or(policy.meeting_quiet);
        if let Some(hours) = changes.workdays {
            let bad = |h: &Hours| input::clock(&json!(h.start)).is_err() || input::clock(&json!(h.end)).is_err() || h.start == h.end;
            if hours.as_ref().is_some_and(bad) {
                return Err(Error::validation("Choose different weekday start and end times"));
            }
            policy.workdays = hours;
            policy.skipped_until = None;
        }
        if changes.until == Some(None) {
            policy.until = None;
            policy.skipped_until = policy.workday_end(now).or(policy.skipped_until);
        } else if changes.minutes.is_some() || changes.until.is_some() {
            let until = match (changes.minutes, changes.until.flatten()) {
                (Some(minutes), _) => iso(now + minutes * MINUTE_MS),
                (None, until) => time::parse_instant(&until.unwrap_or_default(), timezone, "until")?,
            };
            if ms(&until).is_none_or(|until| until <= now) {
                return Err(Error::validation("Choose a future time"));
            }
            policy.until = Some(until);
        }
        files::write_json(&home.join(FILE), &policy)?;
        Ok(policy)
    }
}

impl Engine {
    /// Without a data directory (tests, in-memory runs) nothing is ever quiet.
    pub fn quiet(&self, in_meeting: bool) -> Result<Quiet> {
        let now = self.now_ms();
        let Some(home) = &self.home else {
            return Ok(Quiet { meeting_until: in_meeting.then_some(now + MEETING_HOLD_MS), ..Quiet::default() });
        };
        let policy = Policy::load(home)?;
        let focus = self.focus().state()?.filter(|focus| !focus.paused && focus.remaining_seconds > 0);
        Ok(Quiet {
            privacy: policy.privacy,
            quiet_until: policy.quiet_until(now).as_deref().and_then(ms),
            focus_until: focus.map(|focus| focus.ends_at.unwrap_or(now + focus.remaining_seconds * 1000)),
            meeting_until: (in_meeting && policy.meeting_quiet != Some(false)).then_some(now + MEETING_HOLD_MS),
        })
    }
}

/// With privacy on a notification says only that there is one.
pub fn content(mut payload: Value, privacy: bool) -> Value {
    if privacy {
        payload["title"] = json!("TodoCue");
        payload["body"] = json!("你有一条新提醒。");
        payload["english"] = json!({ "title": "TodoCue", "body": "You have a new reminder." });
        payload.as_object_mut().map(|payload| payload.remove("subtitle"));
    }
    payload
}
