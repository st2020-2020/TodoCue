//! The database: the same append-only migrations as the TypeScript engine, so either runtime can
//! open the other's file. Versions 1–6 are its SQL copied verbatim (`migrations/`).

use crate::{
    error::{Error, Result},
    time::{iso, Clock, SystemClock},
};
use rusqlite::{params, Connection};
use serde_json::Value;
use std::path::{Path, PathBuf};

pub const CURRENT_SCHEMA_VERSION: i64 = 11;

type Migration = (i64, &'static str, fn(&Connection) -> Result<()>);

macro_rules! sql {
    ($file:literal) => {
        |db| Ok(db.execute_batch(include_str!(concat!("migrations/", $file, ".sql")))?)
    };
}

const MIGRATIONS: [Migration; 11] = [
    (1, "initial", sql!("01_initial")),
    (2, "task_attachments_and_reminder_cues", sql!("02_task_attachments_and_reminder_cues")),
    (3, "list_ordering", sql!("03_list_ordering")),
    (4, "periodic_reminders", sql!("04_periodic_reminders")),
    (5, "task_trash", sql!("05_task_trash")),
    (6, "workflow_wait_and_toast_actions", sql!("06_workflow_wait_and_toast_actions")),
    (7, "task_checklists_and_stats", checklists_and_stats),
    (8, "reminder_delivery_columns", reminder_delivery),
    (9, "task_origins_and_activity", origins_and_activity),
    (10, "repeat_rules_deferrals_and_focus_days", rules_and_review),
    (11, "sync_records", sync_records),
];

/// Checklists, focus time and planner deferrals move from `settings` keys into per-task tables.
fn checklists_and_stats(db: &Connection) -> Result<()> {
    for prefix in ["", "trash_"] {
        db.execute_batch(&format!(
            "CREATE TABLE {prefix}task_checklists (
          task_id TEXT PRIMARY KEY REFERENCES {prefix}tasks(id) ON DELETE CASCADE,
          version INTEGER NOT NULL,
          items TEXT NOT NULL,
          subtask_ids TEXT NOT NULL
        );
        CREATE TABLE {prefix}task_stats (
          task_id TEXT PRIMARY KEY REFERENCES {prefix}tasks(id) ON DELETE CASCADE,
          focus_spent_ms INTEGER NOT NULL DEFAULT 0,
          planner_deferrals INTEGER NOT NULL DEFAULT 0
        );"
        ))?;
    }
    for (prefix, key) in [("", ""), ("trash_", "trash.")] {
        let checklist = format!("{key}checklists.task.");
        let from = checklist.len() + 1;
        db.execute(
            &format!(
                "INSERT INTO {prefix}task_checklists (task_id, version, items, subtask_ids)
          SELECT substr(key, {from}), coalesce(json_extract(value, '$.version'), 0),
            json_extract(value, '$.items'), json_extract(value, '$.subtaskIds')
          FROM settings
          WHERE key GLOB ? AND CASE WHEN json_valid(value)
            THEN json_type(value, '$.items') = 'array' AND json_type(value, '$.subtaskIds') = 'array' ELSE 0 END
            AND substr(key, {from}) IN (SELECT id FROM {prefix}tasks)"
            ),
            [format!("{checklist}*")],
        )?;
        let (spent, deferrals) = (format!("{key}focus.spent:"), format!("{key}planner.deferrals."));
        db.execute(
            &format!(
                "INSERT INTO {prefix}task_stats (task_id, focus_spent_ms, planner_deferrals)
          SELECT id,
            coalesce((SELECT max(0, CAST(value AS INTEGER)) FROM settings WHERE key = ?1 || id), 0),
            coalesce((SELECT max(0, CAST(value AS INTEGER)) FROM settings WHERE key = ?2 || id), 0)
          FROM {prefix}tasks
          WHERE EXISTS (SELECT 1 FROM settings WHERE key IN (?1 || id, ?2 || id))"
            ),
            params![spent, deferrals],
        )?;
        for old in [&checklist, &spent, &deferrals] {
            db.execute("DELETE FROM settings WHERE key GLOB ?", [format!("{old}*")])?;
        }
    }
    Ok(())
}

/// Delivery state moves from the `reminder.delivery` settings JSON onto the reminder rows.
fn reminder_delivery(db: &Connection) -> Result<()> {
    for table in ["reminders", "trash_reminders"] {
        db.execute_batch(&format!(
            "ALTER TABLE {table} ADD COLUMN previewed INTEGER NOT NULL DEFAULT 0;
          ALTER TABLE {table} ADD COLUMN deferred INTEGER NOT NULL DEFAULT 0;
          ALTER TABLE {table} ADD COLUMN follow_up_at TEXT;
          ALTER TABLE {table} ADD COLUMN follow_up_round INTEGER NOT NULL DEFAULT 0;
          ALTER TABLE {table} ADD COLUMN follow_up_version INTEGER;"
        ))?;
    }
    db.execute_batch("CREATE INDEX reminders_follow_up_idx ON reminders(follow_up_at) WHERE follow_up_at IS NOT NULL")?;
    let raw: Option<String> = optional(db.query_row(
        "SELECT value FROM settings WHERE key = 'reminder.delivery'",
        [],
        |row| row.get(0),
    ))?;
    // Malformed state is dropped: at worst a preview or follow-up is shown once more.
    if let Some(Value::Object(state)) = raw.and_then(|raw| serde_json::from_str(&raw).ok()) {
        let int = |value: &Value, min: i64| value.as_i64().filter(|n| *n >= min && *n <= 9_007_199_254_740_991);
        for (id, entry) in &state {
            let (previewed, deferred) = (entry["previewed"] == true, entry["deferred"] == true);
            let follow = &entry["followUp"];
            let follow = int(&follow["at"], 0)
                .filter(|at| *at <= 8_640_000_000_000_000)
                .zip(int(&follow["round"], 1))
                .zip(int(&follow["version"], 1));
            if !previewed && !deferred && follow.is_none() {
                continue;
            }
            db.execute(
                "UPDATE reminders SET previewed = ?, deferred = ?, follow_up_at = ?, follow_up_round = ?, follow_up_version = ? WHERE id = ?",
                params![
                    previewed,
                    deferred,
                    follow.map(|((at, _), _)| iso(at)),
                    follow.map_or(0, |((_, round), _)| round),
                    follow.map(|(_, version)| version),
                    id
                ],
            )?;
        }
    }
    db.execute_batch("DELETE FROM settings WHERE key = 'reminder.delivery'")?;
    Ok(())
}

fn origins_and_activity(db: &Connection) -> Result<()> {
    for prefix in ["", "trash_"] {
        db.execute_batch(&format!(
            "CREATE TABLE {prefix}task_origins (
          task_id TEXT PRIMARY KEY REFERENCES {prefix}tasks(id) ON DELETE CASCADE,
          origin TEXT NOT NULL,
          created_at TEXT NOT NULL,
          -- 1 while an AI-created task waits for the person to keep it (see agent review).
          pending INTEGER NOT NULL DEFAULT 0
        );"
        ))?;
    }
    db.execute_batch(
        "CREATE TABLE activity (
          id INTEGER PRIMARY KEY AUTOINCREMENT,
          at TEXT NOT NULL,
          origin TEXT NOT NULL,
          action TEXT NOT NULL,
          task_id TEXT,
          title TEXT
        );
        CREATE INDEX activity_at ON activity(at);",
    )?;
    Ok(())
}

/// More kinds of repeat rule, and what the weekly review needs: each put-off and focus by day.
fn rules_and_review(db: &Connection) -> Result<()> {
    db.execute_batch("ALTER TABLE series ADD COLUMN rule_data TEXT")?;
    for prefix in ["", "trash_"] {
        db.execute_batch(&format!(
            "CREATE TABLE {prefix}task_deferrals (
          task_id TEXT NOT NULL REFERENCES {prefix}tasks(id) ON DELETE CASCADE,
          at TEXT NOT NULL,
          from_day TEXT NOT NULL,
          to_day TEXT NOT NULL
        );
        CREATE INDEX {prefix}task_deferrals_task ON {prefix}task_deferrals(task_id);"
        ))?;
    }
    // Rows outlive their task, and '' stands for focus without one.
    db.execute_batch(
        "CREATE TABLE focus_days (
          day TEXT NOT NULL,
          task_id TEXT NOT NULL,
          ms INTEGER NOT NULL,
          PRIMARY KEY (day, task_id)
        );",
    )?;
    Ok(())
}

/// What this computer knows about every synced item (see `sync.rs`): `data` holds each field with who
/// changed it when, `local` what the item's own row said when it was last looked at.
fn sync_records(db: &Connection) -> Result<()> {
    Ok(db.execute_batch(
        "CREATE TABLE sync_records (
          kind TEXT NOT NULL,
          id TEXT NOT NULL,
          data TEXT NOT NULL,
          local TEXT,
          rev INTEGER NOT NULL,
          PRIMARY KEY (kind, id)
        ) WITHOUT ROWID;
        CREATE INDEX sync_records_rev ON sync_records(rev);",
    )?)
}

/// `QueryReturnedNoRows` as `None`.
pub fn optional<T>(result: rusqlite::Result<T>) -> Result<Option<T>> {
    match result {
        Ok(value) => Ok(Some(value)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(error) => Err(error.into()),
    }
}

pub struct Opened {
    pub db: Connection,
    pub schema_version: i64,
    pub applied: Vec<i64>,
    pub backup: Option<PathBuf>,
}

pub fn ensure_backup_directory(dir: &Path) -> Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700));
    }
    let meta = std::fs::symlink_metadata(dir)?;
    if !meta.is_dir() || meta.file_type().is_symlink() {
        return Err(Error::internal("Unsafe backup directory"));
    }
    Ok(())
}

/// `None` opens an in-memory database. An existing file is backed up before it changes shape.
pub fn open(path: Option<&Path>, backups: Option<&Path>) -> Result<Opened> {
    let db = match path {
        None => Connection::open_in_memory()?,
        Some(path) => {
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)?;
            }
            Connection::open(path)?
        }
    };
    db.set_prepared_statement_cache_capacity(256);
    // Wait for a lock before anything else, the journal switch included.
    db.busy_timeout(std::time::Duration::from_millis(5000))?;
    db.query_row("PRAGMA journal_mode = WAL", [], |_| Ok(()))?;
    db.execute_batch(
        "PRAGMA synchronous = NORMAL; PRAGMA foreign_keys = ON;
        CREATE TABLE IF NOT EXISTS schema_migrations (
    version INTEGER PRIMARY KEY,
    name TEXT NOT NULL,
    applied_at TEXT NOT NULL
  )",
    )?;
    let done: Vec<i64> = db
        .prepare("SELECT version FROM schema_migrations ORDER BY version")?
        .query_map([], |row| row.get(0))?
        .collect::<rusqlite::Result<_>>()?;
    if done.iter().any(|version| *version > CURRENT_SCHEMA_VERSION) {
        return Err(Error::internal("This database requires a newer version of TodoCue"));
    }
    let pending: Vec<_> = MIGRATIONS.iter().filter(|(version, ..)| !done.contains(version)).collect();
    let mut backup = None;
    if let (Some(path), Some((first, ..)), false) = (path, pending.first(), done.is_empty()) {
        let dir = backups.map_or_else(|| path.with_file_name("backups"), Path::to_path_buf);
        ensure_backup_directory(&dir)?;
        let stamp = iso(SystemClock.now_ms()).replace([':', '.'], "-");
        let stem = path.file_name().unwrap_or_default().to_string_lossy();
        let stem = stem.strip_suffix(".sqlite").unwrap_or(&stem);
        let file = dir.join(format!("{stem}-{stamp}-pre-v{first}.sqlite"));
        db.execute("VACUUM INTO ?", [file.to_string_lossy()])?;
        backup = Some(file);
    }
    if !pending.is_empty() {
        let tx = db.unchecked_transaction()?;
        for (version, name, up) in &pending {
            up(&tx)?;
            tx.execute(
                "INSERT INTO schema_migrations(version, name, applied_at) VALUES (?, ?, ?)",
                params![version, name, iso(SystemClock.now_ms())],
            )?;
        }
        tx.commit()?;
    }
    Ok(Opened {
        db,
        schema_version: CURRENT_SCHEMA_VERSION,
        applied: pending.iter().map(|(version, ..)| *version).collect(),
        backup,
    })
}
