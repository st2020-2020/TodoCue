//! One week, Monday to Sunday: what got done, where the focused time went and what kept being put
//! off (`packages/engine/src/review.ts`).

use crate::{
    engine::Engine,
    error::Result,
    time::{self, MINUTE_MS},
};
use rusqlite::params;
use serde_json::{json, Value};

const PROJECTS: usize = 6;
const DONE: usize = 200;
const DEFERRED: i64 = 5;

fn minutes(ms: i64) -> i64 {
    (ms + MINUTE_MS / 2) / MINUTE_MS
}

struct Done {
    id: String,
    title: String,
    project: Option<String>,
    at: String,
}

impl Engine {
    /// Adds focused time to the local day it ended on; `task` is `None` for focus without a task.
    pub(crate) fn log_focus(&self, task: Option<&str>, ms: i64, ended_at: i64) -> Result<()> {
        if ms <= 0 {
            return Ok(());
        }
        self.run(
            "INSERT INTO focus_days (day, task_id, ms) VALUES (?, ?, ?)
    ON CONFLICT(day, task_id) DO UPDATE SET ms = ms + excluded.ms",
            params![time::local_date(ended_at, &self.timezone), task.unwrap_or(""), ms],
        )?;
        Ok(())
    }

    /// The week around `date` (today by default).
    pub fn week_review(&self, date: Option<&str>) -> Result<Value> {
        let zone = &self.timezone;
        let today = self.today();
        let date = date.map_or_else(|| Ok(today.clone()), |date| time::assert_date(date, "date"))?;
        let from = time::add_days(&date, 1 - time::weekday(&date));
        let to = time::add_days(&from, 6);
        let range = |first: &str, last: &str| -> Result<[String; 2]> {
            Ok([time::start_of_day(first, zone)?, time::start_of_day(&time::add_days(last, 1), zone)?])
        };
        let done = self.all(
            "SELECT id, title, project, completed_at FROM tasks
    WHERE status = 'done' AND completed_at >= ? AND completed_at < ? ORDER BY completed_at, id",
            range(&from, &to)?,
            |row| Ok(Done { id: row.get(0)?, title: row.get(1)?, project: row.get(2)?, at: row.get(3)? }),
        )?;
        let focus: Vec<(String, Option<String>, i64)> = self.all(
            "SELECT day, project, ms FROM focus_days LEFT JOIN tasks ON tasks.id = focus_days.task_id WHERE day BETWEEN ? AND ?",
            [&from, &to],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
        )?;

        let mut days: Vec<(String, i64, i64)> = (0..7).map(|offset| (time::add_days(&from, offset), 0, 0)).collect();
        let mut projects: Vec<(Option<String>, i64, i64)> = Vec::new();
        let mut add = |project: &Option<String>, done: i64, ms: i64| match projects.iter_mut().find(|entry| entry.0 == *project) {
            Some(entry) => (entry.1, entry.2) = (entry.1 + done, entry.2 + ms),
            None => projects.push((project.clone(), done, ms)),
        };
        for task in &done {
            let date = time::local_date_of(&task.at, zone);
            days.iter_mut().filter(|day| day.0 == date).for_each(|day| day.1 += 1);
            add(&task.project, 1, 0);
        }
        for (date, project, ms) in &focus {
            days.iter_mut().filter(|day| day.0 == *date).for_each(|day| day.2 += ms);
            add(project, 0, *ms);
        }
        projects.sort_by(|a, b| (minutes(b.2)).cmp(&minutes(a.2)).then_with(|| a.0.as_deref().unwrap_or("").cmp(b.0.as_deref().unwrap_or(""))));
        projects.sort_by_key(|project| -project.1);
        projects.truncate(PROJECTS);

        let count = |sql: &str, range: [String; 2]| -> Result<i64> { Ok(self.one(sql, range, |row| row.get(0))?.unwrap_or(0)) };
        let before = time::add_days(&from, -7);
        // Up to the same weekday while the week is still running, so the two compare.
        let before_to = time::add_days(if (&from..=&to).contains(&&today) { &today } else { &to }, -7);
        let previous_done = count(
            "SELECT count(*) FROM tasks WHERE status = 'done' AND completed_at >= ? AND completed_at < ?",
            range(&before, &before_to)?,
        )?;
        let previous_focus =
            count("SELECT coalesce(sum(ms), 0) FROM focus_days WHERE day BETWEEN ? AND ?", [before.clone(), before_to])?;
        // Instances of a repeating task are made ahead of time; only what someone wrote down counts.
        let created = count(
            "SELECT count(*) FROM tasks WHERE series_id IS NULL AND created_at >= ? AND created_at < ?",
            range(&from, &to)?,
        )?;
        let deferred = self.all(
            &format!(
                "SELECT tasks.id, title, status, count(*) AS count, planner_deferrals AS total
    FROM task_deferrals JOIN tasks ON tasks.id = task_deferrals.task_id JOIN task_stats ON task_stats.task_id = tasks.id
    WHERE at >= ? AND at < ? GROUP BY tasks.id ORDER BY count DESC, total DESC, tasks.id LIMIT {DEFERRED}"
            ),
            range(&from, &to)?,
            |row| {
                Ok(json!({ "id": row.get::<_, String>(0)?, "title": row.get::<_, String>(1)?,
                    "status": row.get::<_, String>(2)?, "count": row.get::<_, i64>(3)?, "total": row.get::<_, i64>(4)? }))
            },
        )?;
        let object = |project: &(Option<String>, i64, i64)| {
            json!({ "project": project.0, "completed": project.1, "focusMinutes": minutes(project.2) })
        };
        Ok(json!({
            "from": from, "to": to, "today": today, "timezone": zone,
            "days": days.iter().map(|day| json!({ "date": day.0, "completed": day.1, "focusMinutes": minutes(day.2) })).collect::<Vec<_>>(),
            "completed": done.len(), "created": created,
            "focusMinutes": minutes(focus.iter().map(|row| row.2).sum()),
            "previous": { "completed": previous_done, "focusMinutes": minutes(previous_focus) },
            "projects": projects.iter().map(object).collect::<Vec<_>>(),
            "done": done.iter().take(DONE).map(|task| {
                json!({ "id": task.id, "title": task.title, "project": task.project, "completedAt": task.at })
            }).collect::<Vec<_>>(),
            "deferred": deferred,
        }))
    }
}
