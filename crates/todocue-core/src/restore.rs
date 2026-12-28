//! Bring a backup back: check the file, replace the data in one transaction, and give everything a
//! version higher than any seen so far, so no client can write over it with what it remembers.

use crate::{
    checklists,
    db::CURRENT_SCHEMA_VERSION,
    engine::{Engine, PRIORITIES, RESET_DELIVERY},
    error::{Code, Error, Result},
    ids, input,
    model::{OrderedGroup, Reminder, Series, Task},
    periodic::{Occurrence, Stored},
    series::RuleInput,
    time::{assert_date, assert_timezone, ms},
    workflow,
};
use rusqlite::{params_from_iter, types::Value as Sql, Connection, OpenFlags};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{collections::HashMap, path::Path};

/// Table and the schema version it arrived with, parents before children.
const TABLES: [(&str, i64); 19] = [
    ("series", 1),
    ("tasks", 1),
    ("reminders", 1),
    ("attachments", 2),
    ("periodic_reminders", 4),
    ("periodic_occurrences", 4),
    ("trash_tasks", 5),
    ("trash_reminders", 5),
    ("trash_attachments", 5),
    ("task_workflows", 5),
    ("trash_workflows", 5),
    ("task_checklists", 7),
    ("task_stats", 7),
    ("trash_task_checklists", 7),
    ("trash_task_stats", 7),
    ("task_origins", 9),
    ("trash_task_origins", 9),
    ("task_deferrals", 10),
    ("trash_task_deferrals", 10),
];
const DELIVERY: [(&str, &str); 5] =
    [("previewed", "0"), ("deferred", "0"), ("follow_up_at", "NULL"), ("follow_up_round", "0"), ("follow_up_version", "NULL")];
const MAX_SAFE: i64 = 9_007_199_254_740_991;

fn check(ok: bool) -> Result<()> {
    if ok { Ok(()) } else { Err(Error::validation("The selected backup is incomplete or damaged")) }
}
fn exists(db: &Connection, sql: &str) -> Result<bool> {
    Ok(db.prepare(sql)?.exists([])?)
}
fn all<T>(db: &Connection, sql: &str, map: impl FnMut(&rusqlite::Row) -> rusqlite::Result<T>) -> Result<Vec<T>> {
    Ok(db.prepare(sql)?.query_map([], map)?.collect::<rusqlite::Result<_>>()?)
}

/// The backup's schema version, once its structure and contents have passed.
fn check_source(source: &Connection) -> Result<i64> {
    let entries: Vec<String> = all(
        source,
        "SELECT name FROM sqlite_schema WHERE type = 'table' AND sql NOT LIKE 'CREATE VIRTUAL TABLE%'",
        |row| row.get(0),
    )?;
    let has = |name: &str| entries.iter().any(|entry| entry == name);
    check(has("schema_migrations") && has("settings"))?;
    let versions: Vec<i64> = all(source, "SELECT version FROM schema_migrations ORDER BY version", |row| row.get(0))?;
    let schema = versions.len() as i64;
    if schema == 0 || schema > CURRENT_SCHEMA_VERSION || versions.iter().zip(1..).any(|(version, want)| *version != want) {
        return Err(Error::validation("Unsupported backup schema version"));
    }
    for (name, since) in TABLES.into_iter().chain([("list_ordering", 3)]) {
        // Older versions of the server made this table before a migration did.
        if name != "task_workflows" || schema >= 5 {
            check(has(name) == (schema >= since))?;
        }
    }
    let intact: String = source.query_row("PRAGMA integrity_check", [], |row| row.get(0))?;
    check(intact == "ok" && !exists(source, "PRAGMA foreign_key_check")?)?;
    Ok(schema)
}

fn copy_rows(source: &Connection, db: &Connection, table: &str, schema: i64) -> Result<()> {
    let columns: Vec<String> = all(db, &format!("PRAGMA table_info({table})"), |row| row.get("name"))?;
    let select: Vec<&str> = columns
        .iter()
        .map(|column| match column.as_str() {
            "wait_data" => "NULL",
            "cue_emitted_at" if schema < 2 => "NULL",
            "rule_data" if schema < 10 => "NULL",
            column if schema < 8 => DELIVERY.iter().find(|(name, _)| *name == column).map_or(column, |(_, initial)| initial),
            column => column,
        })
        .collect();
    let mut read = source.prepare(&format!("SELECT {} FROM {table} ORDER BY rowid", select.join(",")))?;
    let mut write = db.prepare(&format!("INSERT INTO {table} VALUES ({})", vec!["?"; columns.len()].join(",")))?;
    let mut rows = read.query([])?;
    while let Some(row) = rows.next()? {
        let values = (0..columns.len()).map(|index| row.get::<_, Sql>(index)).collect::<rusqlite::Result<Vec<_>>>()?;
        write.execute(params_from_iter(values))?;
    }
    Ok(())
}

fn times<'a>(instants: impl IntoIterator<Item = Option<&'a String>>) -> Result<()> {
    check(instants.into_iter().flatten().all(|instant| ms(instant).is_some()))
}
fn dates(fields: &[(&str, &Option<String>)]) -> Result<()> {
    fields.iter().try_for_each(|(name, date)| date.as_ref().map_or(Ok(()), |date| assert_date(date, name).map(|_| ())))
}

fn check_tasks(db: &Connection, prefix: &str) -> Result<()> {
    for t in all(db, &format!("SELECT * FROM {prefix}tasks"), Task::from_row)? {
        assert_timezone(&t.timezone)?;
        check(
            t.version >= 1
                && t.series_id.is_none() == t.occurrence_date.is_none()
                && PRIORITIES.contains(&t.priority.as_str())
                && matches!(t.status.as_str(), "todo" | "done" | "cancelled" | "skipped"),
        )?;
        dates(&[("scheduledDate", &t.scheduled_date), ("dueDate", &t.due_date), ("occurrenceDate", &t.occurrence_date)])?;
        times([&t.scheduled_at, &t.due_at, &t.reminder_at, &t.completed_at].map(Option::as_ref))?;
        times([Some(&t.created_at), Some(&t.updated_at)])?;
    }
    if !prefix.is_empty() {
        let deleted: Vec<String> = all(db, "SELECT deleted_at FROM trash_tasks", |row| row.get(0))?;
        times(deleted.iter().map(Some))?;
    }
    check(!exists(
        db,
        &format!("SELECT task_id FROM {prefix}reminders WHERE status = 'pending' GROUP BY task_id HAVING count(*) > 1"),
    )?)?;
    let reminders = all(db, &format!("SELECT * FROM {prefix}reminders"), |row| {
        Ok((Reminder::from_row(row)?, row.get::<_, Option<String>>("next_attempt_at")?))
    })?;
    for (r, next) in reminders {
        check(matches!(r.status.as_str(), "pending" | "submitted" | "failed" | "missed" | "cancelled"))?;
        times([Some(&r.fire_at), next.as_ref(), r.submitted_at.as_ref(), Some(&r.created_at), Some(&r.updated_at)])?;
    }
    check(!exists(
        db,
        &format!("SELECT task_id FROM {prefix}attachments GROUP BY task_id HAVING count(*) > 20 OR sum(size) > 31457280"),
    )?)?;
    let mut files = db.prepare(&format!("SELECT id, name, media_type, size, sha256, created_at, content FROM {prefix}attachments"))?;
    let mut rows = files.query([])?;
    while let Some(row) = rows.next()? {
        let upload = json!({ "name": row.get::<_, String>(1)?, "mediaType": row.get::<_, String>(2)?, "dataBase64": "" });
        check(crate::attachments::Upload::check(&upload) && !row.get::<_, String>(0)?.is_empty())?;
        times([Some(&row.get::<_, String>(5)?)])?;
        let content = row.get_ref(6)?.as_blob().map_err(|_| Error::internal("not a blob"))?;
        let (size, digest): (i64, String) = (row.get(3)?, row.get(4)?);
        check(size <= 10_485_760 && size == content.len() as i64 && ids::hex(&Sha256::digest(content)) == digest)?;
    }
    Ok(())
}

/// The highest version anything has had.
fn version_floor(db: &Connection) -> Result<i64> {
    let floor: i64 = db.query_row(
        "SELECT max(value) FROM (
    SELECT max(version) AS value FROM tasks UNION ALL SELECT max(version) FROM trash_tasks
    UNION ALL SELECT max(version) FROM series UNION ALL SELECT revision FROM list_ordering
    UNION ALL SELECT max(version) FROM task_workflows UNION ALL SELECT max(version) FROM trash_workflows
    UNION ALL SELECT max(json_extract(data, '$.version')) FROM periodic_reminders
    UNION ALL SELECT max(json_extract(data, '$.revision')) FROM periodic_reminders
  )",
        [],
        |row| row.get(0),
    )?;
    check((0..MAX_SAFE - 1).contains(&floor))?;
    Ok(floor)
}

/// Rules start over from now; whatever was being asked when the backup was made is off.
fn reset_periodic(engine: &Engine, version: i64) -> Result<()> {
    let db = &engine.db;
    let rows: Vec<(String, String)> =
        all(db, "SELECT id, data FROM periodic_reminders", |row| Ok((row.get(0)?, row.get(1)?)))?;
    for (id, data) in rows {
        let mut rule: Stored = serde_json::from_str(&data)?;
        check(rule.id == id)?;
        rule.start_over(engine.now_ms(), version)?;
        db.execute("UPDATE periodic_reminders SET data = ? WHERE id = ?", [serde_json::to_string(&rule)?, id])?;
    }
    let rows: Vec<(String, String, String)> =
        all(db, "SELECT id, rule_id, data FROM periodic_occurrences", |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    for (id, rule, data) in rows {
        let occurrence: Occurrence = serde_json::from_str(&data)?;
        check(occurrence.id == id && occurrence.rule_id == rule)?;
    }
    db.execute_batch(
        "UPDATE periodic_occurrences SET data = json_set(data, '$.result', 'cancelled', '$.delivery', 'cancelled', '$.claimToken', NULL)
    WHERE json_extract(data, '$.result') = 'pending'",
    )?;
    Ok(())
}

fn bad_metadata() -> Error {
    Error::validation("Invalid task metadata in backup")
}
fn check_metadata(db: &Connection) -> Result<()> {
    for prefix in ["", "trash_"] {
        type Row = (String, i64, String, String);
        let rows: Vec<Row> = all(
            db,
            &format!("SELECT task_id, version, items, subtask_ids FROM {prefix}task_checklists"),
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )?;
        for (task, version, items, subtasks) in rows {
            checklists::check_row(&task, version, &items, &subtasks).map_err(|_| bad_metadata())?;
        }
        let stats: Vec<(i64, i64)> = all(
            db,
            &format!("SELECT focus_spent_ms, planner_deferrals FROM {prefix}task_stats"),
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .map_err(|_| bad_metadata())?;
        if stats.iter().any(|(spent, deferrals)| *spent < 0 || *deferrals < 0) {
            return Err(bad_metadata());
        }
    }
    Ok(())
}
/// Before v7 this lived in `settings` keys; only rows whose task came back are kept.
fn convert_legacy(source: &Connection, db: &Connection) -> Result<()> {
    let read = |start: &str| -> Result<Vec<(String, String)>> {
        let mut statement = source.prepare("SELECT key, value FROM settings WHERE key GLOB ?")?;
        let rows = statement.query_map([format!("{start}*")], |row| {
            Ok((row.get::<_, String>(0)?[start.len()..].to_string(), row.get(1)?))
        })?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    };
    for (prefix, key) in [("", ""), ("trash_", "trash.")] {
        let mut find = db.prepare(&format!("SELECT 1 FROM {prefix}tasks WHERE id = ?"))?;
        for (task, value) in read(&format!("{key}checklists.task."))? {
            if !find.exists([&task])? {
                continue;
            }
            let list: Value = serde_json::from_str(&value).map_err(|_| bad_metadata())?;
            let version = list["version"].as_i64().filter(|_| list.as_object().is_some_and(|list| list.len() == 3));
            let (items, subtasks) = (list["items"].to_string(), list["subtaskIds"].to_string());
            let version = version.ok_or_else(bad_metadata)?;
            checklists::check_row(&task, version, &items, &subtasks).map_err(|_| bad_metadata())?;
            db.execute(
                &format!("INSERT INTO {prefix}task_checklists (task_id, version, items, subtask_ids) VALUES (?, ?, ?, ?)"),
                rusqlite::params![task, version, items, subtasks],
            )?;
        }
        let mut stats: HashMap<String, [i64; 2]> = HashMap::new();
        for (field, start) in ["focus.spent:", "planner.deferrals."].into_iter().enumerate() {
            for (task, value) in read(&format!("{key}{start}"))? {
                if find.exists([&task])? {
                    let number = value.parse().ok().filter(|n| (0..=MAX_SAFE).contains(n)).ok_or_else(bad_metadata)?;
                    stats.entry(task).or_default()[field] = number;
                }
            }
        }
        for (task, [spent, deferrals]) in stats {
            db.execute(
                &format!("INSERT INTO {prefix}task_stats (task_id, focus_spent_ms, planner_deferrals) VALUES (?, ?, ?)"),
                rusqlite::params![task, spent, deferrals],
            )?;
        }
    }
    Ok(())
}

/// `unchanged` runs inside the transaction, once it holds the write lock.
pub fn restore(engine: &Engine, file: &Path, unchanged: impl Fn() -> Result<()>) -> Result<()> {
    run(engine, file, unchanged).map_err(|error| match error.code {
        Code::Internal => {
            Error::validation("Could not restore the selected backup. Check the file and available disk space.")
        }
        _ => error,
    })
}
fn run(engine: &Engine, file: &Path, unchanged: impl Fn() -> Result<()>) -> Result<()> {
    let source = Connection::open_with_flags(file, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    source.execute_batch("PRAGMA trusted_schema = OFF; BEGIN")?;
    let schema = check_source(&source)?;
    let (revision, groups): (i64, String) = if schema < 3 {
        (0, "[]".into())
    } else {
        source.query_row("SELECT revision, groups FROM list_ordering WHERE singleton = 1", [], |row| Ok((row.get(0)?, row.get(1)?)))?
    };
    serde_json::from_str::<Vec<OrderedGroup>>(&groups)?;
    let db = &engine.db;
    engine.tx(|| {
        // Take the write lock first: nothing can change between the check and the replacement.
        db.execute_batch("UPDATE list_ordering SET undo = NULL WHERE 0")?;
        unchanged()?;
        let floor = version_floor(db)?;
        for (table, _) in TABLES.iter().rev() {
            db.execute_batch(&format!("DELETE FROM {table}"))?;
        }
        for (table, _) in TABLES.iter().filter(|(_, since)| schema >= *since) {
            copy_rows(&source, db, table, schema)?;
        }
        check(!exists(
            db,
            "SELECT id FROM trash_tasks WHERE id IN (SELECT id FROM tasks)
        UNION ALL SELECT series_id FROM trash_tasks WHERE series_id IS NOT NULL AND series_id NOT IN (SELECT id FROM series)
        UNION ALL SELECT id FROM trash_reminders WHERE id IN (SELECT id FROM reminders) OR task_id NOT IN (SELECT id FROM trash_tasks)
        UNION ALL SELECT id FROM trash_attachments WHERE id IN (SELECT id FROM attachments)
          OR task_id IS NULL OR task_id NOT IN (SELECT id FROM trash_tasks)",
        )?)?;
        check_tasks(db, "")?;
        check_tasks(db, "trash_")?;
        if schema >= 7 { check_metadata(db)? } else { convert_legacy(&source, db)? }
        db.execute_batch(&format!(
            "DELETE FROM settings WHERE key IN ('focus.session', 'inbox.lastBatch');
            UPDATE reminders SET {RESET_DELIVERY}; UPDATE trash_reminders SET {RESET_DELIVERY}"
        ))?;
        for s in all(db, "SELECT * FROM series", Series::from_row)? {
            assert_timezone(&s.timezone)?;
            let clocks = [&s.scheduled_time, &s.reminder_time];
            check(
                s.version >= 1
                    && RuleInput::check(&s.rule).is_ok()
                    && matches!(s.status.as_str(), "active" | "stopped")
                    && clocks.into_iter().flatten().all(|clock| input::clock(&json!(clock)).is_ok()),
            )?;
            assert_date(&s.start_date, "startDate")?;
            dates(&[("endDate", &s.end_date), ("generatedThrough", &s.generated_through)])?;
            times([s.stopped_at.as_ref(), Some(&s.created_at), Some(&s.updated_at)])?;
        }
        let version = floor.max(version_floor(db)?).max(revision) + 1;
        let now = engine.now();
        for table in ["task_workflows", "trash_workflows"] {
            for context in all(db, &format!("SELECT context FROM {table}"), |row| row.get::<_, String>(0))? {
                workflow::context(&serde_json::from_str(&context)?)?;
            }
            db.execute(&format!("UPDATE {table} SET version = ?"), [version])?;
        }
        db.execute("UPDATE series SET version = ?", [version])?;
        db.execute("UPDATE trash_tasks SET version = ?", [version])?;
        db.execute(
            "UPDATE tasks SET version = ?, reminder_at = CASE WHEN status != 'todo' OR reminder_at > ? THEN reminder_at END",
            rusqlite::params![version, now],
        )?;
        db.execute(
            "UPDATE reminders SET status = 'cancelled', updated_at = ? WHERE status = 'pending' AND NOT EXISTS (
        SELECT 1 FROM tasks WHERE tasks.id = reminders.task_id AND status = 'todo' AND reminder_at = reminders.fire_at
      )",
            [&now],
        )?;
        reset_periodic(engine, version)?;
        db.execute(
            "UPDATE list_ordering SET groups = ?, revision = ?, undo = NULL",
            rusqlite::params![groups, version],
        )?;
        db.execute_batch("DELETE FROM idempotency; DELETE FROM toast_actions")?;
        engine.ensure_series()?;
        engine.queue("day.changed", Some(&engine.today()), None);
        for kind in ["focus.updated", "reminder.updated", "periodic.updated"] {
            engine.queue(kind, None, None);
        }
        Ok(())
    })
}
