//! Periodic reminders ("stand up every 45 minutes"): a rule, and one current occurrence that is
//! offered to the notch or edge bar first and to the system if nothing there takes it.

use crate::{
    engine::Engine,
    error::{Error, Result},
    ids,
    input::{self, Reader},
    model::related,
    policy,
    time::{self, iso, ms, wall_ms, DAY_MS, MINUTE_MS},
};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

/// After this many unanswered follow-ups a habit reminder stops asking and just stays pending.
const MAX_FOLLOW_UPS: i64 = 3;
const OFFER_MS: i64 = 3_000;
const MODES: &[&str] = &["fixed", "after_completion"];

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Window {
    pub start: String,
    pub end: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Config {
    pub title: String,
    pub interval_minutes: i64,
    pub weekdays: Vec<i64>,
    pub windows: Vec<Window>,
    pub mode: String,
    #[serde(default = "default_follow_up")]
    pub follow_up_minutes: i64,
    pub timezone: String,
    pub enabled: bool,
}
fn default_follow_up() -> i64 {
    10
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stored {
    #[serde(flatten)]
    pub config: Config,
    pub id: String,
    pub version: i64,
    #[serde(default)]
    pub revision: i64,
    pub paused_on: Option<String>,
    pub state_date: String,
    pub next_fire_at: Option<String>,
    pub current_occurrence_id: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Occurrence {
    pub id: String,
    pub rule_id: String,
    pub rule_version: i64,
    pub scheduled_at: String,
    pub fire_at: String,
    pub round: i64,
    pub delivery: String,
    pub result: String,
    pub channel: Option<String>,
    pub offered_at: Option<String>,
    pub claim_token: Option<String>,
    pub claimed_at: Option<String>,
    pub displayed_at: Option<String>,
    pub handled_at: Option<String>,
    pub last_error: Option<String>,
    #[serde(default)]
    pub follow_ups: i64,
    #[serde(default)]
    pub snoozes: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub handled_via: Option<String>,
    pub created_at: String,
    pub updated_at: String,
}

fn at(instant: &str) -> i64 {
    ms(instant).unwrap_or(0)
}
fn minute(clock: &str) -> i64 {
    let (hour, minute) = clock.split_once(':').unwrap_or(("0", "0"));
    hour.parse::<i64>().unwrap_or(0) * 60 + minute.parse::<i64>().unwrap_or(0)
}

impl Occurrence {
    fn pending(&self) -> bool {
        self.result == "pending"
    }
    fn shown(&self) -> bool {
        matches!(self.delivery.as_str(), "displayed" | "submitted")
    }
    /// When an offer or claim that nobody confirmed lapses.
    fn deadline(&self) -> i64 {
        let from = |instant: &Option<String>| instant.as_deref().map_or(0, at);
        match self.delivery.as_str() {
            "offered" => from(&self.offered_at) + OFFER_MS,
            "claimed" => from(&self.claimed_at) + if self.channel.as_deref() == Some("notch") { 10_000 } else { 30_000 },
            _ => i64::MAX,
        }
    }
}

/// A partial rule from input. `None` fields take the default (create) or stay (update).
#[derive(Default, Clone, Debug)]
pub struct Fields {
    title: Option<String>,
    interval_minutes: Option<i64>,
    weekdays: Option<Vec<i64>>,
    windows: Option<Vec<Window>>,
    mode: Option<String>,
    follow_up_minutes: Option<i64>,
    timezone: Option<String>,
    enabled: Option<bool>,
    expected_version: Option<i64>,
}
fn window(value: &Value) -> input::Check<Window> {
    let mut input = Reader::new(value);
    let end = |value: &Value| if value == "24:00" { Ok("24:00".to_string()) } else { input::clock(value).map_err(|_| "Invalid input".into()) };
    let window = Window { start: input.required("start", input::clock), end: input.required("end", end) };
    input.finish().map(|_| window).map_err(|error| {
        error.details.and_then(|details| details[0]["message"].as_str().map(str::to_string)).unwrap_or(error.message)
    })
}
impl Fields {
    pub fn create(value: &Value) -> Result<Self> {
        Self::parse(value, true)
    }
    pub fn update(value: &Value) -> Result<Self> {
        Self::parse(value, false)
    }
    fn parse(value: &Value, create: bool) -> Result<Self> {
        let mut input = Reader::new(value);
        let (title, interval) = if create {
            (Some(input.required("title", input::title)), Some(input.required("intervalMinutes", input::int(1, 1440))))
        } else {
            (input.optional("title", input::title), input.optional("intervalMinutes", input::int(1, 1440)))
        };
        let parsed = Self {
            title,
            interval_minutes: interval,
            weekdays: input.optional("weekdays", input::list(1, 7, input::int(1, 7))),
            windows: input.optional("windows", input::list(1, 24, window)),
            mode: input.optional("mode", input::one_of(MODES)),
            follow_up_minutes: input.optional("followUpMinutes", input::int(0, 120)),
            timezone: input.optional("timezone", input::text(1, usize::MAX)),
            enabled: input.optional("enabled", input::boolean),
            expected_version: if create { None } else { input.optional("expectedVersion", input::any_int) },
        };
        input.finish().map(|_| parsed)
    }
    fn over(self, base: Config) -> Result<Config> {
        let mut config = Config {
            title: self.title.unwrap_or(base.title),
            interval_minutes: self.interval_minutes.unwrap_or(base.interval_minutes),
            weekdays: self.weekdays.unwrap_or(base.weekdays),
            windows: self.windows.unwrap_or(base.windows),
            mode: self.mode.unwrap_or(base.mode),
            follow_up_minutes: self.follow_up_minutes.unwrap_or(base.follow_up_minutes),
            timezone: self.timezone.unwrap_or(base.timezone),
            enabled: self.enabled.unwrap_or(base.enabled),
        };
        let mut problems = Vec::new();
        let mut problem = |path: &str, message: &str| problems.push((path.to_string(), message.to_string()));
        config.weekdays.sort_unstable();
        if config.weekdays.windows(2).any(|pair| pair[0] == pair[1]) {
            problem("weekdays", "生效星期不能重复");
        }
        config.windows.sort_by_key(|window| minute(&window.start));
        for (index, window) in config.windows.iter().enumerate() {
            if minute(&window.start) >= minute(&window.end) {
                problem("windows", "结束时间必须晚于开始时间，不支持跨午夜时段");
            }
            if index > 0 && minute(&window.start) < minute(&config.windows[index - 1].end) {
                problem("windows", "生效时段不能重叠");
            }
        }
        if !config.windows.iter().any(|window| minute(&window.end) - minute(&window.start) > config.interval_minutes) {
            problem("intervalMinutes", "至少一个时段需要长于提醒间隔");
        }
        input::issues(problems)?;
        time::assert_timezone(&config.timezone)?;
        Ok(config)
    }
}

impl Config {
    fn defaults(timezone: &str) -> Self {
        Self {
            title: String::new(),
            interval_minutes: 30,
            weekdays: (1..=7).collect(),
            windows: vec![Window { start: "09:00".into(), end: "18:00".into() }],
            mode: "after_completion".into(),
            follow_up_minutes: default_follow_up(),
            timezone: timezone.into(),
            enabled: true,
        }
    }
    fn habit(&self) -> bool {
        self.mode == "after_completion"
    }
    fn on_day(&self, date: &str) -> bool {
        self.weekdays.contains(&time::weekday(date))
    }
    pub fn active_at(&self, at_ms: i64) -> bool {
        let now = time::minute_of(at_ms, &self.timezone);
        self.on_day(&time::local_date(at_ms, &self.timezone))
            && self.windows.iter().any(|window| now >= minute(&window.start) && now < minute(&window.end))
    }
    /// The active stretches of a day in real time, cut where a clock change cuts them.
    fn segments(&self, date: &str) -> Vec<(i64, i64)> {
        let zone = &self.timezone;
        let (Some(start), Some(end)) = (wall_ms(date, 0, zone).or_else(|| time::local_to_ms(date, "00:00", zone).ok()), wall_ms(date, 1440, zone))
        else {
            return Vec::new();
        };
        if end - start == DAY_MS {
            return self
                .windows
                .iter()
                .filter_map(|w| Some((wall_ms(date, minute(&w.start), zone)?, wall_ms(date, minute(&w.end), zone)?)))
                .collect();
        }
        let mut segments: Vec<(i64, i64)> = Vec::new();
        for window in &self.windows {
            let (from, to) = (minute(&window.start), minute(&window.end));
            let mut running = false;
            for at in (start..end).step_by(MINUTE_MS as usize) {
                let inside = (from..to).contains(&time::minute_of(at, zone));
                match (inside, running, segments.last_mut()) {
                    (true, true, Some(last)) => last.1 = at + MINUTE_MS,
                    (true, ..) => segments.push((at, at + MINUTE_MS)),
                    _ => {}
                }
                running = inside;
            }
        }
        segments.sort_unstable();
        segments
    }
    /// Preview, creation, edits, completion and the scheduler all use this one calculation.
    pub fn next_after(&self, now: i64) -> Result<i64> {
        let today = time::local_date(now, &self.timezone);
        let interval = self.interval_minutes;
        for day in 0..15 {
            let date = time::add_days(&today, day);
            if !self.on_day(&date) {
                continue;
            }
            let next = if self.habit() {
                self.segments(&date)
                    .into_iter()
                    .filter_map(|(start, end)| Some(now.max(start) + interval * MINUTE_MS).filter(|at| *at < end))
                    .min()
            } else {
                self.windows
                    .iter()
                    .flat_map(|w| (minute(&w.start) + interval..minute(&w.end)).step_by(interval as usize))
                    .filter_map(|minute| wall_ms(&date, minute, &self.timezone))
                    .find(|at| *at > now)
            };
            if let Some(next) = next {
                return Ok(next);
            }
        }
        Err(Error::validation("接下来两周没有可用的提醒时间，请调整时段或间隔"))
    }
    pub fn summary(&self) -> String {
        const NAMES: [&str; 8] = ["", "一", "二", "三", "四", "五", "六", "日"];
        let names: Vec<_> = self.weekdays.iter().map(|day| NAMES[*day as usize]).collect();
        let days = if names.len() == 7 { "每天".to_string() } else { format!("每周{}", names.join("、")) };
        let windows: Vec<_> = self.windows.iter().map(|w| format!("{}–{}", w.start, w.end)).collect();
        let habit = match (self.habit(), self.follow_up_minutes) {
            (false, _) => String::new(),
            (true, 0) => "（完成后重新计时）".into(),
            (true, minutes) => format!("（完成后重新计时，没响应 {minutes} 分钟后再提醒）"),
        };
        format!("{days} · {} · 每 {} 分钟{habit}", windows.join("、"), self.interval_minutes)
    }
    fn english_summary(&self) -> String {
        const NAMES: [&str; 8] = ["", "Mon", "Tue", "Wed", "Thu", "Fri", "Sat", "Sun"];
        let names: Vec<_> = self.weekdays.iter().map(|day| NAMES[*day as usize]).collect();
        let days = if names.len() == 7 { "Daily".to_string() } else { names.join(", ") };
        let windows: Vec<_> = self.windows.iter().map(|w| format!("{}–{}", w.start, w.end)).collect();
        let habit = match (self.habit(), self.follow_up_minutes) {
            (false, _) => String::new(),
            (true, 0) => " (restarts on completion)".into(),
            (true, minutes) => format!(" (restarts on completion; asks again after {minutes} min if unanswered)"),
        };
        format!("{days} · {} · Every {} min{habit}", windows.join(", "), self.interval_minutes)
    }
}

impl Stored {
    /// After a restore: check the rule and plan it afresh.
    pub(crate) fn start_over(&mut self, now: i64, version: i64) -> Result<()> {
        self.config = Fields::default().over(self.config.clone())?;
        self.current_occurrence_id = None;
        self.state_date = self.today(now);
        self.next_fire_at =
            if self.config.enabled && !self.paused_today(now) { Some(iso(self.config.next_after(now)?)) } else { None };
        self.version = version;
        self.revision = version;
        self.updated_at = iso(now);
        Ok(())
    }
    fn today(&self, now: i64) -> String {
        time::local_date(now, &self.config.timezone)
    }
    /// The local day changed onto an active one: yesterday's occurrence no longer counts.
    fn new_active_day(&self, now: i64) -> bool {
        let today = self.today(now);
        self.state_date != today && self.config.on_day(&today)
    }
    fn paused_today(&self, now: i64) -> bool {
        self.paused_on.as_deref() == Some(&self.today(now))
    }
    /// When an ignored habit cue asks again.
    fn follow_up_at(&self, occurrence: &Occurrence) -> Option<i64> {
        (self.config.habit()
            && self.config.follow_up_minutes > 0
            && occurrence.pending()
            && occurrence.shown()
            && occurrence.follow_ups < MAX_FOLLOW_UPS)
            .then(|| at(&occurrence.fire_at) + self.config.follow_up_minutes * MINUTE_MS)
    }
    /// Offer the same occurrence again as its next round (snooze and follow-up).
    fn rearm(&mut self, occurrence: &mut Occurrence, when: i64) {
        occurrence.fire_at = iso(when);
        occurrence.round += 1;
        occurrence.delivery = "scheduled".into();
        occurrence.channel = None;
        occurrence.claim_token = None;
        occurrence.offered_at = None;
        occurrence.claimed_at = None;
        occurrence.displayed_at = None;
        self.next_fire_at = Some(occurrence.fire_at.clone());
    }
}

/// A cue to hand to the system, claimed for it by `tick`.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Delivery {
    pub rule_id: String,
    pub occurrence_id: String,
    pub round: i64,
}

fn gone() -> Error {
    Error::invalid_state("这条提醒已经失效")
}

pub struct Periodic<'e>(&'e Engine);
impl Engine {
    pub fn periodic(&self) -> Periodic<'_> {
        Periodic(self)
    }
}

impl Periodic<'_> {
    fn now(&self) -> i64 {
        self.0.now_ms()
    }
    fn stamp(&self) -> Option<String> {
        Some(self.0.now())
    }
    fn changed(&self, rule: &Stored) {
        self.0.queue("periodic.updated", Some(&rule.id), None);
    }
    fn next(&self, rule: &Stored) -> Result<Option<String>> {
        Ok(Some(iso(rule.config.next_after(self.now())?)))
    }
    fn rule(&self, id: &str) -> Result<Stored> {
        let text: String = self
            .0
            .one("SELECT data FROM periodic_reminders WHERE id = ?", [id], |row| row.get(0))?
            .ok_or_else(|| Error::not_found("periodic reminder", id))?;
        Ok(serde_json::from_str(&text)?)
    }
    fn rules(&self) -> Result<Vec<Stored>> {
        let rows: Vec<String> = self.0.all("SELECT data FROM periodic_reminders ORDER BY id", [], |row| row.get(0))?;
        rows.iter().map(|text| Ok(serde_json::from_str(text)?)).collect()
    }
    fn save(&self, rule: &mut Stored) -> Result<()> {
        rule.revision += 1;
        rule.updated_at = self.0.now();
        self.0.run(
            "INSERT INTO periodic_reminders(id, data) VALUES (?, ?) ON CONFLICT(id) DO UPDATE SET data = excluded.data",
            [&rule.id, &serde_json::to_string(rule)?],
        )?;
        Ok(())
    }
    pub fn occurrence(&self, id: &str) -> Result<Occurrence> {
        let text: String = self
            .0
            .one("SELECT data FROM periodic_occurrences WHERE id = ?", [id], |row| row.get(0))?
            .ok_or_else(|| Error::not_found("periodic occurrence", id))?;
        Ok(serde_json::from_str(&text)?)
    }
    fn save_occurrence(&self, occurrence: &mut Occurrence) -> Result<()> {
        occurrence.updated_at = self.0.now();
        self.0.run(
            "INSERT INTO periodic_occurrences(id, rule_id, rule_version, scheduled_at, data) VALUES (?, ?, ?, ?, ?)
      ON CONFLICT(id) DO UPDATE SET data = excluded.data",
            params![
                occurrence.id,
                occurrence.rule_id,
                occurrence.rule_version,
                occurrence.scheduled_at,
                serde_json::to_string(occurrence)?
            ],
        )?;
        Ok(())
    }
    fn current_of(&self, rule: &Stored) -> Result<Option<Occurrence>> {
        rule.current_occurrence_id.as_deref().map(|id| self.occurrence(id)).transpose()
    }
    fn expand(&self, rule: &Stored) -> Result<Value> {
        let current = self.current_of(rule)?;
        let state = if !rule.config.enabled {
            "paused"
        } else if rule.paused_today(self.now()) {
            "paused_today"
        } else if rule.config.habit()
            && rule.next_fire_at.is_none()
            && current.as_ref().is_some_and(|o| o.pending() && (o.shown() || matches!(o.delivery.as_str(), "claimed" | "offered")))
        {
            "waiting"
        } else {
            "scheduled"
        };
        let mut value = json!(rule);
        value["summary"] = json!(rule.config.summary());
        value["currentOccurrence"] = json!(current);
        value["state"] = json!(state);
        Ok(value)
    }
    /// Stop asking about the current occurrence.
    fn expire(&self, rule: &mut Stored, cancelled: bool) -> Result<()> {
        if let Some(mut occurrence) = self.current_of(rule)?.filter(Occurrence::pending) {
            occurrence.result = if cancelled { "cancelled" } else { "expired" }.into();
            if cancelled && !matches!(occurrence.delivery.as_str(), "failed" | "missed" | "cancelled") {
                occurrence.delivery = "cancelled".into();
            }
            self.save_occurrence(&mut occurrence)?;
        }
        rule.current_occurrence_id = None;
        Ok(())
    }
    /// Undelivered: over, but still shown for diagnosis until the next one replaces it.
    fn fail(&self, rule: &mut Stored, occurrence: &mut Occurrence, delivery: &str) -> Result<()> {
        occurrence.delivery = delivery.into();
        occurrence.result = "expired".into();
        self.save_occurrence(occurrence)?;
        rule.current_occurrence_id = Some(occurrence.id.clone());
        rule.next_fire_at = self.next(rule)?;
        self.save(rule)
    }

    // ---- API -----------------------------------------------------------------------------------

    pub fn get(&self, id: &str) -> Result<Value> {
        self.expand(&self.rule(id)?)
    }
    pub fn list(&self, query: Option<&str>) -> Result<Vec<Value>> {
        let query = query.unwrap_or_default().to_lowercase();
        self.rules()?.iter().filter(|rule| rule.config.title.to_lowercase().contains(&query)).map(|rule| self.expand(rule)).collect()
    }
    pub fn history(&self, id: &str) -> Result<Vec<Occurrence>> {
        self.rule(id)?;
        let rows: Vec<String> = self.0.all(
            "SELECT data FROM periodic_occurrences WHERE rule_id = ? ORDER BY scheduled_at DESC LIMIT 200",
            [id],
            |row| row.get(0),
        )?;
        rows.iter().map(|text| Ok(serde_json::from_str(text)?)).collect()
    }
    fn plan(&self, input: &Value) -> Result<(Config, Option<String>)> {
        let config = Fields::create(input)?.over(Config::defaults(&self.0.timezone))?;
        let next = if config.enabled { Some(iso(config.next_after(self.now())?)) } else { None };
        Ok((config, next))
    }
    pub fn preview(&self, input: &Value) -> Result<Value> {
        let (config, next) = self.plan(input)?;
        Ok(json!({ "config": config, "summary": config.summary(), "nextFireAt": next }))
    }
    pub fn create(&self, input: &Value) -> Result<Value> {
        let (config, next) = self.plan(input)?;
        self.0.tx(|| {
            let now = self.0.now();
            let mut rule = Stored {
                id: format!("p_{}", ids::uuid()),
                version: 1,
                revision: 0,
                paused_on: None,
                state_date: time::local_date(self.now(), &config.timezone),
                next_fire_at: next,
                current_occurrence_id: None,
                created_at: now.clone(),
                updated_at: now,
                config,
            };
            self.save(&mut rule)?;
            self.0.queue("periodic.created", Some(&rule.id), None);
            self.expand(&rule)
        })
    }
    pub fn update(&self, id: &str, input: &Value) -> Result<Value> {
        let patch = Fields::update(input)?;
        self.0.tx(|| {
            let mut rule = self.rule(id)?;
            Engine::check_version(id, rule.version, patch.expected_version)?;
            let config = patch.over(rule.config.clone())?;
            self.expire(&mut rule, true)?;
            rule.config = config;
            rule.version += 1;
            self.replan(&mut rule)?;
            self.save(&mut rule)?;
            self.changed(&rule);
            self.expand(&rule)
        })
    }
    /// Start today over from now, unless the rule is off or paused today.
    fn replan(&self, rule: &mut Stored) -> Result<()> {
        rule.state_date = rule.today(self.now());
        rule.next_fire_at =
            if rule.config.enabled && !rule.paused_today(self.now()) { self.next(rule)? } else { None };
        Ok(())
    }

    pub fn action(&self, id: &str, value: &Value) -> Result<Value> {
        const ACTIONS: &[&str] = &["pause", "resume", "pause_today", "complete", "snooze", "delete"];
        let mut input = Reader::new(value);
        let action = input.required("action", input::one_of(ACTIONS));
        let expected = input.optional("expectedVersion", input::any_int);
        let occurrence_id = input.optional("occurrenceId", input::string);
        let round = input.optional("round", input::any_int);
        let minutes = input.optional("minutes", input::int(1, 1440)).unwrap_or(10);
        input.finish()?;
        self.0.tx(|| {
            let now = self.now();
            let mut rule = self.rule(id)?;
            Engine::check_version(id, rule.version, expected)?;
            match action.as_str() {
                "delete" => {
                    self.0.run("DELETE FROM periodic_reminders WHERE id = ?", [id])?;
                    self.changed(&rule);
                    return Ok(json!({ "deleted": true, "id": id }));
                }
                "complete" | "snooze" => {
                    let occurrence_id = occurrence_id
                        .clone()
                        .or_else(|| rule.current_occurrence_id.clone())
                        .ok_or_else(|| Error::invalid_state("没有可处理的本次提醒"))?;
                    let mut occurrence = self.occurrence(&occurrence_id)?;
                    if occurrence.rule_id != id || occurrence.rule_version != rule.version {
                        return Err(gone());
                    }
                    if occurrence.result == "completed" && action == "complete" {
                        return self.expand(&rule);
                    }
                    if rule.current_occurrence_id.as_ref() != Some(&occurrence_id)
                        || !occurrence.pending()
                        || !rule.config.enabled
                        || rule.new_active_day(now)
                        || rule.paused_today(now)
                        || round.is_some_and(|round| round != occurrence.round)
                    {
                        return Err(gone());
                    }
                    if !occurrence.shown() && occurrence.delivery != "claimed" {
                        return Err(Error::invalid_state("本次提醒尚未送达"));
                    }
                    if action == "complete" {
                        occurrence.result = "completed".into();
                        occurrence.handled_at = self.stamp();
                        rule.current_occurrence_id = None;
                        // Completing a snoozed fixed occurrence goes back to its original grid.
                        rule.next_fire_at = self.next(&rule)?;
                    } else {
                        self.snooze(&mut rule, &mut occurrence, now + minutes * MINUTE_MS)?;
                    }
                    self.save_occurrence(&mut occurrence)?;
                }
                _ => {
                    self.expire(&mut rule, true)?;
                    rule.version += 1;
                    match action.as_str() {
                        "pause" => rule.config.enabled = false,
                        "resume" => {
                            rule.config.enabled = true;
                            rule.paused_on = None;
                        }
                        _ => rule.paused_on = Some(rule.today(now)),
                    }
                    self.replan(&mut rule)?;
                }
            }
            self.save(&mut rule)?;
            self.changed(&rule);
            self.expand(&rule)
        })
    }
    fn snooze(&self, rule: &mut Stored, occurrence: &mut Occurrence, until: i64) -> Result<()> {
        let zone = &rule.config.timezone;
        let same_day = time::local_date(until, zone) == time::local_date(at(&occurrence.scheduled_at), zone);
        let fixed = !rule.config.habit();
        if !rule.config.active_at(until) || !same_day {
            if fixed {
                occurrence.result = "expired".into();
                rule.current_occurrence_id = None;
                rule.next_fire_at = self.next(rule)?;
            } else {
                rule.next_fire_at = None;
            }
        } else if fixed && rule.next_fire_at.as_deref().is_some_and(|next| at(next) <= until) {
            occurrence.result = "expired".into();
            rule.current_occurrence_id = None;
        } else {
            // Snoozing is an answer: the count of unanswered follow-ups starts over.
            rule.rearm(occurrence, until);
            occurrence.follow_ups = 0;
            occurrence.snoozes += 1;
        }
        Ok(())
    }

    /// An absence from the computer is the break a habit cue asks for: close it and start over.
    pub fn away(&self, value: &Value) -> Result<Value> {
        let mut input = Reader::new(value);
        input.required("minutes", input::int(3, 1440));
        input.finish()?;
        self.0.tx(|| {
            let now = self.now();
            let mut reset = Vec::new();
            for mut rule in self.rules()? {
                if !rule.config.habit()
                    || !rule.config.enabled
                    || rule.paused_today(now)
                    || rule.new_active_day(now)
                    || !rule.config.active_at(now)
                {
                    continue;
                }
                if let Some(mut occurrence) = self.current_of(&rule)?.filter(Occurrence::pending) {
                    occurrence.result = "completed".into();
                    occurrence.handled_at = self.stamp();
                    occurrence.handled_via = Some("away".into());
                    self.save_occurrence(&mut occurrence)?;
                }
                rule.current_occurrence_id = None;
                rule.next_fire_at = self.next(&rule)?;
                self.save(&mut rule)?;
                self.changed(&rule);
                reset.push(rule.id);
            }
            Ok(json!({ "reset": reset }))
        })
    }

    // ---- delivery ------------------------------------------------------------------------------

    fn live(&self, id: &str, occurrence_id: &str, round: i64) -> Result<(Stored, Occurrence)> {
        let (rule, occurrence) = (self.rule(id)?, self.occurrence(occurrence_id)?);
        let now = self.now();
        let live = rule.current_occurrence_id.as_deref() == Some(occurrence_id)
            && occurrence.rule_id == id
            && occurrence.rule_version == rule.version
            && occurrence.round == round
            && occurrence.pending()
            && rule.config.enabled
            && !rule.new_active_day(now)
            && !rule.paused_today(now);
        live.then_some((rule, occurrence)).ok_or_else(gone)
    }
    /// The notch or edge bar takes the offer, before the system does.
    pub fn claim(&self, id: &str, occurrence_id: &str, round: i64, token: &str) -> Result<Value> {
        self.0.tx(|| {
            let (mut rule, mut occurrence) = self.live(id, occurrence_id, round)?;
            let quiet = self.0.quiet(false)?;
            if quiet.busy() || quiet.privacy {
                return Err(Error::invalid_state("本次提醒已静默"));
            }
            if occurrence.delivery == "claimed"
                && occurrence.channel.as_deref() == Some("notch")
                && occurrence.claim_token.as_deref() == Some(token)
            {
                return self.expand(&rule);
            }
            let now = self.now();
            if occurrence.delivery != "offered" || now >= occurrence.deadline() || !rule.config.active_at(now) {
                return Err(Error::invalid_state("本次投递已由其他通道处理"));
            }
            occurrence.delivery = "claimed".into();
            occurrence.channel = Some("notch".into());
            occurrence.claim_token = Some(token.into());
            occurrence.claimed_at = self.stamp();
            self.save_occurrence(&mut occurrence)?;
            self.save(&mut rule)?;
            self.changed(&rule);
            self.expand(&rule)
        })
    }
    /// Whoever claimed it reports whether it was really shown.
    pub fn receipt(&self, id: &str, occurrence_id: &str, round: i64, token: &str, displayed: bool) -> Result<Value> {
        self.0.tx(|| {
            let (mut rule, mut occurrence) = self.live(id, occurrence_id, round)?;
            if occurrence.channel.as_deref() != Some("notch") || occurrence.claim_token.as_deref() != Some(token) {
                return Err(Error::invalid_state("投递凭证不匹配"));
            }
            if occurrence.delivery == "displayed" {
                return self.expand(&rule);
            }
            if occurrence.delivery != "claimed" {
                return Err(Error::invalid_state("投递已结束"));
            }
            if displayed {
                occurrence.delivery = "displayed".into();
                occurrence.displayed_at = self.stamp();
                occurrence.last_error = None;
                self.save_occurrence(&mut occurrence)?;
                self.save(&mut rule)?;
            } else {
                occurrence.last_error = Some("App could not display the claimed cue".into());
                self.fail(&mut rule, &mut occurrence, "failed")?;
            }
            self.changed(&rule);
            self.expand(&rule)
        })
    }

    /// When `tick` next has something to do; `None` with no active rule.
    pub fn wake_at(&self) -> Result<Option<i64>> {
        let now = self.now();
        let mut next: Option<i64> = None;
        for rule in self.rules()?.into_iter().filter(|rule| rule.config.enabled) {
            let zone = &rule.config.timezone;
            let today = rule.today(now);
            if rule.new_active_day(now) {
                return Ok(Some(now));
            }
            let mut sooner = |at: i64| next = Some(next.map_or(at, |next| next.min(at)));
            sooner(time::local_to_ms(&time::add_days(&today, 1), "00:00", zone)?);
            if rule.paused_today(now) {
                continue;
            }
            match (&rule.next_fire_at, &rule.current_occurrence_id) {
                (Some(fire), _) => sooner(at(fire)),
                (None, None) => return Ok(Some(now)),
                _ => {}
            }
            let Some(occurrence) = self.current_of(&rule)?.filter(Occurrence::pending) else { continue };
            sooner(occurrence.deadline());
            let Some(follow_up) = rule.follow_up_at(&occurrence).map(|at| at.max(now)) else { continue };
            if !rule.config.on_day(&today) {
                continue;
            }
            if rule.config.active_at(follow_up) {
                sooner(follow_up);
            } else if let Some((start, _)) = rule.config.segments(&today).into_iter().find(|(start, _)| *start > follow_up) {
                sooner(start);
            }
        }
        Ok(next)
    }

    /// Advance every rule and return what the system should show now. `catch_up`: the first pass
    /// after a start or wake, when nothing stale may be announced; `wake_since` keeps offers made
    /// after that moment.
    pub fn tick(&self, catch_up: bool, wake_since: Option<i64>) -> Result<Vec<Delivery>> {
        let quiet = self.0.quiet(false)?;
        self.0.tx(|| {
            let mut deliveries = Vec::new();
            for rule in self.rules()?.into_iter().filter(|rule| rule.config.enabled) {
                deliveries.extend(self.step(rule, &quiet, catch_up, wake_since)?);
            }
            let today = self.0.today();
            if *self.0.cleaned_on.borrow() != today {
                self.0.run(
                    "DELETE FROM periodic_occurrences WHERE json_extract(data, '$.result') != 'pending'
              AND json_extract(data, '$.updatedAt') < ? AND id NOT IN
                (SELECT json_extract(data, '$.currentOccurrenceId') FROM periodic_reminders WHERE json_extract(data, '$.currentOccurrenceId') IS NOT NULL)",
                    [iso(self.now() - 30 * DAY_MS)],
                )?;
                self.0.cleaned_on.replace(today);
            }
            Ok(deliveries)
        })
    }
    fn step(&self, mut rule: Stored, quiet: &policy::Quiet, catch_up: bool, wake_since: Option<i64>) -> Result<Option<Delivery>> {
        let now = self.now();
        let due = |rule: &Stored| rule.next_fire_at.as_deref().is_some_and(|next| at(next) <= now);
        if rule.new_active_day(now) {
            let today = rule.today(now);
            let snoozed_before = self.current_of(&rule)?.is_some_and(|occurrence| {
                occurrence.delivery == "scheduled"
                    && occurrence.round > 1
                    && time::local_date(at(&occurrence.scheduled_at), &rule.config.timezone) != today
            });
            self.expire(&mut rule, false)?;
            rule.state_date = today;
            // An ordinary midnight keeps today's first slot, already planned yesterday.
            if snoozed_before || rule.next_fire_at.is_none() || due(&rule) {
                rule.next_fire_at = self.next(&rule)?;
            }
            self.save(&mut rule)?;
            self.changed(&rule);
        }
        if rule.paused_today(now) {
            return Ok(None);
        }
        if rule.next_fire_at.is_none() && rule.current_occurrence_id.is_none() {
            rule.next_fire_at = self.next(&rule)?;
            self.save(&mut rule)?;
            self.changed(&rule);
        }
        let mut current = self.current_of(&rule)?;
        if let Some(fire) = rule.next_fire_at.clone().filter(|_| due(&rule)) {
            let mut occurrence = match current.filter(|o| o.delivery == "scheduled" && o.fire_at == fire) {
                Some(occurrence) => occurrence,
                None => {
                    self.expire(&mut rule, false)?;
                    let fresh = self.occurrence_at(&rule, &fire);
                    rule.current_occurrence_id = Some(fresh.id.clone());
                    fresh
                }
            };
            if quiet.busy() || catch_up || now - at(&fire) >= 2 * MINUTE_MS || !rule.config.active_at(now) {
                occurrence.delivery = "missed".into();
                occurrence.result = "expired".into();
                self.save_occurrence(&mut occurrence)?;
                rule.current_occurrence_id = None;
                rule.next_fire_at = self.next(&rule)?;
            } else {
                occurrence.delivery = "offered".into();
                occurrence.offered_at = self.stamp();
                self.save_occurrence(&mut occurrence)?;
                rule.next_fire_at = if rule.config.habit() { None } else { self.next(&rule)? };
                if !quiet.privacy {
                    let round = occurrence.round.to_string();
                    self.0.queue("periodic.fired", Some(&rule.id), related(&[("occurrenceId", &occurrence.id), ("round", &round)]));
                }
            }
            self.save(&mut rule)?;
            self.changed(&rule);
            current = Some(occurrence);
        }
        let Some(mut occurrence) = current.filter(Occurrence::pending) else { return Ok(None) };
        let follow_up = rule.follow_up_at(&occurrence).is_some_and(|at| now >= at);
        let lapsed = catch_up || now >= occurrence.deadline();
        let active = rule.config.active_at(now);
        let delivery = occurrence.delivery.clone();
        if quiet.busy() && (delivery == "offered" || follow_up) {
            self.fail(&mut rule, &mut occurrence, "missed")?;
            self.changed(&rule);
            return Ok(None);
        }
        let offered = occurrence.offered_at.as_deref().map(at);
        if matches!(delivery.as_str(), "offered" | "claimed")
            && now < occurrence.deadline()
            && wake_since.zip(offered).is_some_and(|(wake, offered)| offered > wake)
        {
            return Ok(None);
        }
        match delivery.as_str() {
            "claimed" if lapsed => {
                occurrence.last_error = Some("Claimed delivery interrupted before receipt".into());
                self.fail(&mut rule, &mut occurrence, "failed")?;
                self.changed(&rule);
            }
            "offered" if lapsed && (catch_up || !active) => {
                self.fail(&mut rule, &mut occurrence, "missed")?;
                self.changed(&rule);
            }
            "offered" if lapsed => {
                occurrence.delivery = "claimed".into();
                occurrence.channel = Some("system".into());
                occurrence.claimed_at = self.stamp();
                self.save_occurrence(&mut occurrence)?;
                self.save(&mut rule)?;
                self.changed(&rule);
                return Ok(Some(Delivery { rule_id: rule.id, occurrence_id: occurrence.id, round: occurrence.round }));
            }
            // The machine being off is not the person ignoring the cue: the wait starts over.
            _ if catch_up => {
                if rule.config.habit() && occurrence.shown() {
                    occurrence.fire_at = self.0.now();
                    self.save_occurrence(&mut occurrence)?;
                }
            }
            _ if follow_up && active => {
                rule.rearm(&mut occurrence, now);
                occurrence.follow_ups += 1;
                self.save_occurrence(&mut occurrence)?;
                self.save(&mut rule)?;
                self.changed(&rule);
            }
            _ => {}
        }
        Ok(None)
    }
    fn occurrence_at(&self, rule: &Stored, fire: &str) -> Occurrence {
        let now = self.0.now();
        Occurrence {
            id: format!("po_{}", ids::uuid()),
            rule_id: rule.id.clone(),
            rule_version: rule.version,
            scheduled_at: fire.into(),
            fire_at: fire.into(),
            round: 1,
            delivery: "scheduled".into(),
            result: "pending".into(),
            channel: None,
            offered_at: None,
            claim_token: None,
            claimed_at: None,
            displayed_at: None,
            handled_at: None,
            last_error: None,
            follow_ups: 0,
            snoozes: 0,
            handled_via: None,
            created_at: now.clone(),
            updated_at: now,
        }
    }

    fn for_system(&self, delivery: &Delivery) -> Result<Option<(Stored, Occurrence)>> {
        Ok(self
            .live(&delivery.rule_id, &delivery.occurrence_id, delivery.round)
            .ok()
            .filter(|(_, o)| o.delivery == "claimed" && o.channel.as_deref() == Some("system")))
    }
    /// The notification for a delivery, checked again right before sending: an earlier one may have
    /// taken long enough for this one to be answered, silenced or out of hours.
    pub fn notification(&self, delivery: &Delivery) -> Result<Option<Value>> {
        let Some((mut rule, mut occurrence)) = self.for_system(delivery)? else { return Ok(None) };
        let quiet = self.0.quiet(false)?;
        if quiet.busy() || !rule.config.active_at(self.now()) {
            self.0.tx(|| {
                self.fail(&mut rule, &mut occurrence, "missed")?;
                self.changed(&rule);
                Ok(())
            })?;
            return Ok(None);
        }
        let payload = json!({
            "id": format!("periodic:{}", rule.id), "title": rule.config.title, "body": rule.config.summary(),
            "english": { "body": rule.config.english_summary() }, "periodicId": rule.id,
            "occurrenceId": occurrence.id, "round": occurrence.round, "sound": false, "thread": "todocue.periodic",
        });
        Ok(Some(policy::content(payload, quiet.privacy)))
    }
    /// What the system said: the channel it went out on, or why it did not.
    pub fn delivered(&self, delivery: &Delivery, outcome: std::result::Result<&str, &str>) -> Result<()> {
        self.0.tx(|| {
            let Some((mut rule, mut occurrence)) = self.for_system(delivery)? else { return Ok(()) };
            match outcome {
                Ok(channel) => {
                    occurrence.delivery = "submitted".into();
                    occurrence.channel = Some(channel.into());
                    occurrence.last_error = None;
                    self.save_occurrence(&mut occurrence)?;
                    self.save(&mut rule)?;
                }
                Err(error) => {
                    occurrence.last_error = Some(error.into());
                    self.fail(&mut rule, &mut occurrence, "failed")?;
                }
            }
            self.changed(&rule);
            Ok(())
        })
    }
}

