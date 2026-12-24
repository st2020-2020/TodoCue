//! Instants are ISO-8601 UTC strings with milliseconds; calendar dates are `YYYY-MM-DD` in a task's
//! timezone. Both sort correctly as text, which the queries and the ordering rely on.

use crate::error::{Error, Result};
use jiff::{
    civil::{Date, DateTime, Time},
    tz::{Offset, TimeZone},
    Timestamp, ToSpan,
};
use serde_json::json;
use std::{cell::RefCell, collections::HashMap};

pub const MINUTE_MS: i64 = 60_000;
pub const HOUR_MS: i64 = 3_600_000;
pub const DAY_MS: i64 = 24 * HOUR_MS;

pub trait Clock: Send {
    fn now_ms(&self) -> i64;
}
pub struct SystemClock;
impl Clock for SystemClock {
    fn now_ms(&self) -> i64 {
        Timestamp::now().as_millisecond()
    }
}

pub fn iso(ms: i64) -> String {
    let time = Timestamp::from_millisecond(ms).unwrap_or(Timestamp::UNIX_EPOCH);
    let civil = Offset::UTC.to_datetime(time);
    format!(
        "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}.{:03}Z",
        civil.year(),
        civil.month(),
        civil.day(),
        civil.hour(),
        civil.minute(),
        civil.second(),
        civil.millisecond()
    )
}

/// Milliseconds of a stored instant. Stored instants are always ours, so a bad one is `None`.
pub fn ms(instant: &str) -> Option<i64> {
    parse_iso(instant, &TimeZone::UTC).map(|time| time.as_millisecond())
}

thread_local! {
    static ZONES: RefCell<HashMap<String, Option<TimeZone>>> = RefCell::new(HashMap::new());
}

/// An IANA zone, `UTC`/`GMT`, or a fixed `UTC+8` / `UTC-03:30`.
pub fn zone(name: &str) -> Option<TimeZone> {
    ZONES.with(|zones| {
        if let Some(found) = zones.borrow().get(name) {
            return found.clone();
        }
        let lower = name.to_ascii_lowercase();
        let found = if lower == "utc" || lower == "gmt" {
            Some(TimeZone::UTC)
        } else if let Some(rest) = lower.strip_prefix("utc") {
            fixed_offset(rest)
        } else if name.is_empty() {
            None
        } else {
            TimeZone::get(name).ok()
        };
        zones.borrow_mut().insert(name.to_string(), found.clone());
        found
    })
}

fn fixed_offset(text: &str) -> Option<TimeZone> {
    let (sign, digits) = match text.as_bytes().first()? {
        b'+' => (1, &text[1..]),
        b'-' => (-1, &text[1..]),
        _ => return None,
    };
    let (hours, minutes) = digits.split_once(':').unwrap_or((digits, "0"));
    if hours.is_empty() || hours.len() > 2 || minutes.len() > 2 {
        return None;
    }
    let seconds = sign * (hours.parse::<i32>().ok()? * 3600 + minutes.parse::<i32>().ok()? * 60);
    Offset::from_seconds(seconds).ok().map(TimeZone::fixed)
}

fn zone_or_utc(name: &str) -> TimeZone {
    zone(name).unwrap_or(TimeZone::UTC)
}

pub fn assert_timezone(name: &str) -> Result<String> {
    zone(name)
        .map(|_| name.to_string())
        .ok_or_else(|| Error::validation(format!("invalid timezone: {name}")).with(json!({ "timezone": name })))
}

pub fn system_timezone() -> String {
    TimeZone::system()
        .iana_name()
        .filter(|name| zone(name).is_some())
        .unwrap_or("UTC")
        .to_string()
}

fn digits(text: &str, length: usize) -> Option<(i32, &str)> {
    let head = text.get(..length)?;
    head.bytes().all(|b| b.is_ascii_digit()).then_some(())?;
    Some((head.parse().ok()?, &text[length..]))
}

/// ISO date-time, extended or basic, with an optional offset; without one it is local to `tz`.
fn parse_iso(text: &str, tz: &TimeZone) -> Option<Timestamp> {
    let (year, rest) = digits(text, 4)?;
    let extended = rest.starts_with('-');
    let (month, rest) = digits(rest.strip_prefix('-').unwrap_or(rest), 2)?;
    let (day, mut rest) = digits(if extended { rest.strip_prefix('-')? } else { rest }, 2)?;
    let date = Date::new(year as i16, month as i8, day as i8).ok()?;
    let (mut hour, mut minute, mut second, mut milli) = (0, 0, 0, 0);
    let mut offset = None;
    if !rest.is_empty() {
        (hour, rest) = digits(rest.strip_prefix('T')?, 2)?;
        for part in [&mut minute, &mut second] {
            let tail = rest.strip_prefix(':').unwrap_or(rest);
            match digits(tail, 2) {
                Some((value, tail)) => (*part, rest) = (value, tail),
                None if tail.len() == rest.len() => break,
                None => return None,
            }
        }
        if let Some(fraction) = rest.strip_prefix(['.', ',']) {
            let length = fraction.bytes().take_while(u8::is_ascii_digit).count();
            if length == 0 {
                return None;
            }
            milli = format!("{:0<3}", &fraction[..length])[..3].parse().ok()?;
            rest = &fraction[length..];
        }
        if rest.eq_ignore_ascii_case("z") {
            offset = Some(0);
        } else if let Some(tail) = rest.strip_prefix(['+', '-']) {
            let (hours, tail) = digits(tail, 2)?;
            let minutes = match tail.strip_prefix(':').unwrap_or(tail) {
                "" => 0,
                tail => digits(tail, 2).filter(|(_, end)| end.is_empty())?.0,
            };
            offset = Some((hours * 3600 + minutes * 60) * if rest.starts_with('-') { -1 } else { 1 });
        } else if !rest.is_empty() {
            return None;
        }
    }
    let next_day = hour == 24 && minute == 0 && second == 0 && milli == 0;
    let time = Time::new(if next_day { 0 } else { hour as i8 }, minute as i8, second as i8, milli * 1_000_000).ok()?;
    let mut local = date.to_datetime(time);
    if next_day {
        local = local.checked_add(1.day()).ok()?;
    }
    match offset {
        Some(seconds) => Offset::from_seconds(seconds).ok()?.to_timestamp(local).ok(),
        None => Some(tz.to_ambiguous_timestamp(local).compatible().ok()?),
    }
}

/// Parse an instant from input: an explicit offset is used as given, otherwise it is local to `tz`.
pub fn parse_instant(input: &str, tz: &str, field: &str) -> Result<String> {
    let text = input.trim();
    let zone = zone_or_utc(tz);
    parse_iso(text, &zone)
        .or_else(|| parse_iso(&text.replacen(' ', "T", 1), &zone))
        .map(|time| iso(time.as_millisecond()))
        .ok_or_else(|| {
            Error::validation(format!("invalid {field}: {input}")).with(json!({ "field": field, "value": input }))
        })
}

fn civil(at_ms: i64, tz: &str) -> DateTime {
    let time = Timestamp::from_millisecond(at_ms).unwrap_or(Timestamp::UNIX_EPOCH);
    zone_or_utc(tz).to_datetime(time)
}

fn date_text(date: Date) -> String {
    format!("{:04}-{:02}-{:02}", date.year(), date.month(), date.day())
}

pub fn local_date(at_ms: i64, tz: &str) -> String {
    date_text(civil(at_ms, tz).date())
}
pub fn local_date_of(instant: &str, tz: &str) -> String {
    local_date(ms(instant).unwrap_or(0), tz)
}

/// Local ISO date-time without an offset; milliseconds only when there are any.
pub fn local_iso(at_ms: i64, tz: &str) -> String {
    let c = civil(at_ms, tz);
    let base = format!("{}T{:02}:{:02}:{:02}", date_text(c.date()), c.hour(), c.minute(), c.second());
    if c.millisecond() == 0 { base } else { format!("{base}.{:03}", c.millisecond()) }
}

pub fn local_time(at_ms: i64, tz: &str) -> String {
    let c = civil(at_ms, tz);
    format!("{:02}:{:02}", c.hour(), c.minute())
}
pub fn local_time_of(instant: &str, tz: &str) -> String {
    local_time(ms(instant).unwrap_or(0), tz)
}
pub fn local_time_exact(instant: &str, tz: &str) -> String {
    let c = civil(ms(instant).unwrap_or(0), tz);
    format!("{:02}:{:02}:{:02}.{:03}", c.hour(), c.minute(), c.second(), c.millisecond())
}
/// `9月7日 14:30`
pub fn month_day_time(instant: &str, tz: &str) -> String {
    let c = civil(ms(instant).unwrap_or(0), tz);
    format!("{}月{}日 {:02}:{:02}", c.month(), c.day(), c.hour(), c.minute())
}

fn date_of(date: &str) -> Option<Date> {
    let bytes = date.as_bytes();
    if bytes.len() != 10 || bytes[4] != b'-' || bytes[7] != b'-' {
        return None;
    }
    let (year, _) = digits(date, 4)?;
    let (month, _) = digits(&date[5..], 2)?;
    let (day, _) = digits(&date[8..], 2)?;
    Date::new(year as i16, month as i8, day as i8).ok()
}
pub fn valid_date(date: &str) -> bool {
    date_of(date).is_some()
}
pub fn assert_date(date: &str, field: &str) -> Result<String> {
    date_of(date).map(date_text).ok_or_else(|| {
        Error::validation(format!("invalid {field}: {date}")).with(json!({ "field": field, "value": date }))
    })
}

/// ISO weekday, 1 = Monday … 7 = Sunday.
pub fn weekday(date: &str) -> i64 {
    date_of(date).map_or(1, |date| date.weekday().to_monday_one_offset() as i64)
}
pub fn add_days(date: &str, days: i64) -> String {
    date_of(date)
        .and_then(|value| value.checked_add(days.days()).ok())
        .map_or_else(|| date.to_string(), date_text)
}

/// Whole days from one date to another.
pub fn days_between(from: &str, to: &str) -> i64 {
    date_of(from).zip(date_of(to)).and_then(|(from, to)| from.until(to).ok()).map_or(0, |span| i64::from(span.get_days()))
}

/// A local date and `HH:mm` as an instant. A time skipped by a clock change moves forward to the
/// next valid one; a repeated time means its first occurrence.
pub fn local_to_ms(date: &str, time: &str, tz: &str) -> Result<i64> {
    let day = date_of(date).ok_or_else(|| Error::validation(format!("invalid date: {date}")))?;
    let (hour, minute) = time.split_once(':').unwrap_or((time, "0"));
    let (hour, minute) = (hour.parse::<i64>().unwrap_or(0), minute.parse::<i64>().unwrap_or(0));
    let local = day
        .to_datetime(Time::midnight())
        .checked_add(hour.hours().minutes(minute))
        .map_err(|error| Error::internal(error.to_string()))?;
    zone_or_utc(tz)
        .to_ambiguous_timestamp(local)
        .compatible()
        .map(|time| time.as_millisecond())
        .map_err(|error| Error::internal(error.to_string()))
}
pub fn local_to_utc(date: &str, time: &str, tz: &str) -> Result<String> {
    local_to_ms(date, time, tz).map(iso)
}
pub fn start_of_day(date: &str, tz: &str) -> Result<String> {
    local_to_utc(date, "00:00", tz)
}
/// Exclusive: the start of the next local day.
pub fn end_of_day(date: &str, tz: &str) -> Result<String> {
    start_of_day(&add_days(date, 1), tz)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn instants_use_their_offset_or_the_given_zone() {
        let at = |text: &str, tz: &str| parse_instant(text, tz, "x").unwrap();
        assert_eq!(at("2026-09-07T10:00:00", "Asia/Shanghai"), "2026-09-07T02:00:00.000Z");
        assert_eq!(at("2026-09-07T09:50", "Asia/Shanghai"), "2026-09-07T01:50:00.000Z");
        assert_eq!(at("2026-09-07 09:50", "Asia/Shanghai"), "2026-09-07T01:50:00.000Z");
        assert_eq!(at("2026-09-07", "Asia/Shanghai"), "2026-09-06T16:00:00.000Z");
        assert_eq!(at("2026-09-07T10:00:00.1234+02:00", "Asia/Shanghai"), "2026-09-07T08:00:00.123Z");
        assert_eq!(at("2026-09-07T10:00-0330", "UTC"), "2026-09-07T13:30:00.000Z");
        assert_eq!(at("2026-09-07T24:00Z", "UTC"), "2026-09-08T00:00:00.000Z");
        for bad in ["2026-13-01T10:00", "2026-02-30", "tomorrow..", "2026-09-07T25:00", "2026-09-07T10:00 foo"] {
            assert!(parse_instant(bad, "UTC", "x").is_err(), "{bad}");
        }
    }

    #[test]
    fn clock_changes_move_forward_or_take_the_first_occurrence() {
        // 02:30 does not exist on 2026-03-08 in New York; 01:30 happens twice on 2026-11-01.
        assert_eq!(local_to_utc("2026-03-08", "02:30", "America/New_York").unwrap(), "2026-03-08T07:30:00.000Z");
        assert_eq!(local_to_utc("2026-11-01", "01:30", "America/New_York").unwrap(), "2026-11-01T05:30:00.000Z");
    }

    #[test]
    fn zones_and_dates() {
        assert!(zone("Asia/Shanghai").is_some() && zone("UTC+8").is_some() && zone("Mars/Base").is_none());
        assert_eq!(weekday("2026-09-07"), 1);
        assert_eq!(add_days("2026-02-28", 1), "2026-03-01");
        assert_eq!(local_iso(0, "UTC"), "1970-01-01T00:00:00");
        assert!(!valid_date("2026-2-3") && !valid_date("2026-02-30"));
    }
}

/// A wall-clock minute of a day: `None` when a clock change skips it, the first one when repeated.
/// Minute 1440 is the start of the next day.
pub(crate) fn wall_ms(date: &str, minute: i64, tz: &str) -> Option<i64> {
    if minute == 1440 {
        return local_to_ms(&add_days(date, 1), "00:00", tz).ok();
    }
    let at = local_to_ms(date, &format!("{}:{}", minute / 60, minute % 60), tz).ok()?;
    (minute_of(at, tz) == minute).then_some(at)
}
/// Minutes since local midnight on the clock.
pub(crate) fn minute_of(at_ms: i64, tz: &str) -> i64 {
    let c = civil(at_ms, tz);
    i64::from(c.hour()) * 60 + i64::from(c.minute())
}
