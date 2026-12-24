//! Dates and times as people type them: `tomorrow 09:00`, `+30m`, `周一`.

use crate::args::Parsed;
use serde_json::{json, Value};
use todocue_server::core::{
    input,
    time::{add_days, iso, ms},
    Error, Result,
};

pub fn weekdays(text: &str) -> Result<Vec<i64>> {
    const NAMES: [(&[&str], i64); 7] = [
        (&["mon", "monday", "周一"], 1),
        (&["tue", "tuesday", "周二"], 2),
        (&["wed", "wednesday", "周三"], 3),
        (&["thu", "thursday", "周四"], 4),
        (&["fri", "friday", "周五"], 5),
        (&["sat", "saturday", "周六"], 6),
        (&["sun", "sunday", "周日", "周天"], 7),
    ];
    text.split(|c: char| c == ',' || c.is_whitespace())
        .filter(|word| !word.is_empty())
        .map(|word| {
            let number = word.parse().ok().filter(|day| word.len() == 1 && (1..=7).contains(day));
            let lower = word.to_lowercase();
            number
                .or_else(|| NAMES.iter().find(|(names, _)| names.contains(&lower.as_str())).map(|(_, day)| *day))
                .ok_or_else(|| Error::validation(format!("unknown weekday: {word}")))
        })
        .collect()
}

const REPEATS: [&str; 6] = ["daily", "weekly", "monthly", "yearly", "workday", "interval"];

/// The rule `--repeat` and its companions describe; nothing without `--repeat`.
pub fn repeat(p: &Parsed) -> Result<Option<Value>> {
    let kind = p.get("repeat");
    if kind.is_some_and(|kind| !REPEATS.contains(&kind)) {
        return Err(Error::validation(format!("--repeat must be one of {}", REPEATS.join(", "))));
    }
    let is = |kinds: &[&str]| kind.is_some_and(|kind| kinds.contains(&kind));
    for (option, kinds, with) in
        [("weekdays", &["weekly"][..], "weekly"), ("on", &["monthly", "yearly"], "monthly or yearly"), ("every", &["interval"], "interval")]
    {
        if p.has(option) && !is(kinds) {
            return Err(Error::validation(format!("--{option} requires --repeat {with}")));
        }
    }
    let number = |text: &str, digits: usize| {
        text.parse::<i64>().ok().filter(|_| text.len() <= digits && text.bytes().all(|b| b.is_ascii_digit()))
    };
    let on = p.get("on").unwrap_or("");
    Ok(Some(match kind {
        None => return Ok(None),
        Some("weekly") => json!({ "kind": "weekly", "weekdays": weekdays(p.get("weekdays").unwrap_or(""))? }),
        Some("monthly") => match number(on, 2) {
            Some(day) => json!({ "kind": "monthly", "day": day }),
            None => return Err(Error::validation("--repeat monthly needs --on <day>, 1 to 31")),
        },
        Some("yearly") => match on.split_once('-').and_then(|(month, day)| number(month, 2).zip(number(day, 2))) {
            Some((month, day)) => json!({ "kind": "yearly", "month": month, "day": day }),
            None => return Err(Error::validation("--repeat yearly needs --on <MM-DD>")),
        },
        Some("interval") => match number(p.get("every").unwrap_or(""), 3) {
            Some(days) => json!({ "kind": "interval", "days": days }),
            None => return Err(Error::validation("--repeat interval needs --every <days>, 2 to 365")),
        },
        Some(kind) => json!({ "kind": kind }),
    }))
}

/// `+3d` → 3
fn ahead(text: &str, units: &[&str]) -> Option<(i64, String)> {
    let rest = text.strip_prefix('+')?;
    let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
    let (count, unit) = (rest[..digits].parse().ok()?, rest[digits..].trim_start().to_lowercase());
    units.contains(&unit.as_str()).then_some((count, unit))
}

/// `today`, `tomorrow`, `yesterday`, `+Nd` or `YYYY-MM-DD`.
pub fn date(text: &str, context: &Value) -> Result<String> {
    let today = context["today"].as_str().unwrap_or_default();
    let word = text.trim().to_lowercase();
    Ok(match word.as_str() {
        "today" | "今天" => today.into(),
        "tomorrow" | "明天" => add_days(today, 1),
        "yesterday" | "昨天" => add_days(today, -1),
        _ => match ahead(&word, &["d"]) {
            Some((days, _)) if !word.contains(' ') => add_days(today, days),
            _ if input::date(&Value::String(word.clone())).is_ok() => word,
            _ => {
                return Err(Error::validation(format!("invalid date: {text} (use YYYY-MM-DD, today, tomorrow, +Nd)")));
            }
        },
    })
}

/// `9:05` → `09:05`
fn clock(text: &str) -> Option<String> {
    let (hour, minute) = text.split_once(':')?;
    let padded = format!("{hour:0>2}:{minute}");
    (!hour.is_empty() && input::clock(&Value::String(padded.clone())).is_ok()).then_some(padded)
}

/// `HH:mm` (today), `tomorrow 09:00`, `YYYY-MM-DD HH:mm`, `+30m`, `+2h` or ISO. A local time is left
/// for the runtime to read in its timezone.
pub fn instant(text: &str, context: &Value) -> Result<String> {
    let word = text.trim();
    if let Some((count, unit)) = ahead(word, &["m", "min", "h", "d"]) {
        let unit = match unit.as_str() {
            "h" => 3_600_000,
            "d" => 86_400_000,
            _ => 60_000,
        };
        return Ok(iso(context["now"].as_str().and_then(ms).unwrap_or(0) + count * unit));
    }
    if let Some(clock) = clock(word) {
        return Ok(format!("{}T{clock}:00", context["today"].as_str().unwrap_or_default()));
    }
    if let Some((day, time)) = word.split_once(char::is_whitespace) {
        if let Some(clock) = clock(time.trim_start()) {
            return Ok(format!("{}T{clock}:00", date(day, context)?));
        }
    }
    if word.get(..10).is_some_and(|day| input::date(&day.into()).is_ok()) && word[10..].starts_with('T') {
        return Ok(word.into());
    }
    Err(Error::validation(format!(
        "invalid time: {text} (use HH:mm, \"tomorrow 09:00\", \"YYYY-MM-DD HH:mm\", +30m, or ISO)"
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    // The cases of packages/cli/test/cli.test.ts.
    #[test]
    fn reads_what_people_type() {
        let context = json!({ "now": "2026-09-07T01:00:00.000Z", "today": "2026-09-07" });
        for (text, want) in [("today", "2026-09-07"), ("tomorrow", "2026-09-08"), ("+3d", "2026-09-10"), ("2026-10-01", "2026-10-01"), ("昨天", "2026-09-06")] {
            assert_eq!(date(text, &context).unwrap(), want);
        }
        for (text, want) in [
            ("17:30", "2026-09-07T17:30:00"),
            ("tomorrow 9:05", "2026-09-08T09:05:00"),
            ("2026-09-09 08:00", "2026-09-09T08:00:00"),
            ("+30m", "2026-09-07T01:30:00.000Z"),
            ("+2h", "2026-09-07T03:00:00.000Z"),
            ("+1 D", "2026-09-08T01:00:00.000Z"),
            ("2026-09-07T10:00:00+08:00", "2026-09-07T10:00:00+08:00"),
        ] {
            assert_eq!(instant(text, &context).unwrap(), want);
        }
        assert!(date("next week", &context).is_err() && instant("25:00", &context).is_err() && instant("soon", &context).is_err());
        assert_eq!(weekdays("mon,wed,fri").unwrap(), [1, 3, 5]);
        assert_eq!(weekdays("周一 周日").unwrap(), [1, 7]);
        assert!(weekdays("someday").is_err() && weekdays("8").is_err());
    }
}
