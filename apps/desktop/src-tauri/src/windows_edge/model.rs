use super::{
    postpone::{self, Moved, Plan, When},
    quick::{self, Draft, OptionButton},
    settled::{Outcome, Row, Settled, Undo},
};
use crate::notch_display::Placement;
use serde_json::Value;
use std::collections::{HashMap, HashSet};

pub const HIDE_MS: u64 = 30 * 60 * 1000;
const PREVIEW_MS: u64 = 5000;
pub const ROW_LIMIT: usize = 5;
pub const BAR_LENGTH: i32 = 64;
/// The capsule with a time on it, lying and standing.
pub const CUE_LENGTH: i32 = 124;
const CUE_HEIGHT: i32 = 110;
/// The capsule with the minutes of a focus session, lying and standing.
const FOCUS_LENGTH: i32 = 104;
const FOCUS_HEIGHT: i32 = 84;
pub const BAR_THICKNESS: i32 = 32;
pub const GAP: i32 = 8;
pub const HEADER: i32 = 64;
pub const ROW: i32 = 54;
pub const FOOTER: i32 = 52;
pub const WIDTH: i32 = 360;
pub const SUMMARY_HEADER: i32 = 84;
pub const SUMMARY_NEXT: i32 = WIDTH - 124;
pub const SUMMARY_CLOSE: i32 = WIDTH - 44;
pub const SUMMARY_ACTIONS: [i32; 5] = [8, 88, 186, 280, WIDTH - 8];
pub const REMINDER_MS: u64 = 5000;
pub const MAX_MINUTES: u32 = 43_200;
pub const SUBMIT_START: i32 = WIDTH - 56;
pub const COMPLETE_END: i32 = 48;
/// The way back on what was just done, shown for a moment in place of the capsule.
pub const RECEIPT_UNDO: [i32; 4] = [278, 26, 342, 58];
/// Pause and stop, where the clock of a focus session is until the pointer comes to it.
pub const FOCUS_CONTROLS: [[i32; 4]; 2] = [[264, 16, 298, 50], [306, 16, 340, 50]];
pub const RESCHEDULE_START: i32 = WIDTH - 104;
const DWELL_MS: u64 = 250;
const LEAVE_MS: u64 = 280;

pub fn header_height(rows: usize) -> i32 {
    if rows == 0 {
        84 // Room for the empty-state hint above the quick-add footer.
    } else {
        HEADER
    }
}

pub(super) fn utc_ms(value: &Value) -> Option<u64> {
    let text = value.as_str()?.strip_suffix('Z')?;
    if !text.is_ascii()
        || text.len() < 19
        || &text[4..5] != "-"
        || &text[7..8] != "-"
        || &text[10..11] != "T"
        || &text[13..14] != ":"
        || &text[16..17] != ":"
    {
        return None;
    }
    let number = |start, end| {
        let field: &str = text.get(start..end)?;
        if !field.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        field.parse::<u64>().ok()
    };
    let millis = if text.len() == 19 {
        0
    } else {
        let fraction = text[19..].strip_prefix('.')?;
        if fraction.is_empty() || !fraction.bytes().all(|byte| byte.is_ascii_digit()) {
            return None;
        }
        let digits = fraction.len().min(3);
        number(20, 20 + digits)? * 10_u64.pow((3 - digits) as u32)
    };
    let year = number(0, 4)?;
    let month = number(5, 7)?;
    let day = number(8, 10)?;
    let hour = number(11, 13)?;
    let minute = number(14, 16)?;
    let second = number(17, 19)?;
    if year < 1970 || !(1..=12).contains(&month) || hour >= 24 || minute >= 60 || second >= 60 {
        return None;
    }
    let leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    let months = [
        31,
        28 + u64::from(leap),
        31,
        30,
        31,
        30,
        31,
        31,
        30,
        31,
        30,
        31,
    ];
    let index = month as usize - 1;
    if !(1..=months[index]).contains(&day) {
        return None;
    }
    let leaps = |years: u64| years / 4 - years / 100 + years / 400;
    let days = (year - 1970) * 365 + leaps(year - 1) - leaps(1969)
        + months[..index].iter().sum::<u64>()
        + day
        - 1;
    Some((days * 86400 + hour * 3600 + minute * 60 + second) * 1000 + millis)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Task {
    pub id: String,
    pub version: u64,
    pub title: String,
    pub overdue: bool,
    pub due: Option<u64>,
    pub priority: quick::Priority,
    pub reminder_label: Option<String>,
    pub plan: Plan,
}

impl Task {
    pub fn overdue_at(&self, now_ms: u64) -> bool {
        self.overdue || self.due.is_some_and(|due| due <= now_ms)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Focus {
    pub id: String,
    pub version: u64,
    pub title: String,
    pub paused: bool,
    /// How long it was set to, and what is left of that.
    pub total: u64,
    pub seconds: u64,
    pub received: u64,
}

impl Focus {
    pub fn left(&self, now_ms: u64) -> u64 {
        if self.paused {
            self.seconds
        } else {
            self.seconds
                .saturating_sub(now_ms.saturating_sub(self.received) / 1000)
        }
    }
}

/// What the capsule says next to the number: when the next reminder is, or that one is waiting.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Cue {
    #[default]
    None,
    /// The next reminder today, as a minute of the day.
    Next(u16),
    /// The last minute before it, in seconds.
    Seconds(u16),
    /// The latest reminder nobody has dealt with.
    Waiting(u16),
    /// What is left of a focus session: minutes, or seconds in its last one.
    Focus { left: u16, seconds: bool, paused: bool },
}

impl Cue {
    pub fn rows(self) -> usize {
        match self {
            Self::None => 0,
            Self::Focus { .. } => 2,
            _ => 1,
        }
    }

    /// Hours and minutes, or minutes and seconds.
    pub fn parts(self) -> Option<[u16; 2]> {
        match self {
            Self::None | Self::Focus { .. } => None,
            Self::Next(minute) | Self::Waiting(minute) => Some([minute / 60, minute % 60]),
            Self::Seconds(left) => Some([left / 60, left % 60]),
        }
    }
}

#[derive(Default, Debug, PartialEq)]
pub struct Snapshot {
    pub date: String,
    pub timezone: String,
    completed: usize,
    pub count: usize,
    pub tasks: Vec<Task>,
    pub unhandled: Vec<Reminder>,
    queue_available: bool,
    pub focus: Option<Focus>,
    pub quiet: bool,
    pub privacy: bool,
    overdue: bool,
    next_due: Option<u64>,
    next_reminder: Option<u64>,
    /// The minute of the day of `next_reminder`, when that is today, and of the latest waiting one.
    next_clock: Option<u16>,
    waiting_clock: Option<u16>,
}

fn title(task: &Value, privacy: bool) -> String {
    if privacy {
        String::new()
    } else {
        task["title"]
            .as_str()
            .unwrap_or_default()
            .chars()
            .take(128)
            .collect()
    }
}

impl Snapshot {
    pub fn read(board: &Value, state: &Value, now_ms: u64) -> Option<Self> {
        let today = &board["today"];
        let items = today["items"].as_array()?;
        let privacy = state["privacy"].as_bool()?;
        let mut data = Self {
            date: today["date"].as_str()?.to_owned(),
            timezone: board["context"]["timezone"]
                .as_str()
                .unwrap_or_default()
                .to_owned(),
            completed: today["completed"].as_array()?.len(),
            count: items.len(),
            privacy,
            quiet: state["quiet"].as_bool()?,
            ..Self::default()
        };
        if let Some(focus) = state.get("focus").filter(|focus| !focus.is_null()) {
            let seconds = focus["remainingSeconds"].as_u64()?;
            data.focus = Some(Focus {
                id: focus["id"].as_str().unwrap_or_default().to_owned(),
                version: focus["version"].as_u64().unwrap_or(0),
                title: title(focus, privacy),
                total: focus["durationSeconds"].as_u64().unwrap_or(0).max(seconds),
                seconds,
                paused: focus["paused"].as_bool()?,
                received: now_ms,
            });
        }
        for item in items {
            let task = &item["task"];
            let overdue = item["section"] == "overdue";
            let due = utc_ms(&task["dueAt"]);
            data.overdue |= overdue;
            data.next_due = data.next_due.into_iter().chain(due).min();
            if data.tasks.len() < ROW_LIMIT && !privacy {
                data.tasks.push(Task {
                    id: task["id"].as_str()?.to_owned(),
                    version: task["version"].as_u64()?,
                    title: title(task, false),
                    overdue,
                    due,
                    priority: quick::Priority::read(&task["priority"]),
                    plan: Plan::read(task, &data.timezone),
                    reminder_label: utc_ms(&task["reminderAt"])
                        .and_then(|at| quick::reminder_label(at, &data.date, &data.timezone)),
                });
            }
        }
        data.queue_available = state["unhandled"].is_array();
        if !privacy && !data.muted(now_ms) {
            let all = board["all"].as_array()?;
            data.next_reminder = all
                .iter()
                .filter(|task| task["status"] == "todo")
                .filter_map(|task| utc_ms(&task["reminderAt"]))
                .filter(|time| *time > now_ms)
                .min();
            data.next_clock = data
                .next_reminder
                .and_then(|at| quick::minute_of_day(at, &data.date, &data.timezone))
                .and_then(|(minute, today)| today.then_some(minute));
            if let Some(queue) = state["unhandled"]
                .as_array()
                .filter(|queue| !queue.is_empty())
            {
                let tasks: HashMap<_, _> = all
                    .iter()
                    .filter_map(|task| Some((task["id"].as_str()?, task)))
                    .collect();
                let today_ids: HashSet<_> = items
                    .iter()
                    .filter_map(|item| item["task"]["id"].as_str())
                    .collect();
                let mut seen = HashSet::new();
                for entry in queue {
                    let Some(id) = entry["taskId"].as_str() else {
                        continue;
                    };
                    let Some(task) = tasks.get(id) else { continue };
                    if let Some(reminder) =
                        Reminder::current(entry, task, today_ids.contains(id), now_ms)
                    {
                        if seen.insert(id) {
                            data.unhandled.push(reminder);
                        }
                    }
                }
                data.waiting_clock = data
                    .fired()
                    .and_then(|at| quick::minute_of_day(at, &data.date, &data.timezone))
                    .map(|(minute, _)| minute);
            }
        }
        Some(data)
    }

    pub fn overdue(&self, now_ms: u64) -> bool {
        self.overdue || self.next_due.is_some_and(|due| due <= now_ms)
    }

    pub fn loaded(&self) -> bool {
        !self.date.is_empty()
    }

    fn muted(&self, now_ms: u64) -> bool {
        self.quiet || self.focus(now_ms).is_some_and(|focus| !focus.paused)
    }

    /// Milliseconds to the next reminder, in its last minute.
    pub fn remaining(&self, now_ms: u64) -> Option<u64> {
        if self.privacy || self.muted(now_ms) {
            return None;
        }
        self.next_reminder?
            .checked_sub(now_ms)
            .filter(|remaining| *remaining <= 60_000)
    }

    pub fn progress(&self, now_ms: u64) -> Option<f32> {
        self.remaining(now_ms)
            .map(|remaining| 1. - remaining as f32 / 60_000.)
    }

    /// When the latest reminder nobody has dealt with fired.
    fn fired(&self) -> Option<u64> {
        self.unhandled
            .iter()
            .filter_map(|item| utc_ms(&Value::from(item.fire_at.as_str())))
            .max()
    }

    /// Reminders nobody has dealt with: how long ago the latest one fired, and whether any is
    /// urgent.
    pub fn waiting(&self, now_ms: u64) -> Option<(u64, bool)> {
        if self.privacy || self.quiet {
            return None;
        }
        let fired = self.fired()?;
        let urgent = self.unhandled.iter().any(|item| item.urgent);
        Some((now_ms.saturating_sub(fired), urgent))
    }

    /// What is left of the hour before the next reminder today, like a hand on a clock face: 1 with
    /// an hour or more to go. In steps of five seconds, so a still capsule is not drawn again.
    pub fn hour(&self, now_ms: u64) -> Option<f32> {
        const STEPS: u64 = 720;
        self.next_clock?;
        if self.privacy || self.muted(now_ms) {
            return None;
        }
        let left = self.next_reminder?.checked_sub(now_ms)?;
        Some((left * STEPS / 3_600_000).min(STEPS) as f32 / STEPS as f32)
    }

    /// How much of today is done; none on a day with nothing on it.
    pub fn done(&self) -> Option<f32> {
        let total = self.completed + self.count;
        (total > 0 && self.loaded()).then(|| self.completed as f32 / total as f32)
    }

    pub fn cue(&self, now_ms: u64) -> Cue {
        if self.waiting(now_ms).is_some() {
            return self.waiting_clock.map_or(Cue::None, Cue::Waiting);
        }
        if let Some(left) = self.remaining(now_ms) {
            return Cue::Seconds(left.div_ceil(1000) as u16);
        }
        if let Some(focus) = self.focus(now_ms) {
            let left = focus.left(now_ms);
            let seconds = left < 60;
            let left = if seconds { left } else { left.div_ceil(60) };
            return Cue::Focus { left: left.min(9999) as u16, seconds, paused: focus.paused };
        }
        match self.hour(now_ms) {
            Some(_) => self.next_clock.map_or(Cue::None, Cue::Next),
            None => Cue::None,
        }
    }

    pub fn focus(&self, now_ms: u64) -> Option<&Focus> {
        self.focus.as_ref().filter(|focus| focus.left(now_ms) > 0)
    }

    /// What is left of a focus session, in steps of five seconds until its last minute.
    pub fn focusing(&self, now_ms: u64) -> Option<f32> {
        let focus = self.focus(now_ms)?;
        let left = focus.left(now_ms);
        // The last minute has the whole ring to itself, as before a reminder.
        let (left, whole) = if left > 60 { (left.div_ceil(5) * 5, focus.total) } else { (left, 60.min(focus.total)) };
        Some((left as f32 / whole.max(1) as f32).min(1.))
    }

    /// A session that ran out by itself just now: its minutes and what it was for.
    fn focused(&self, now_ms: u64) -> Option<(u64, String)> {
        let focus = self.focus.as_ref()?;
        (!focus.paused && focus.left(now_ms) <= 1).then(|| (focus.total / 60, focus.title.clone()))
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Reminder {
    pub id: String,
    pub cue_id: String,
    pub title: String,
    pub version: u64,
    pub urgent: bool,
    pub today: bool,
    fire_at: String,
}

impl Reminder {
    fn current(entry: &Value, task: &Value, today: bool, now_ms: u64) -> Option<Self> {
        let id = entry["taskId"].as_str()?;
        let cue_id = entry["id"].as_str()?;
        let fire_at = entry["fireAt"].as_str()?;
        if id.is_empty()
            || cue_id.is_empty()
            || task["id"] != id
            || task["status"] != "todo"
            || task["reminderAt"] != fire_at
            || utc_ms(&entry["fireAt"])? > now_ms + 5000
        {
            return None;
        }
        Some(Self {
            id: id.to_owned(),
            cue_id: cue_id.to_owned(),
            title: title(task, false),
            version: task["version"].as_u64()?,
            urgent: task["priority"] == "high",
            today,
            fire_at: fire_at.to_owned(),
        })
    }

    pub fn read(event: &Value, board: &Value, data: &Snapshot, now_ms: u64) -> Option<Self> {
        if data.privacy || data.muted(now_ms) || event["type"] != "reminder.fired" {
            return None;
        }
        let at = utc_ms(&event["at"])?;
        if at > now_ms + 5000 || now_ms >= at + 120_000 || event["id"].as_str()?.is_empty() {
            return None;
        }
        let related = &event["related"];
        if data.queue_available {
            let current = data.unhandled.iter().find(|item| {
                event["id"] == item.cue_id
                    && related["taskId"] == item.id
                    && related["fireAt"] == item.fire_at
            })?;
            let grouped = related["count"]
                .as_str()
                .and_then(|count| count.parse::<usize>().ok())
                .unwrap_or(1)
                > 1;
            return Some(
                data.unhandled
                    .iter()
                    .find(|item| grouped && item.urgent && item.fire_at == current.fire_at)
                    .unwrap_or(current)
                    .clone(),
            );
        }
        let id = related["taskId"].as_str()?;
        let task = board["all"]
            .as_array()?
            .iter()
            .find(|task| task["id"] == id)?;
        let today = board["today"]["items"]
            .as_array()?
            .iter()
            .any(|item| item["task"]["id"] == id);
        let mut entry = related.clone();
        entry["id"] = event["id"].clone();
        Self::current(&entry, task, today, now_ms)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Mode {
    #[default]
    Bar,
    List,
    Compose,
    Summary,
    Receipt,
    Celebration,
    /// Something is held over it, to be let go.
    Drop,
    Error,
}

impl Mode {
    /// `rows` is how many tasks a list has, and for the capsule what it shows besides (`Cue::rows`).
    pub fn size(self, side: Placement, rows: usize) -> (i32, i32) {
        let horizontal = matches!(side, Placement::Top | Placement::Bottom);
        match self {
            Self::Bar if horizontal && rows > 1 => (FOCUS_LENGTH, BAR_THICKNESS),
            Self::Bar if rows > 1 => (BAR_THICKNESS, FOCUS_HEIGHT),
            Self::Bar if horizontal && rows > 0 => (CUE_LENGTH, BAR_THICKNESS),
            Self::Bar if rows > 0 => (BAR_THICKNESS, CUE_HEIGHT),
            Self::Bar if horizontal => (BAR_LENGTH, BAR_THICKNESS),
            Self::Bar => (BAR_THICKNESS, BAR_LENGTH),
            Self::List => (WIDTH, header_height(rows) + ROW * rows as i32 + FOOTER),
            Self::Compose => (WIDTH, quick::HEIGHT),
            Self::Summary => (WIDTH, SUMMARY_HEADER + FOOTER),
            Self::Receipt => (WIDTH, SUMMARY_HEADER),
            Self::Celebration | Self::Drop | Self::Error => (232, 52),
        }
    }

    pub fn radius(self) -> i32 {
        match self {
            Self::Bar => BAR_THICKNESS / 2,
            Self::List | Self::Compose | Self::Summary | Self::Receipt => 24,
            Self::Celebration | Self::Drop | Self::Error => 26,
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Receipt {
    id: String,
    version: u64,
    pub title: String,
    pub minutes: Option<u32>,
    /// Put off from its row, and until when.
    pub moved: Option<Moved>,
    pub cleared: bool,
    pub news: Option<News>,
    pub undo: Option<Undo>,
}

/// Something that happened without a task being dealt with.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum News {
    /// A focus session ran out: its minutes.
    Focused(u64),
    /// What was dropped on the capsule is in today's list.
    Added,
}

/// What is held over the capsule.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Held {
    Files(usize),
    Link,
    Text,
    Lines,
}

#[derive(Default)]
pub struct Surface {
    pub data: Snapshot,
    pub draft: Draft,
    pub reminder: Option<Reminder>,
    pub receipt: Option<Receipt>,
    pub started: u64,
    /// When the user came back to a waiting reminder: it calls once, straight away.
    pub recalled: u64,
    pub automatic: bool,
    pub invalid_minutes: bool,
    /// The row that shows when its task can be put off to, instead of the task.
    pub postponing: Option<(String, Vec<When>)>,
    /// Rows dealt with since the list was opened.
    pub settled: Vec<Settled>,
    pub held: Option<Held>,
    /// Why what was dropped could not be taken, in both languages.
    pub refused: Option<(&'static str, &'static str)>,
    pub mode: Mode,
    pub editing: bool,
    pub menu_open: bool,
    pub hidden_until: u64,
    pub panel: bool,
    pub fullscreen: bool,
    summary_origin: Option<Point>,
    engaged: bool,
    dismissed_at: Option<Point>,
    dwell: Option<(Point, u64)>,
    leave: Option<u64>,
    expires: u64,
}

impl Surface {
    pub fn update(
        &mut self,
        mut next: Snapshot,
        reminder: Option<Reminder>,
        fresh: bool,
        now_ms: u64,
    ) {
        if !next.privacy
            && !next.muted(now_ms)
            && self.receipt.as_ref().is_some_and(|receipt| {
                next.tasks
                    .iter()
                    .any(|task| task.id == receipt.id && task.version <= receipt.version)
                    || next
                        .unhandled
                        .iter()
                        .any(|task| task.id == receipt.id && task.version <= receipt.version)
            })
        {
            return;
        }
        // Read before a row was dealt with: another one is on its way.
        if !next.privacy && self.settled.iter().any(|row| next.tasks.iter().any(|task| row.outdates(task))) {
            return;
        }
        self.settled.retain(|row| !next.privacy && !next.tasks.iter().any(|task| row.returned(task)));
        let focused = self.data.focused(now_ms).filter(|_| next.focus.is_none());
        let finished = self.data.date == next.date
            && self.data.count > 0
            && next.count == 0
            && next.completed > self.data.completed;
        if !next.queue_available && !next.privacy && !next.muted(now_ms) {
            next.unhandled.extend(reminder.iter().cloned());
        }
        let hide_draft = self.mode == Mode::Compose && !self.data.privacy && next.privacy;
        self.data = next;
        if self.postponing.as_ref().is_some_and(|(id, _)| !self.data.tasks.iter().any(|task| task.id == *id)) {
            self.postponing = None;
        }
        if self.hidden(now_ms) || hide_draft {
            self.collapse();
            return;
        }
        if self.mode == Mode::Compose || self.mode == Mode::List && self.expires != 0 {
            return;
        }
        if self.data.muted(now_ms) || self.data.privacy {
            if self.mode != Mode::List {
                self.collapse();
            }
            return;
        }
        if self.mode == Mode::Summary {
            if let Some(current) = self
                .position()
                .and_then(|index| self.data.unhandled.get(index))
            {
                if !self.editing || self.reminder.as_ref() == Some(current) {
                    self.reminder = Some(current.clone());
                    return;
                }
            }
            self.collapse();
        }
        if self.mode == Mode::Celebration && self.data.count > 0 {
            self.collapse();
        }
        if let Some(reminder) = reminder.filter(|_| fresh && self.mode != Mode::List) {
            self.present(reminder, true, now_ms);
        } else if let Some((minutes, title)) = focused.filter(|_| self.mode == Mode::Bar) {
            self.tell(News::Focused(minutes), title, None, now_ms, 3600);
        } else if finished && self.mode != Mode::Receipt {
            self.flash(Mode::Celebration, now_ms, 1800);
        }
    }

    pub fn position(&self) -> Option<usize> {
        let current = self.reminder.as_ref()?;
        self.data
            .unhandled
            .iter()
            .position(|item| item.cue_id == current.cue_id && item.id == current.id)
    }

    fn present(&mut self, reminder: Reminder, automatic: bool, now_ms: u64) {
        self.flash(Mode::Summary, now_ms, REMINDER_MS);
        self.automatic = automatic;
        self.reminder = Some(reminder);
    }

    pub fn review(&mut self, now_ms: u64) {
        if self.hidden(now_ms)
            || self.data.privacy
            || self.data.muted(now_ms)
            || self.data.unhandled.is_empty()
        {
            return;
        }
        let index = self
            .position()
            .map_or(0, |index| (index + 1) % self.data.unhandled.len());
        self.present(self.data.unhandled[index].clone(), false, now_ms);
    }

    pub fn expand(&mut self, now_ms: u64) {
        if self.data.unhandled.is_empty() {
            self.dwell = None;
            self.mode = Mode::List;
        } else {
            self.review(now_ms);
        }
    }

    pub fn acknowledge(
        &mut self,
        id: &str,
        version: u64,
        minutes: Option<u32>,
        task: &Value,
        now_ms: u64,
    ) {
        let visible = self.mode == Mode::Summary
            && self
                .reminder
                .as_ref()
                .is_some_and(|item| item.id == id && item.version == version)
            || self.mode == Mode::List && !self.editing
            || matches!(self.mode, Mode::Bar | Mode::Celebration);
        let listed = self
            .data
            .tasks
            .iter()
            .any(|item| item.id == id && item.version == version);
        let row = (minutes.is_none() && self.mode == Mode::List)
            .then(|| self.rows().iter().position(|row| matches!(row, Row::Open(task) if task.id == id)))
            .flatten()
            .and_then(|index| Some((index, self.data.tasks.iter().find(|item| item.id == id)?.clone())));
        let today = listed
            || self
                .data
                .unhandled
                .iter()
                .any(|item| item.id == id && item.version == version && item.today);
        self.data
            .unhandled
            .retain(|item| item.id != id || item.version > version);
        if minutes.is_some() {
            if let Some(time) = utc_ms(&task["reminderAt"]).filter(|time| *time > now_ms) {
                self.data.next_reminder =
                    Some(self.data.next_reminder.map_or(time, |old| old.min(time)));
            }
            if let Some(item) = self
                .data
                .tasks
                .iter_mut()
                .find(|item| item.id == id && item.version == version)
            {
                item.version = task["version"].as_u64().unwrap_or(version);
                item.reminder_label = utc_ms(&task["reminderAt"])
                    .and_then(|at| quick::reminder_label(at, &self.data.date, &self.data.timezone));
            }
        } else if today {
            self.data
                .tasks
                .retain(|item| item.id != id || item.version > version);
            self.data.count = self.data.count.saturating_sub(1);
            self.data.completed += 1;
        }
        if !visible || self.data.privacy || self.data.muted(now_ms) || self.hidden(now_ms) {
            return;
        }
        let cleared =
            minutes.is_none() && self.data.count == 0 && (today || self.mode == Mode::Celebration);
        let undo = minutes.is_none().then(|| Undo::reopen(id, task));
        if let (Some((index, row)), Some(undo), false) = (row, &undo, cleared) {
            self.settled.push(Settled { task: row, index, outcome: Outcome::Done, since: now_ms, undo: undo.clone() });
            return;
        }
        self.flash(Mode::Receipt, now_ms, if undo.is_some() { 3200 } else { 1400 });
        self.receipt = Some(Receipt {
            id: id.to_owned(),
            version,
            title: title(task, false),
            minutes,
            moved: None,
            cleared,
            news: None,
            undo,
        });
    }

    /// Say something that is not about dealing with a task.
    pub fn tell(&mut self, news: News, title: String, undo: Option<Undo>, now_ms: u64, duration: u64) {
        self.flash(Mode::Receipt, now_ms, duration);
        self.receipt = Some(Receipt {
            id: String::new(),
            version: 0,
            title,
            minutes: None,
            moved: None,
            cleared: false,
            news: Some(news),
            undo,
        });
    }

    /// Today's rows as they are shown: one that was dealt with keeps its place until the list closes,
    /// so nothing moves under the pointer and there is a way back.
    pub fn rows(&self) -> Vec<Row<'_>> {
        let open = self.data.tasks.iter().filter(|task| !self.settled.iter().any(|row| row.task.id == task.id));
        let mut rows: Vec<_> = open.map(Row::Open).collect();
        let mut settled: Vec<_> = self.settled.iter().collect();
        settled.sort_by_key(|row| row.index);
        for row in settled {
            rows.insert(row.index.min(rows.len()), Row::Settled(row));
        }
        rows.truncate(ROW_LIMIT);
        rows
    }

    pub fn undo(&self, id: &str) -> Option<&Undo> {
        let rows = self.settled.iter().map(|row| &row.undo);
        rows.chain(self.receipt.iter().filter_map(|receipt| receipt.undo.as_ref())).find(|undo| undo.id == id)
    }

    /// The runtime took it back.
    pub fn undone(&mut self, id: &str, task: &Value) {
        let row = self.settled.iter().position(|row| row.task.id == id).map(|index| self.settled.remove(index));
        if let Some(mut row) = row {
            row.task.version = task["version"].as_u64().unwrap_or(row.task.version);
            let gone = !self.data.tasks.iter().any(|task| task.id == id);
            self.data.tasks.retain(|task| task.id != id);
            // Its place among the open ones: rows still settled above it are not in this list.
            let above = self.settled.iter().filter(|other| other.index < row.index).count();
            self.data.tasks.insert((row.index - above).min(self.data.tasks.len()), row.task);
            self.data.count += usize::from(gone);
            self.data.completed = self.data.completed.saturating_sub(usize::from(row.outcome == Outcome::Done));
        } else if self.mode == Mode::Receipt {
            self.collapse();
        }
    }

    /// Offer the moments a task can be put off to, in its row; the same press again takes them back.
    pub fn offer(&mut self, id: String, now_ms: u64) {
        let open = self.postponing.take().is_some_and(|(open, _)| open == id);
        let zone = &self.data.timezone;
        if let Some(task) = self.data.tasks.iter().find(|task| task.id == id && !open) {
            self.postponing = Some((task.id.clone(), postpone::choices(now_ms, zone)));
        }
    }

    /// The runtime has put a task off.
    pub fn postponed(&mut self, id: &str, version: u64, moved: Moved, task: &Value, now_ms: u64) {
        let visible = matches!(self.mode, Mode::Bar | Mode::List);
        self.data.unhandled.retain(|item| item.id != id || item.version > version);
        let place = self.rows().iter().position(|row| matches!(row, Row::Open(task) if task.id == id)).filter(|_| self.mode == Mode::List);
        let mut row = None;
        if let Some(index) = self.data.tasks.iter().position(|item| item.id == id && item.version == version) {
            row = Some(self.data.tasks[index].clone());
            if moved.leaves() {
                self.data.tasks.remove(index);
                self.data.count = self.data.count.saturating_sub(1);
            } else {
                let label = utc_ms(&task["reminderAt"])
                    .and_then(|at| quick::reminder_label(at, &self.data.date, &self.data.timezone));
                let item = &mut self.data.tasks[index];
                item.version = task["version"].as_u64().unwrap_or(version);
                item.reminder_label = label;
                item.overdue = false;
                item.due = utc_ms(&task["dueAt"]);
            }
        }
        if !visible || self.data.privacy || self.hidden(now_ms) {
            return;
        }
        self.postponing = None;
        let undo = row.as_ref().map(|row| Undo::restore(id, task, &row.plan, now_ms));
        if let (Some(index), Some(task), Some(undo)) = (place, row, undo.clone()) {
            self.settled.push(Settled { task, index, outcome: Outcome::Moved(moved), since: now_ms, undo });
            return;
        }
        // The ring is wound up for as long as it takes to come back, a full turn at most.
        let minutes = moved.clock.and_then(|_| utc_ms(&task["scheduledAt"])).map_or(60, |at| (at.saturating_sub(now_ms) / 60_000) as u32);
        self.flash(Mode::Receipt, now_ms, if undo.is_some() { 3200 } else { 1400 });
        self.receipt = Some(Receipt {
            id: id.to_owned(),
            version,
            title: title(task, false),
            minutes: Some(minutes.max(1)),
            moved: Some(moved),
            cleared: false,
            news: None,
            undo,
        });
    }

    pub fn keep_open(&mut self, now_ms: u64) {
        self.expires = now_ms + REMINDER_MS;
        self.invalid_minutes = false;
    }

    pub fn flash(&mut self, mode: Mode, now_ms: u64, duration: u64) {
        self.collapse();
        self.mode = mode;
        self.started = now_ms;
        self.expires = now_ms + duration;
    }

    /// How much of its time a reminder has left before it folds away by itself; none once the
    /// pointer has come to it.
    pub fn life(&self, now_ms: u64) -> Option<f32> {
        (self.mode == Mode::Summary && !self.engaged && !self.editing)
            .then(|| self.expires.checked_sub(now_ms))
            .flatten()
            .map(|left| (left as f32 / REMINDER_MS as f32).min(1.))
    }

    pub fn preview(&mut self, now_ms: u64) {
        self.hidden_until = 0;
        if !self.hidden(now_ms) {
            self.flash(Mode::List, now_ms, PREVIEW_MS);
        }
    }

    pub fn begin_menu(&mut self) -> bool {
        if self.editing || self.menu_open {
            return false;
        }
        self.menu_open = true;
        self.dwell = None;
        self.leave = None;
        true
    }

    pub fn end_menu(&mut self, point: Point) {
        self.menu_open = false;
        if self.mode == Mode::Bar {
            self.dismissed_at = Some(point);
        }
    }

    pub fn hide(&mut self, now_ms: u64) {
        self.collapse();
        self.hidden_until = now_ms + HIDE_MS;
    }

    pub fn hidden(&self, now_ms: u64) -> bool {
        self.panel || self.fullscreen || now_ms < self.hidden_until
    }

    pub fn row_minutes(&self, now_ms: u64) -> [Option<u64>; ROW_LIMIT] {
        let mut minutes = [None; ROW_LIMIT];
        if self.mode == Mode::List {
            for (slot, row) in minutes.iter_mut().zip(self.rows()) {
                let Row::Open(task) = row else { continue };
                *slot = if task.overdue_at(now_ms) {
                    Some(0)
                } else {
                    task.due
                        .map(|due| due.saturating_sub(now_ms).div_ceil(60_000))
                };
            }
        }
        minutes
    }

    pub fn collapse(&mut self) {
        self.mode = Mode::Bar;
        self.editing = false;
        self.dwell = None;
        self.leave = None;
        self.expires = 0;
        self.reminder = None;
        self.receipt = None;
        self.automatic = false;
        self.started = 0;
        self.invalid_minutes = false;
        self.summary_origin = None;
        self.engaged = false;
        self.dismissed_at = None;
        self.postponing = None;
        self.settled.clear();
        self.held = None;
        self.refused = None;
    }

    /// Something is held over the capsule, or no longer.
    pub fn hold(&mut self, held: Option<Held>, now_ms: u64) {
        match held {
            // The system says so again several times a second for as long as it is there.
            Some(_) if self.mode == Mode::Drop => self.expires = now_ms + 900,
            Some(_) => {
                self.flash(Mode::Drop, now_ms, 900);
                self.held = held;
            }
            None if self.mode == Mode::Drop => self.collapse(),
            None => {}
        }
    }

    /// Whether something may be dropped on it now.
    pub fn takes(&self, now_ms: u64) -> bool {
        !self.hidden(now_ms) && !self.editing && !self.menu_open && matches!(self.mode, Mode::Bar | Mode::List | Mode::Drop | Mode::Celebration | Mode::Receipt)
    }

    pub fn hover_interval(&self, now_ms: u64) -> Option<u32> {
        let deadline = self
            .dwell
            .map(|(_, since)| since + DWELL_MS)
            .or_else(|| self.leave.map(|since| since + LEAVE_MS))?;
        // Poll for exits, but wake on the deadline even between regular animation frames.
        Some(deadline.saturating_sub(now_ms).clamp(10, 32) as u32)
    }

    pub fn hover(&mut self, now_ms: u64, pointer: Point, over: bool, tolerance: i32) {
        if self.hidden(now_ms) {
            self.collapse();
            return;
        }
        if self.menu_open {
            return;
        }
        if self.editing {
            self.expires = 0;
            self.leave = None;
            return;
        }
        if let Some(origin) = self.dismissed_at {
            if !pointer.moved(origin, tolerance) {
                return;
            }
            self.dismissed_at = None;
        }
        if self.expires != 0 {
            // An undo under a resting pointer goes as it came; one the pointer went to waits.
            let kept = self.mode == Mode::Receipt && self.receipt.as_ref().is_some_and(|receipt| receipt.undo.is_some());
            if self.mode == Mode::Summary || kept {
                let origin = *self.summary_origin.get_or_insert(pointer);
                self.engaged |= over && (!self.automatic && !kept || pointer.moved(origin, tolerance));
            }
            if now_ms >= self.expires {
                if over && (self.mode == Mode::List || (self.mode == Mode::Summary || kept) && self.engaged) {
                    self.expires = 0;
                } else {
                    let automatic = self.mode == Mode::Summary && self.automatic;
                    self.collapse();
                    self.dismissed_at = automatic.then_some(pointer);
                }
            }
            return;
        }
        if matches!(self.mode, Mode::List | Mode::Summary | Mode::Receipt) {
            if over {
                self.leave = None;
            } else if now_ms.saturating_sub(*self.leave.get_or_insert(now_ms)) >= LEAVE_MS {
                self.collapse();
            }
            return;
        }
        if !over {
            self.dwell = None;
            return;
        }
        let (start, since) = *self.dwell.get_or_insert((pointer, now_ms));
        if pointer.moved(start, tolerance) {
            self.dwell = Some((pointer, now_ms));
        } else if now_ms.saturating_sub(since) >= DWELL_MS {
            self.dwell = None;
            self.mode = Mode::List;
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub enum Action {
    Expand,
    Review,
    Next,
    Collapse,
    Ignore,
    NewTask,
    Option(OptionButton),
    Cancel,
    Open,
    Task(String),
    /// Show when it can be put off to.
    Postpone(String),
    Move(String, u64, When),
    /// Any other day: the panel has the calendar.
    Reschedule(String),
    Complete(String, u64),
    Snooze(String, u64, u32),
    Custom(String, u64),
    Submit,
    Drag,
    /// Take back what was done to this task.
    Undo(String),
    /// Pause a running focus session or go on with a paused one, and end it.
    FocusToggle,
    FocusFinish,
}

impl Surface {
    pub fn hit(&self, point: Point) -> Action {
        let rows = self.rows();
        let header = header_height(rows.len());
        match self.mode {
            Mode::Bar => Action::Expand,
            Mode::Compose => quick::hit(point),
            Mode::Summary => self.summary_hit(point),
            Mode::Receipt => {
                let [left, top, right, bottom] = RECEIPT_UNDO;
                match self.receipt.as_ref().and_then(|receipt| receipt.undo.as_ref()) {
                    Some(undo) if (left..right).contains(&point.0) && (top..bottom).contains(&point.1) => Action::Undo(undo.id.clone()),
                    Some(_) => Action::Collapse,
                    None => Action::Ignore,
                }
            }
            Mode::List if point.1 < HEADER && point.0 < 174 && !self.data.unhandled.is_empty() => {
                Action::Review
            }
            Mode::List if point.1 < header && self.data.focus.is_some() && self.data.unhandled.is_empty() => {
                let over = |area: [i32; 4]| (area[0] - 3..area[2] + 3).contains(&point.0) && (area[1]..area[3]).contains(&point.1);
                match FOCUS_CONTROLS.into_iter().position(over) {
                    Some(0) => Action::FocusToggle,
                    Some(_) => Action::FocusFinish,
                    None => Action::Drag,
                }
            }
            Mode::List if point.1 < header => Action::Drag,
            Mode::List => {
                let row = ((point.1 - header) / ROW) as usize;
                if let Some(Row::Settled(row)) = rows.get(row) {
                    if point.0 >= RESCHEDULE_START { Action::Undo(row.undo.id.clone()) } else { Action::Ignore }
                } else if let Some(Row::Open(task)) = rows.get(row) {
                    if point.0 < COMPLETE_END {
                        Action::Complete(task.id.clone(), task.version)
                    } else if let Some((_, choices)) = self.postponing.as_ref().filter(|(id, _)| *id == task.id) {
                        match postpone::chips(choices.len()).position(|[left, right]| (left..right).contains(&point.0)) {
                            Some(index) => choices.get(index).map_or_else(
                                || Action::Reschedule(task.id.clone()),
                                |when| Action::Move(task.id.clone(), task.version, *when),
                            ),
                            None => Action::Ignore,
                        }
                    } else if point.0 >= RESCHEDULE_START {
                        Action::Postpone(task.id.clone())
                    } else {
                        Action::Task(task.id.clone())
                    }
                } else if point.0 < WIDTH / 2 {
                    Action::NewTask
                } else {
                    Action::Open
                }
            }
            _ => Action::Open,
        }
    }

    pub fn summary_buttons(&self) -> Option<[Action; 4]> {
        let current = self.reminder.as_ref()?;
        let id = &current.id;
        let version = current.version;
        Some([
            Action::Complete(id.clone(), version),
            Action::Snooze(id.clone(), version, 10),
            Action::Snooze(id.clone(), version, 60),
            Action::Custom(id.clone(), version),
        ])
    }

    fn summary_hit(&self, point: Point) -> Action {
        let Some(current) = &self.reminder else {
            return Action::Ignore;
        };
        if point.1 < 44 && point.0 >= SUMMARY_CLOSE {
            return Action::Collapse;
        }
        if self.editing {
            return if point.1 >= SUMMARY_HEADER && point.0 >= SUBMIT_START {
                Action::Submit
            } else {
                Action::Ignore
            };
        }
        if point.1 < 44 && point.0 >= SUMMARY_NEXT && self.data.unhandled.len() > 1 {
            return Action::Next;
        }
        if point.1 < SUMMARY_HEADER {
            return Action::Task(current.id.clone());
        }
        let index = SUMMARY_ACTIONS
            .windows(2)
            .position(|pair| (pair[0]..pair[1]).contains(&point.0));
        index
            .and_then(|index| self.summary_buttons().map(|buttons| buttons[index].clone()))
            .unwrap_or(Action::Ignore)
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Point(pub i32, pub i32);

impl Point {
    fn along(self, side: Placement) -> i32 {
        match side {
            Placement::Top | Placement::Bottom => self.0,
            Placement::Left | Placement::Right => self.1,
        }
    }

    pub fn moved(self, start: Self, tolerance: i32) -> bool {
        (self.0 - start.0).abs().max((self.1 - start.1).abs()) > tolerance
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dock {
    pub side: Placement,
    pub offset: f64,
}

#[derive(Clone, Copy)]
pub struct Grip {
    pub side: Placement,
    shift_x: f64,
    shift_y: f64,
}

impl Grip {
    pub fn new(point: Point, bar: Bounds, side: Placement, scale: f64) -> Self {
        let capsule = [0, 1, 2].into_iter().any(|rows| {
            let (width, height) = Mode::Bar.size(side, rows);
            bar.width == px(width, scale) && bar.height == px(height, scale)
        });
        let center = if capsule && bar.contains(point, 0) {
            Point(bar.left + bar.width / 2, bar.top + bar.height / 2)
        } else {
            point
        };
        // It is carried without its time, so the pointer must still be on what is left.
        let (width, height) = Mode::Bar.size(side, 0);
        let within = |shift: i32, size: i32| {
            let half = f64::from(size) / 2.;
            (f64::from(shift) / scale).clamp(-half, half)
        };
        Self {
            side,
            shift_x: within(point.0 - center.0, width),
            shift_y: within(point.1 - center.1, height),
        }
    }

    pub fn floating(self, point: Point, scale: f64) -> Bounds {
        let (width, height) = Mode::Bar.size(self.side, 0);
        let width = px(width, scale);
        let height = px(height, scale);
        Bounds {
            left: point.0 - width / 2 - (self.shift_x * scale).round() as i32,
            top: point.1 - height / 2 - (self.shift_y * scale).round() as i32,
            width,
            height,
        }
    }

    pub fn release(self, work: Bounds, point: Point, scale: f64) -> Dock {
        let side = work.nearest(point, self.side);
        let bar = self.floating(point, scale);
        let center = if Mode::Bar.size(side, 0) == Mode::Bar.size(self.side, 0) {
            Point(bar.left + bar.width / 2, bar.top + bar.height / 2)
        } else {
            point
        };
        let center = f64::from(center.along(side));
        let (middle, travel) = work.track(side, scale);
        let offset = if travel > 0.0 {
            (0.5 + (center - middle) / travel).clamp(0.0, 1.0)
        } else {
            0.5
        };
        Dock { side, offset }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Bounds {
    pub left: i32,
    pub top: i32,
    pub width: i32,
    pub height: i32,
}

impl Bounds {
    pub fn keep_visible(
        mut self,
        point: Point,
        work: Self,
        displays: impl Iterator<Item = Self>,
    ) -> Self {
        let (mut left, mut right) = (work.left, work.left + work.width);
        let (mut top, mut bottom) = (work.top, work.top + work.height);
        for area in displays {
            if (area.top..area.top + area.height).contains(&point.1) {
                left = left.min(area.left);
                right = right.max(area.left + area.width);
            }
            if (area.left..area.left + area.width).contains(&point.0) {
                top = top.min(area.top);
                bottom = bottom.max(area.top + area.height);
            }
        }
        self.left = self.left.clamp(left, (right - self.width).max(left));
        self.top = self.top.clamp(top, (bottom - self.height).max(top));
        self
    }

    pub fn contains(self, point: Point, padding: i32) -> bool {
        point.0 >= self.left - padding
            && point.0 < self.left + self.width + padding
            && point.1 >= self.top - padding
            && point.1 < self.top + self.height + padding
    }

    fn nearest(self, point: Point, previous: Placement) -> Placement {
        let distances = [
            (point.1 - self.top, Placement::Top),
            (self.top + self.height - point.1, Placement::Bottom),
            (point.0 - self.left, Placement::Left),
            (self.left + self.width - point.0, Placement::Right),
        ];
        distances
            .into_iter()
            .min_by_key(|&(distance, side)| (distance, side != previous))
            .unwrap()
            .1
    }

    fn track(self, side: Placement, scale: f64) -> (f64, f64) {
        let (start, length) = match side {
            Placement::Top | Placement::Bottom => (self.left, self.width),
            Placement::Left | Placement::Right => (self.top, self.height),
        };
        let travel = (length - px(BAR_LENGTH, scale) - 2 * px(GAP, scale)).max(0);
        (
            f64::from(start) + f64::from(length) * 0.5,
            f64::from(travel),
        )
    }

    pub fn dock(self, dock: Dock, mode: Mode, rows: usize, scale: f64) -> Self {
        let (width, height) = mode.size(dock.side, rows);
        self.anchor(dock, px(width, scale), px(height, scale), scale)
    }

    pub fn anchor(self, dock: Dock, width: i32, height: i32, scale: f64) -> Self {
        let width = width.clamp(1, self.width);
        let height = height.clamp(1, self.height);
        let gap = px(GAP, scale);
        let (middle, travel) = self.track(dock.side, scale);
        let center = middle + (dock.offset - 0.5) * travel;
        let along = |start: i32, length: i32, size: i32| {
            let margin = gap.min((length - size) / 2);
            let position = (center - f64::from(size) * 0.5).round() as i32;
            position.clamp(start + margin, start + length - size - margin)
        };
        let left = match dock.side {
            Placement::Left => self.left + gap.min(self.width - width),
            Placement::Right => self.left + (self.width - width - gap).max(0),
            _ => along(self.left, self.width, width),
        };
        let top = match dock.side {
            Placement::Top => self.top + gap.min(self.height - height),
            Placement::Bottom => self.top + (self.height - height - gap).max(0),
            _ => along(self.top, self.height, height),
        };
        Self {
            left,
            top,
            width,
            height,
        }
    }

    pub fn inside(self, point: Point, radius: f32) -> bool {
        if !self.contains(point, 0) {
            return false;
        }
        let inset = radius.min(self.width.min(self.height) as f32 * 0.5);
        let horizontal = (point.0 - self.left).min(self.left + self.width - point.0 - 1);
        let vertical = (point.1 - self.top).min(self.top + self.height - point.1 - 1);
        (inset - horizontal as f32 - 0.5).max(0.0).powi(2)
            + (inset - vertical as f32 - 0.5).max(0.0).powi(2)
            <= inset.powi(2)
    }
}

pub fn px(value: i32, scale: f64) -> i32 {
    (f64::from(value) * scale).round() as i32
}

#[cfg(test)]
#[path = "tests.rs"]
pub(super) mod tests;
