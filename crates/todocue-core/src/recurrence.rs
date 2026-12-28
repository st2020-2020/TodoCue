//! When a repeating task happens. The same rules as `packages/shared/src/recurrence.ts`, and the same
//! table of mainland China's public holidays and make-up workdays.

use crate::{model::Rule, time};
use serde::Deserialize;
use std::{collections::HashMap, sync::OnceLock};

#[derive(Deserialize)]
struct Year {
    /// `MM-DD/MM-DD`, first and last day off.
    off: Vec<String>,
    work: Vec<String>,
}
fn years() -> &'static HashMap<String, Year> {
    static YEARS: OnceLock<HashMap<String, Year>> = OnceLock::new();
    YEARS.get_or_init(|| {
        serde_json::from_str(include_str!("../../../packages/shared/src/holidays.json")).expect("the holiday table is valid")
    })
}

/// Years without a table count Monday to Friday.
pub fn is_workday(date: &str) -> bool {
    let (year, day) = date.split_at(4);
    let day = &day[1..];
    if let Some(year) = years().get(year) {
        if year.work.iter().any(|work| work == day) {
            return true;
        }
        if year.off.iter().any(|range| day >= &range[..5] && day <= &range[6..]) {
            return false;
        }
    }
    time::weekday(date) <= 5
}

fn days_in_month(year: i64, month: i64) -> i64 {
    match month {
        2 if year % 4 == 0 && (year % 100 != 0 || year % 400 == 0) => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    }
}
fn parts(date: &str) -> (i64, i64, i64) {
    let number = |range: std::ops::Range<usize>| date.get(range).and_then(|text| text.parse().ok()).unwrap_or(0);
    (number(0..4), number(5..7), number(8..10))
}

/// `start` anchors rules that count days; a month without the wanted day uses its last one.
pub fn occurs_on(rule: &Rule, start: &str, date: &str) -> bool {
    if date < start {
        return false;
    }
    let (year, month, day) = parts(date);
    match rule {
        Rule::Daily => true,
        Rule::Weekly { weekdays } => weekdays.contains(&time::weekday(date)),
        Rule::Interval { days } => time::days_between(start, date) % days.max(&1) == 0,
        Rule::Monthly { day: wanted } => day == *wanted.min(&days_in_month(year, month)),
        Rule::Yearly { month: wanted, day: on } => month == *wanted && day == *on.min(&days_in_month(year, month)),
        Rule::Workday => is_workday(date),
    }
}

/// The first occurrence on or after `from`; every rule has one within 366 days.
pub fn next_occurrence(rule: &Rule, start: &str, from: &str) -> Option<String> {
    let first = from.max(start);
    (0..=366).map(|offset| time::add_days(first, offset)).find(|date| occurs_on(rule, start, date))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn holidays_and_make_up_days_decide_what_a_workday_is() {
        // National Day 2027: 1–7 October off, 26 September (Sunday) and 9 October (Saturday) worked.
        assert!(!is_workday("2027-10-01") && !is_workday("2027-10-07") && is_workday("2027-10-08"));
        assert!(is_workday("2027-09-26") && is_workday("2027-10-09") && !is_workday("2027-10-10"));
        // Not announced yet: Monday to Friday.
        assert!(is_workday("2031-10-01") && !is_workday("2031-10-04"));
    }

    #[test]
    fn months_without_the_day_use_their_last_one() {
        let rule = Rule::Monthly { day: 31 };
        assert_eq!(next_occurrence(&rule, "2027-02-01", "2027-02-01").as_deref(), Some("2027-02-28"));
        assert_eq!(next_occurrence(&rule, "2027-02-01", "2027-03-01").as_deref(), Some("2027-03-31"));
        let leap = Rule::Yearly { month: 2, day: 29 };
        assert_eq!(next_occurrence(&leap, "2027-01-01", "2027-03-01").as_deref(), Some("2028-02-29"));
        assert_eq!(next_occurrence(&leap, "2027-01-01", "2027-01-01").as_deref(), Some("2027-02-28"));
    }

    #[test]
    fn intervals_count_from_the_start() {
        let rule = Rule::Interval { days: 3 };
        assert_eq!(next_occurrence(&rule, "2026-12-30", "2026-12-31").as_deref(), Some("2027-01-02"));
        assert!(!occurs_on(&rule, "2026-12-30", "2026-12-27"));
    }
}
