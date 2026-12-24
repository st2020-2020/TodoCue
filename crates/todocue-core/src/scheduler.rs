//! Decides which reminders go out, when, and what they say. It never waits and never sends: the
//! host asks `plan` when to come back, runs a pass with `begin`, sends what `prepare` returns and
//! reports each result to `settle`. All state that matters is in the database, so a restart neither
//! loses nor repeats a reminder.

use crate::{
    engine::Engine,
    error::Result,
    model::{Reminder, Task},
    periodic::Delivery,
    policy::{self, Policy, Quiet},
    reminders::FailureOptions,
    time::{self, iso, ms, DAY_MS, MINUTE_MS},
};
use rusqlite::params;
use serde_json::{json, Value};
use std::collections::HashSet;

const PREVIEW_MS: i64 = 10 * MINUTE_MS;
const FOLLOW_UP_MS: i64 = 5 * MINUTE_MS;
const MAX_FOLLOW_UPS: i64 = 2;

#[derive(Clone, Debug)]
pub struct Options {
    /// A reminder older than this when it goes out counts as missed.
    pub missed_grace_ms: i64,
    /// A longer gap between looks at the clock means the machine slept.
    pub sleep_gap_ms: i64,
    /// Wait after the nth failed delivery; the last one repeats.
    pub retry_delays_ms: Vec<i64>,
    pub give_up_after_ms: i64,
    pub requeue_window_ms: i64,
}
impl Default for Options {
    fn default() -> Self {
        Self {
            missed_grace_ms: 120_000,
            sleep_gap_ms: 30_000,
            retry_delays_ms: vec![30_000, 120_000, 300_000, 900_000],
            give_up_after_ms: DAY_MS,
            requeue_window_ms: DAY_MS,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Preview,
    Due,
    Missed,
    Deferred,
    FollowUp,
}
impl Stage {
    pub fn name(self) -> &'static str {
        match self {
            Stage::Preview => "preview",
            Stage::Due => "due",
            Stage::Missed => "missed",
            Stage::Deferred => "deferred",
            Stage::FollowUp => "followUp",
        }
    }
    /// The reminder itself, rather than something extra around it.
    fn primary(self) -> bool {
        !matches!(self, Stage::Preview | Stage::FollowUp)
    }
    fn late(self) -> bool {
        matches!(self, Stage::Missed | Stage::Deferred)
    }
}

#[derive(Clone, Debug)]
struct Item {
    reminder: Reminder,
    /// Follow-ups already sent, and the task version this one was armed for.
    round: i64,
    version: Option<i64>,
}
/// Reminders that go out as one notification.
#[derive(Clone, Debug)]
pub struct Group {
    pub stage: Stage,
    items: Vec<Item>,
}
#[derive(Clone, Debug)]
pub struct Ready {
    pub payload: Value,
    pub stage: Stage,
    items: Vec<(Reminder, Task, i64)>,
}
/// A reminder on its way out, for whoever passes it on (the phone).
pub struct Reminded {
    pub urgent: bool,
    /// One per reminder and time: the same again means a retry.
    pub keys: Vec<String>,
    /// Task and reminder time.
    pub tasks: Vec<(String, String)>,
}
impl Ready {
    /// Nothing for the extra notice before or after a reminder.
    pub fn reminded(&self) -> Option<Reminded> {
        self.stage.primary().then(|| Reminded {
            urgent: self.items.iter().any(|(_, task, _)| task.priority == "high"),
            keys: self.items.iter().map(|(reminder, ..)| format!("{}@{}", reminder.id, reminder.fire_at)).collect(),
            tasks: self.items.iter().map(|(reminder, task, _)| (task.id.clone(), reminder.fire_at.clone())).collect(),
        })
    }
}
#[derive(Default)]
pub struct Pass {
    pub periodic: Vec<Delivery>,
    pub groups: Vec<Group>,
}
/// Extra notifications around a reminder: ten minutes before, or again after no answer.
struct Extra {
    item: Item,
    at: i64,
    stage: Stage,
}

/// Until when a task of this priority is held back. Urgent ones get through focus and meetings.
fn held_until(quiet: &Quiet, priority: &str) -> i64 {
    let ordinary = quiet.focus_until.max(quiet.meeting_until).filter(|_| priority != "high");
    quiet.quiet_until.max(ordinary).unwrap_or(0)
}

#[derive(Default)]
struct Mark {
    previewed: bool,
    deferred: bool,
    follow_up: Option<(i64, i64, i64)>,
}

pub struct Scheduler {
    pub options: Options,
    last_date: String,
    observed: Option<i64>,
    quiet_change: Option<i64>,
    pub last_started: Option<i64>,
    /// What happened, for the runtime log; the host drains it.
    pub log: Vec<String>,
}

impl Scheduler {
    pub fn new(engine: &Engine, options: Options) -> Self {
        Self { options, last_date: engine.today(), observed: None, quiet_change: None, last_started: None, log: Vec::new() }
    }
    pub fn start(&mut self, engine: &Engine) -> Result<()> {
        engine.ensure_series()?;
        self.requeue(engine, "startup")?;
        self.maintain(engine);
        Ok(())
    }
    /// The clock went back, or jumped further than a pause between two looks explains.
    pub fn jumped(&self, now: i64) -> bool {
        self.observed.is_some_and(|seen| now < seen || now - seen > self.options.sleep_gap_ms)
    }
    pub fn observe(&mut self, now: i64) {
        self.observed = Some(now);
    }

    /// When the next pass is due; not before now.
    pub fn plan(&mut self, engine: &Engine, in_meeting: bool) -> Result<i64> {
        let now = engine.now_ms();
        let midnight = ms(&time::end_of_day(&self.last_date, &engine.timezone)?);
        let next = [self.task_wake(engine, in_meeting)?, engine.periodic().wake_at()?, midnight].into_iter().flatten().min();
        if self.jumped(now) {
            return Ok(now);
        }
        self.observed = Some(now);
        Ok(next.map_or(now, |next| next.max(now)))
    }
    fn task_wake(&mut self, engine: &Engine, in_meeting: bool) -> Result<Option<i64>> {
        let now = engine.now_ms();
        let quiet = engine.quiet(in_meeting)?;
        self.quiet_change = match (quiet.quiet_until, &engine.home) {
            (Some(until), _) => Some(until),
            (None, Some(home)) => Policy::load(home)?.next_workday_start(now).as_deref().and_then(ms),
            _ => None,
        };
        let mut next = engine.next_reminder_ms()?;
        if quiet.busy() && next.is_some_and(|next| next <= now) {
            type Row = (String, Option<String>, bool, String);
            let rows: Vec<Row> = engine.all(
                "SELECT r.fire_at, r.next_attempt_at, r.deferred, t.priority FROM reminders r
        JOIN tasks t ON t.id = r.task_id WHERE r.status = 'pending'",
                [],
                |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
            )?;
            next = rows
                .into_iter()
                .map(|(fire, retry, deferred, priority)| {
                    let fire = ms(&fire).unwrap_or(0);
                    let gate = if deferred { held_until(&quiet, &priority) } else { 0 };
                    gate.max(fire).max(retry.as_deref().and_then(ms).unwrap_or(0))
                })
                .min();
        }
        let extras = self.extras(engine, now)?;
        Ok(next.into_iter().chain(extras.into_iter().map(|extra| extra.at)).chain(self.quiet_change).min())
    }

    /// Start a pass. `catch_up` treats everything overdue as missed (startup).
    pub fn begin(&mut self, engine: &Engine, catch_up: bool) -> Result<Pass> {
        let now = engine.now_ms();
        let woke = self.observed.is_some_and(|seen| now - seen > self.options.sleep_gap_ms);
        self.last_started = Some(now);
        if self.quiet_change.is_some_and(|at| now >= at) {
            self.quiet_change = None;
            engine.emit("reminder.updated", Some("policy"), None);
        }
        if woke {
            self.log.push("detected sleep/wake gap; catching up missed reminders".into());
            self.requeue(engine, "wake")?;
        }
        let today = engine.today();
        if today != self.last_date {
            let added = engine.ensure_series()?;
            self.last_date.clone_from(&today);
            engine.emit("day.changed", Some(&today), None);
            self.log.push(format!("day changed to {today}; generated {added} recurring instances"));
            self.maintain(engine);
        }
        let since = self.observed.filter(|_| !catch_up && woke);
        Ok(Pass { periodic: engine.periodic().tick(catch_up || woke, since)?, groups: self.groups(engine, now)? })
    }
    fn maintain(&mut self, engine: &Engine) {
        match engine.maintain() {
            Ok((0, 0)) => {}
            Ok((replies, trash)) => self
                .log
                .push(format!("maintenance: pruned {replies} idempotency record(s), purged {trash} trashed task(s)")),
            Err(error) => self.log.push(format!("maintenance failed: {error}")),
        }
    }
    fn requeue(&mut self, engine: &Engine, reason: &str) -> Result<()> {
        let count = engine.requeue_failed_reminders(self.options.requeue_window_ms)?;
        if count > 0 {
            self.log.push(format!("re-queued {count} failed reminder(s) after {reason}"));
        }
        Ok(())
    }

    fn extras(&self, engine: &Engine, now: i64) -> Result<Vec<Extra>> {
        let grace = self.options.missed_grace_ms;
        // CROSS JOIN keeps reminders as the outer loop, so each branch walks its own index.
        let rows = engine.all(
            "SELECT r.*, t.version AS task_version FROM reminders r CROSS JOIN tasks t ON t.id = r.task_id
      WHERE r.status = 'pending' AND r.fire_at > ? AND r.previewed = 0
        AND t.status = 'todo' AND t.reminder_at = r.fire_at AND t.priority = 'medium'
      UNION ALL
      SELECT r.*, t.version AS task_version FROM reminders r CROSS JOIN tasks t ON t.id = r.task_id
      WHERE r.follow_up_at >= ? AND r.status = 'submitted'
        AND t.status = 'todo' AND t.reminder_at = r.fire_at AND t.priority = 'high' AND t.version = r.follow_up_version",
            [iso(now), iso(now - grace)],
            |row| {
                let follow_up: (Option<String>, i64) = (row.get("follow_up_at")?, row.get("follow_up_round")?);
                Ok((Reminder::from_row(row)?, follow_up, row.get::<_, i64>("task_version")?))
            },
        )?;
        let extras = rows.into_iter().filter_map(|(reminder, (again, round), version)| {
            let preview = reminder.status == "pending";
            let (at, stage) = if preview {
                (ms(&reminder.fire_at)? - PREVIEW_MS, Stage::Preview)
            } else {
                (ms(&again?)?, Stage::FollowUp)
            };
            // A reminder set less than ten minutes ahead has no preview.
            let wanted = now - at <= grace && (!preview || ms(&reminder.created_at)? <= at);
            let item = Item { reminder, round: if preview { 0 } else { round }, version: Some(version) };
            wanted.then_some(Extra { item, at, stage })
        });
        Ok(extras.collect())
    }
    fn groups(&self, engine: &Engine, now: i64) -> Result<Vec<Group>> {
        let due = engine.due_reminders()?;
        let deferred: HashSet<String> = engine
            .all("SELECT id FROM reminders WHERE status = 'pending' AND deferred = 1", [], |row| row.get(0))?
            .into_iter()
            .collect();
        // Follow-ups past their grace are never offered again.
        engine.run(
            "UPDATE reminders SET follow_up_at = NULL, follow_up_round = 0, follow_up_version = NULL WHERE follow_up_at < ?",
            [iso(now - self.options.missed_grace_ms)],
        )?;
        let mut groups: Vec<(i64, Group)> = Vec::new();
        let mut add = |stage: Stage, instant: i64, item: Item| {
            match groups.iter_mut().find(|(at, group)| *at == instant && group.stage == stage) {
                Some((_, group)) => group.items.push(item),
                None => groups.push((instant, Group { stage, items: vec![item] })),
            }
        };
        for reminder in due {
            let fire = ms(&reminder.fire_at).unwrap_or(0);
            let (stage, instant) = if deferred.contains(&reminder.id) {
                (Stage::Deferred, 0)
            } else if now - fire > self.options.missed_grace_ms {
                (Stage::Missed, 0)
            } else {
                (Stage::Due, fire)
            };
            add(stage, instant, Item { reminder, round: 0, version: None });
        }
        for extra in self.extras(engine, now)?.into_iter().filter(|extra| extra.at <= now) {
            add(extra.stage, extra.at, extra.item);
        }
        // What is due now comes before what was missed.
        groups.sort_by_key(|(_, group)| group.stage == Stage::Missed);
        Ok(groups.into_iter().map(|(_, group)| group).collect())
    }

    /// Check a group again right before sending it, and write its text. `None`: nothing to send.
    pub fn prepare(&self, engine: &Engine, group: Group, in_meeting: bool) -> Result<Option<Ready>> {
        let Group { stage, items } = group;
        let now = engine.now_ms();
        let quiet = engine.quiet(in_meeting)?;
        let ids: Vec<String> = items.iter().map(|item| item.reminder.task_id.clone()).collect();
        let tasks = engine.tasks_by_id(&ids)?;
        let mut ready = Vec::new();
        for Item { reminder, round, version } in items {
            let task = tasks.get(&reminder.task_id).filter(|t| t.open() && t.reminder_at.as_ref() == Some(&reminder.fire_at));
            let Some(task) = task else {
                if stage.primary() {
                    engine.reminder_failed(&reminder.id, "task state changed before delivery", &FailureOptions::default())?;
                }
                self.mark(engine, &reminder.id, Mark::default())?;
                continue;
            };
            let outdated = match stage {
                Stage::Preview => task.priority != "medium" || ms(&reminder.fire_at).is_none_or(|fire| fire <= now),
                Stage::FollowUp => task.priority != "high" || version != Some(task.version),
                _ => false,
            };
            if outdated {
                continue;
            }
            if held_until(&quiet, &task.priority) > 0 {
                let mark = Mark { deferred: stage.primary(), previewed: stage == Stage::Preview, follow_up: None };
                self.mark(engine, &reminder.id, mark)?;
                continue;
            }
            ready.push((reminder, task.clone(), round));
        }
        let Some((reminder, task, _)) = ready.first() else { return Ok(None) };
        if stage.primary() && !quiet.privacy {
            let ids: Vec<String> = ready.iter().map(|(reminder, ..)| reminder.id.clone()).collect();
            engine.emit_reminder_cue(&ids, stage.late())?;
        }
        let mut payload = if ready.len() > 1 || stage == Stage::Deferred {
            summary(engine, stage, &ready)
        } else {
            single(engine, stage, reminder, task)
        };
        if ready.len() == 1 {
            payload["taskId"] = json!(task.id);
            payload["taskVersion"] = json!(task.version);
            payload["reminderId"] = json!(reminder.id);
        }
        Ok(Some(Ready { payload: policy::content(payload, quiet.privacy), stage, items: ready }))
    }

    /// Record how it went: the channel it used, or why it failed.
    pub fn settle(&mut self, engine: &Engine, ready: &Ready, outcome: std::result::Result<&str, &str>) -> Result<()> {
        let stage = ready.stage;
        let channel = match outcome {
            Ok(channel) => channel,
            Err(message) => {
                for (reminder, ..) in &ready.items {
                    if stage.primary() {
                        let delays = &self.options.retry_delays_ms;
                        let nth = (reminder.attempts as usize).min(delays.len().saturating_sub(1));
                        let opts = FailureOptions {
                            retry_in_ms: delays.get(nth).copied(),
                            max_attempts: None,
                            give_up_at: ms(&reminder.fire_at).map(|fire| iso(fire + self.options.give_up_after_ms)),
                        };
                        engine.reminder_failed(&reminder.id, message, &opts)?;
                    } else {
                        self.mark(engine, &reminder.id, Mark { previewed: stage == Stage::Preview, ..Mark::default() })?;
                    }
                }
                self.log.push(format!("reminder {} failed: {message}", stage.name()));
                return Ok(());
            }
        };
        let summary = ready.items.len() > 1 || stage == Stage::Deferred;
        for (reminder, task, round) in &ready.items {
            if stage.primary() {
                let channel = if summary { format!("summary:{channel}") } else { channel.to_string() };
                engine.reminder_submitted(&reminder.id, &channel, if stage.late() { "missed" } else { "submitted" })?;
            }
            let again = !stage.late() && stage != Stage::Preview && task.priority == "high" && *round < MAX_FOLLOW_UPS;
            let mark = Mark {
                previewed: stage == Stage::Preview,
                deferred: false,
                follow_up: again.then(|| (engine.now_ms() + FOLLOW_UP_MS, round + 1, task.version)),
            };
            self.mark(engine, &reminder.id, mark)?;
        }
        self.log.push(format!("delivered {} reminder(s) ({}) via {channel}", ready.items.len(), stage.name()));
        Ok(())
    }
    /// The pass is over. Measured from here: a slow delivery must not look like the machine slept.
    pub fn end(&mut self, engine: &Engine) {
        self.observed = Some(engine.now_ms());
    }

    fn mark(&self, engine: &Engine, id: &str, mark: Mark) -> Result<()> {
        engine.run(
            "UPDATE reminders SET previewed = ?, deferred = ?, follow_up_at = ?, follow_up_round = ?, follow_up_version = ? WHERE id = ?",
            params![
                mark.previewed,
                mark.deferred,
                mark.follow_up.map(|(at, ..)| iso(at)),
                mark.follow_up.map_or(0, |(_, round, _)| round),
                mark.follow_up.map(|(.., version)| version),
                id
            ],
        )?;
        Ok(())
    }
}

/// Lines in both languages; the notifier picks one.
#[derive(Default)]
struct Text(Vec<String>, Vec<String>);
impl Text {
    fn add(&mut self, chinese: String, english: String) {
        self.0.push(chinese);
        self.1.push(english);
    }
}
fn joined(lines: Vec<String>) -> Option<String> {
    Some(lines.join("\n")).filter(|text| !text.is_empty())
}

fn single(engine: &Engine, stage: Stage, reminder: &Reminder, task: &Task) -> Value {
    let zone = &task.timezone;
    let full = |at: &str| format!("{} {}", time::local_date_of(at, zone), time::local_time_of(at, zone));
    let short = |at: &str| time::month_day_time(at, zone);
    let late = stage == Stage::Missed;
    let mut text = Text::default();
    if late {
        text.add(format!("错过的提醒（{}）", short(&reminder.fire_at)), format!("Missed reminder ({})", full(&reminder.fire_at)));
    }
    if let Some(project) = &task.project {
        text.add(format!("项目：{project}"), format!("Project: {project}"));
    }
    match (&task.due_at, &task.due_date) {
        (Some(at), _) => text.add(format!("截止 {}", short(at)), format!("Due {}", full(at))),
        (_, Some(date)) => text.add(format!("截止 {date}"), format!("Due {date}")),
        _ => {}
    }
    if let Some(notes) = task.notes.as_ref().filter(|notes| !notes.is_empty()) {
        let first: String = notes.split('\n').next().unwrap_or("").chars().take(120).collect();
        text.add(first.clone(), first);
    }
    if let Some(step) = engine.first_open_step(&task.id) {
        text.add(format!("下一步：{step}"), format!("Next step: {step}"));
    }
    let files = task.attachments.len();
    if files > 0 {
        text.add(format!("附件 {files} 个"), format!("{files} attachment{}", if files == 1 { "" } else { "s" }));
    }
    let (label, english) = match stage {
        Stage::Preview => ("提前 10 分钟", "In 10 minutes"),
        Stage::FollowUp => ("紧急任务 · 再次提醒", "Urgent follow-up"),
        _ => ("提醒", "Reminder"),
    };
    let when = time::local_time_of(&reminder.fire_at, zone);
    let subtitle = |label: &str| (!late).then(|| format!("{label} · {when}"));
    compact(json!({
        "id": task.id, "title": task.title, "subtitle": subtitle(label), "body": joined(text.0),
        "english": compact(json!({ "subtitle": subtitle(english), "body": joined(text.1) })),
        "thread": "todocue.reminders",
    }))
}
/// Leave out what is null, as the notifier expects.
fn compact(mut value: Value) -> Value {
    if let Some(map) = value.as_object_mut() {
        map.retain(|_, field| !field.is_null());
    }
    value
}

fn summary(engine: &Engine, stage: Stage, items: &[(Reminder, Task, i64)]) -> Value {
    let count = items.len();
    let shown: Vec<_> = items.iter().take(4).map(|(_, task, _)| format!("• {}", task.title)).collect();
    let (body, more) = (shown.join("\n"), count - shown.len());
    let (title, english) = match stage {
        Stage::Missed => (format!("错过了 {count} 条提醒"), format!("{count} missed reminders")),
        Stage::Deferred => (
            format!("静默期间有 {count} 条提醒"),
            format!("{count} reminder{} while quiet", if count == 1 { "" } else { "s" }),
        ),
        Stage::Preview => (format!("{count} 项将在 10 分钟后提醒"), format!("{count} reminders in 10 minutes")),
        Stage::FollowUp => (format!("{count} 项紧急任务仍待处理"), format!("{count} urgent follow-ups")),
        Stage::Due => (format!("{count} 条任务提醒"), format!("{count} task reminders")),
    };
    let with = |tail: String| if more > 0 { format!("{body}\n{tail}") } else { body.clone() };
    json!({
        "id": format!("todocue-{}-{}", stage.name(), engine.now()), "title": title,
        "body": with(format!("… 及另外 {more} 项")),
        "english": { "title": english, "body": with(format!("… and {more} more")) }, "thread": "todocue.reminders",
    })
}
