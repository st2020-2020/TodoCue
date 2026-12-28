//! Putting a task off from its row in the list: the moments offered and what each one writes. The
//! panel offers the same by the same rules (`postpone.ts`): the reminder goes along, a deadline of
//! today or earlier moves to the new day, and one on a later day stays.
use super::model::utc_ms;
use jiff::{
    civil::{Date, DateTime, Weekday},
    tz::TimeZone,
    Timestamp, ToSpan, Zoned,
};
use serde_json::{json, Value};

const EVENING: i8 = 20;
/// The row's words end here and its choices begin.
const START: i32 = 48;
const END: i32 = 346;
const MORE: i32 = 44;
const BETWEEN: i32 = 6;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum When {
    /// In about two hours, on the half hour.
    Later,
    Tonight,
    Tomorrow,
    Monday,
}

/// What was picked and, for later today, the minute of the day.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moved {
    pub when: When,
    pub clock: Option<u16>,
    pub deadline: Deadline,
}

impl Moved {
    /// It is no longer one of today's tasks.
    pub fn leaves(self) -> bool {
        matches!(self.when, When::Tomorrow | When::Monday)
    }
}

/// What became of the deadline, where that is worth saying.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Deadline {
    Fine,
    Moved,
    Missed,
}

/// When a task is planned, due and calls.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Plan {
    zone: String,
    scheduled_at: Option<u64>,
    scheduled_date: Option<String>,
    reminder_at: Option<u64>,
    due_at: Option<u64>,
    due_date: Option<String>,
}

impl Plan {
    pub fn read(task: &Value, zone: &str) -> Self {
        let day = |key: &str| task[key].as_str().map(str::to_owned);
        Self {
            zone: task["timezone"].as_str().unwrap_or(zone).to_owned(),
            scheduled_at: utc_ms(&task["scheduledAt"]),
            scheduled_date: day("scheduledDate"),
            reminder_at: utc_ms(&task["reminderAt"]),
            due_at: utc_ms(&task["dueAt"]),
            due_date: day("dueDate"),
        }
    }
}

/// The fields that put a task back to this plan. A reminder that has already gone off stays gone.
pub fn restore(plan: &Plan, now: u64) -> Value {
    let at = |ms: Option<u64>| ms.and_then(|ms| Timestamp::from_millisecond(ms as i64).ok()).map(|at| at.to_string());
    json!({ "timezone": plan.zone, "scheduledDate": plan.scheduled_date, "scheduledAt": at(plan.scheduled_at),
        "dueDate": plan.due_date, "dueAt": at(plan.due_at), "reminderAt": at(plan.reminder_at.filter(|at| *at > now)) })
}

fn local(ms: u64, zone: &TimeZone) -> Option<Zoned> {
    Some(Timestamp::from_millisecond(ms.try_into().ok()?).ok()?.to_zoned(zone.clone()))
}

fn later(now: &Zoned) -> Option<DateTime> {
    let soon = now.datetime().checked_add(2.hours()).ok()?;
    let wait = i64::from((30 - soon.minute() % 30) % 30);
    let time = soon.with().second(0).subsec_nanosecond(0).build().ok()?.checked_add(wait.minutes()).ok()?;
    (time.date() == now.date() && time.hour() < 22).then_some(time)
}

/// Up to three, nearest first: tonight, or a little later once it is evening; tomorrow; Monday.
pub fn choices(now: u64, zone: &str) -> Vec<When> {
    let Some(now) = TimeZone::get(zone).ok().and_then(|zone| local(now, &zone)) else {
        return Vec::new();
    };
    let today = if now.hour() < 18 {
        Some(When::Tonight)
    } else {
        later(&now).map(|_| When::Later)
    };
    // On a Sunday tomorrow is Monday.
    let monday = (now.weekday() != Weekday::Sunday).then_some(When::Monday);
    today.into_iter().chain([When::Tomorrow]).chain(monday).collect()
}

/// Where the choices stand in the row, and after them the one that opens the panel's calendar.
pub fn chips(count: usize) -> impl Iterator<Item = [i32; 2]> {
    let count = count as i32;
    let width = (END - START - MORE - BETWEEN * count) / count.max(1);
    (0..=count).map(move |index| {
        let left = START + index * (width + BETWEEN);
        [left, if index == count { END } else { left + width }]
    })
}

/// The change to write, and what to say about it.
pub fn change(plan: &Plan, when: When, today: &str, now: u64) -> Option<(Value, Moved)> {
    let zone = TimeZone::get(&plan.zone).ok()?;
    let clock = local(now, &zone)?;
    let start: Date = today.parse().ok()?;
    let day = match when {
        When::Later | When::Tonight => start,
        When::Tomorrow => start.tomorrow().ok()?,
        When::Monday => start.nth_weekday(1, Weekday::Monday).ok()?,
    };
    let instant = |time: DateTime| Some(time.to_zoned(zone.clone()).ok()?.timestamp());
    let own = |ms: Option<u64>| ms.and_then(|ms| local(ms, &zone));
    let parsed = |day: &Option<String>| day.as_ref().and_then(|day| day.parse::<Date>().ok());
    let due = parsed(&plan.due_date).or_else(|| own(plan.due_at).map(|at| at.date()));
    let overdue = match plan.due_at {
        Some(at) => at < now,
        None => due.is_some_and(|due| due < start),
    };
    let time = match when {
        When::Later => Some(later(&clock)?),
        When::Tonight => Some(start.at(EVENING, 0, 0, 0)),
        _ => None,
    };
    let mut body = json!({ "timezone": plan.zone });
    if let Some(time) = time {
        let at = instant(time)?.to_string();
        body["scheduledDate"] = Value::Null;
        body["scheduledAt"] = json!(at);
        body["reminderAt"] = json!(at);
    } else {
        let scheduled = own(plan.scheduled_at);
        let reminder = own(plan.reminder_at);
        let from = parsed(&plan.scheduled_date)
            .or_else(|| scheduled.as_ref().map(Zoned::date))
            .or(due)
            .or_else(|| reminder.as_ref().map(Zoned::date))
            .unwrap_or(day);
        body["scheduledDate"] = if scheduled.is_some() { Value::Null } else { json!(day.to_string()) };
        body["scheduledAt"] = match &scheduled {
            Some(at) => json!(instant(day.to_datetime(at.time()))?.to_string()),
            None => Value::Null,
        };
        if let Some(at) = reminder.filter(|_| from != day) {
            let moved = instant(at.datetime().checked_add(from.until(day).ok()?).ok()?)?;
            body["reminderAt"] = if moved.as_millisecond() > now as i64 { json!(moved.to_string()) } else { Value::Null };
        }
    }
    // Left on today, it would keep the task in today's list.
    let deadline = if day > start && due.is_some_and(|due| due <= start) {
        Deadline::Moved
    } else if !overdue && due.is_some_and(|due| due < day) {
        Deadline::Missed
    } else {
        Deadline::Fine
    };
    if overdue || deadline == Deadline::Moved {
        body["dueDate"] = json!(day.to_string());
        body["dueAt"] = Value::Null;
    }
    let clock = time.map(|time| time.hour() as u16 * 60 + time.minute() as u16);
    Some((body, Moved { when, clock, deadline }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 2026-12-24 is a Thursday; 14:10 in Shanghai.
    const NOW: u64 = 1_798_092_600_000;
    const TODAY: &str = "2026-12-24";

    fn plan(task: Value) -> Plan {
        Plan::read(&task, "Asia/Shanghai")
    }
    fn at(hours: u64) -> u64 {
        NOW + hours * 3_600_000
    }

    #[test]
    fn offers_what_still_makes_sense_and_places_it_in_the_row() {
        use When::*;
        let offered = |now| choices(now, "Asia/Shanghai");
        assert_eq!(offered(NOW), [Tonight, Tomorrow, Monday]);
        assert_eq!(offered(at(5)), [Later, Tomorrow, Monday], "19:10");
        assert_eq!(offered(at(8)), [Tomorrow, Monday], "22:10");
        assert_eq!(offered(at(3 * 24)), [Tonight, Tomorrow], "Sunday");
        assert!(choices(NOW, "Nowhere/Land").is_empty());
        for count in 1..=3 {
            let chips: Vec<_> = chips(count).collect();
            assert_eq!(chips.len(), count + 1);
            assert_eq!((chips[0][0], chips[count][1]), (START, END));
            assert!(chips.windows(2).all(|pair| pair[1][0] - pair[0][1] == BETWEEN));
            assert!(chips.iter().all(|[left, right]| right - left >= 40));
        }
    }

    #[test]
    fn later_today_calls_at_that_time_and_a_passed_deadline_is_no_longer_one() {
        let late = plan(json!({"scheduledDate":"2026-12-22","dueDate":"2026-12-22"}));
        let (body, moved) = change(&late, When::Tonight, TODAY, NOW).unwrap();
        assert_eq!(body, json!({"timezone":"Asia/Shanghai","scheduledDate":null,"scheduledAt":"2026-12-24T12:00:00Z","reminderAt":"2026-12-24T12:00:00Z","dueDate":TODAY,"dueAt":null}));
        assert_eq!(moved, Moved { when: When::Tonight, clock: Some(1200), deadline: Deadline::Fine });
        // 19:10 and about two hours: half past nine.
        let (body, moved) = change(&plan(json!({})), When::Later, TODAY, at(5)).unwrap();
        assert_eq!((body["scheduledAt"].as_str(), moved.clock), (Some("2026-12-24T13:30:00Z"), Some(21 * 60 + 30)));
        assert!(change(&plan(json!({})), When::Later, TODAY, at(8)).is_none());
    }

    #[test]
    fn another_day_keeps_the_time_takes_the_reminder_along_and_leaves_a_later_deadline() {
        let task = plan(json!({"scheduledAt":"2026-12-24T06:30:00.000Z","reminderAt":"2026-12-24T06:20:00.000Z","dueDate":"2026-12-31"}));
        let (body, moved) = change(&task, When::Monday, TODAY, NOW).unwrap();
        assert_eq!(body, json!({"timezone":"Asia/Shanghai","scheduledDate":null,"scheduledAt":"2026-12-28T06:30:00Z","reminderAt":"2026-12-28T06:20:00Z"}));
        assert!(moved.leaves() && moved.deadline == Deadline::Fine);
        // Late by two days: everything moves to tomorrow, the reminder by three days.
        let task = plan(json!({"scheduledDate":"2026-12-22","reminderAt":"2026-12-22T01:00:00.000Z","dueDate":"2026-12-22"}));
        let (body, moved) = change(&task, When::Tomorrow, TODAY, NOW).unwrap();
        assert_eq!((&body["scheduledDate"], &body["reminderAt"], &body["dueDate"]), (&json!("2026-12-25"), &json!("2026-12-25T01:00:00Z"), &json!("2026-12-25")));
        assert_eq!(moved.deadline, Deadline::Moved);
        // Due today, by the day or by the hour, the deadline goes along to another day only.
        for due in [json!({"dueDate":TODAY}), json!({"dueAt":"2026-12-24T15:50:00.000Z"})] {
            let (body, moved) = change(&plan(due.clone()), When::Tomorrow, TODAY, NOW).unwrap();
            assert_eq!((&body["dueDate"], &body["dueAt"], moved.deadline), (&json!("2026-12-25"), &Value::Null, Deadline::Moved));
            let (body, moved) = change(&plan(due), When::Tonight, TODAY, NOW).unwrap();
            assert!(body.get("dueDate").is_none() && moved.deadline == Deadline::Fine);
        }
        // Due on Saturday it is back in the list then, and Monday is past it.
        let (body, moved) = change(&plan(json!({"dueDate":"2026-12-26"})), When::Monday, TODAY, NOW).unwrap();
        assert!(body.get("dueDate").is_none() && moved.deadline == Deadline::Missed);
    }
}
