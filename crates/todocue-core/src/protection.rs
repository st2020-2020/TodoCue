//! Local backups: automatic (daily, seven kept), manual, and the safety copy before a restore.
//!
//! Copying a database can take seconds, so it runs outside the engine: `begin` hands out a
//! `CopyJob` that needs no engine, and `finish` files the result. A restore checks before and after
//! its safety copy that nothing changed in between.

use crate::{
    db::ensure_backup_directory,
    engine::Engine,
    error::{Code, Error, Result},
    ids, restore,
    time::{ms, DAY_MS, HOUR_MS},
};
use rusqlite::{backup::Backup as Copy, Connection, OpenFlags};
use serde::Serialize;
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

const AUTO_KEPT: usize = 7;

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Backup {
    pub id: String,
    pub created_at: String,
    pub kind: String,
    pub size: u64,
}

/// `todocue-2026-09-07T01-00-00-000Z-manual-<uuid>.sqlite`, or `…-pre-v7.sqlite` before a migration.
fn parse_name(id: &str) -> Option<(String, String)> {
    let rest = id.strip_prefix("todocue-")?.strip_suffix(".sqlite")?;
    let (stamp, tail) = (rest.get(..24)?, rest.get(24..)?.strip_prefix('-')?);
    let shape = "0000-00-00T00-00-00-000Z";
    let fits = stamp.bytes().zip(shape.bytes()).all(|(b, want)| if want == b'0' { b.is_ascii_digit() } else { b == want });
    let created = format!("{}:{}:{}.{}", &stamp[..13], &stamp[14..16], &stamp[17..19], &stamp[20..]);
    let kind = match tail.strip_prefix("pre-v") {
        Some(version) if !version.is_empty() && version.bytes().all(|b| b.is_ascii_digit()) => "migration",
        Some(_) => return None,
        None => {
            let (kind, token) = tail.split_once('-')?;
            let known = matches!(kind, "auto" | "manual" | "safety");
            let hex = token.len() == 36 && token.bytes().all(|b| b == b'-' || b.is_ascii_digit() || (b'a'..=b'f').contains(&b));
            if !known || !hex {
                return None;
            }
            kind
        }
    };
    (fits && ms(&created).is_some()).then(|| (created, kind.to_string()))
}

#[cfg(windows)]
fn file_identity(path: &Path) -> Option<(u64, String)> {
    let handle = winapi_util::Handle::from_path_any(path).ok()?;
    let info = winapi_util::file::information(&handle).ok()?;
    Some((info.number_of_links(), format!("{}:{}", info.volume_serial_number(), info.file_index())))
}
#[cfg(unix)]
fn file_identity(path: &Path) -> Option<(u64, String)> {
    use std::os::unix::fs::MetadataExt;
    let meta = std::fs::symlink_metadata(path).ok()?;
    Some((meta.nlink(), format!("{}:{}", meta.dev(), meta.ino())))
}

/// A backup file this app made, and what identifies that exact file.
fn inspect(dir: &Path, id: &str) -> Option<(Backup, String)> {
    let (created_at, kind) = parse_name(id)?;
    let path = dir.join(id);
    let meta = std::fs::symlink_metadata(&path).ok()?;
    if !meta.is_file() || meta.file_type().is_symlink() || meta.len() == 0 {
        return None;
    }
    // A hard link means the bytes are also some other file: not one of ours.
    let (links, file) = file_identity(&path)?;
    let identity = format!("{file}:{}:{:?}:{:?}", meta.len(), meta.modified().ok(), meta.created().ok());
    (links == 1).then(|| (Backup { id: id.into(), created_at, kind, size: meta.len() }, identity))
}

#[derive(Clone)]
pub struct CopyJob {
    source: PathBuf,
    pub target: PathBuf,
    id: String,
    kind: &'static str,
}
impl CopyJob {
    /// The slow part. Reads through its own connection, so the engine stays usable.
    pub fn run(&self) -> Result<()> {
        std::fs::OpenOptions::new().write(true).create_new(true).open(&self.target)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&self.target, std::fs::Permissions::from_mode(0o600))?;
        }
        let source = Connection::open_with_flags(&self.source, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
        source.busy_timeout(std::time::Duration::from_secs(5))?;
        let mut target = Connection::open(&self.target)?;
        let copy = Copy::new(&source, &mut target)?;
        Ok(copy.run_to_completion(1000, std::time::Duration::ZERO, None)?)
    }
}
pub struct Restore {
    pub job: CopyJob,
    id: String,
    revision: String,
    identity: String,
}

pub struct Protection {
    session: String,
    database: Option<PathBuf>,
    busy: bool,
    due: i64,
    armed: Option<i64>,
    pub auto_error: bool,
}

impl Protection {
    pub fn new(engine: &Engine) -> Self {
        let database = engine.db.path().filter(|path| !path.is_empty()).map(PathBuf::from);
        Self { session: ids::uuid(), database, busy: false, due: 0, armed: None, auto_error: false }
    }
    fn directory(&self) -> Result<PathBuf> {
        let database =
            self.database.as_ref().ok_or_else(|| Error::invalid_state("Backups require a persistent database"))?;
        let dir = database.with_file_name("backups");
        ensure_backup_directory(&dir)
            .map_err(|_| Error::new(Code::Unavailable, "Cannot access the local backup folder"))?;
        Ok(dir)
    }
    fn list(&self) -> Result<Vec<Backup>> {
        if self.database.is_none() {
            return Ok(Vec::new());
        }
        let dir = self.directory()?;
        let mut found: Vec<Backup> = std::fs::read_dir(&dir)?
            .flatten()
            .filter_map(|entry| Some(inspect(&dir, entry.file_name().to_str()?)?.0))
            .collect();
        found.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        Ok(found)
    }
    /// Changes with every write, by this connection or another.
    fn revision(&self, engine: &Engine) -> Result<String> {
        let read = |sql: &str| -> Result<i64> { Ok(engine.db.query_row(sql, [], |row| row.get(0))?) };
        Ok(format!("{}:{}:{}", self.session, read("SELECT total_changes()")?, read("PRAGMA data_version")?))
    }
    fn focusing(engine: &Engine) -> Result<bool> {
        let session: Value = engine.setting("focus.session")?.and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        Ok(!session["active"].is_null())
    }
    pub fn status(&self, engine: &Engine) -> Result<Value> {
        let backups = self.list();
        Ok(json!({
            "revision": self.revision(engine)?, "trash": engine.list_trash()?,
            "available": self.database.is_some() && backups.is_ok(), "backups": backups.unwrap_or_default(),
            "autoError": self.auto_error, "focusActive": Self::focusing(engine)?,
        }))
    }

    pub fn begin(&mut self, engine: &Engine, kind: &'static str) -> Result<CopyJob> {
        if self.busy {
            return Err(Error::invalid_state("Backup or restore already in progress"));
        }
        let dir = self.directory()?;
        let id = format!("todocue-{}-{kind}-{}.sqlite", engine.now().replace([':', '.'], "-"), ids::uuid());
        self.busy = true;
        Ok(CopyJob { source: self.database.clone().unwrap_or_default(), target: dir.join(format!("{id}.partial")), id, kind })
    }
    pub fn finish(&mut self, job: &CopyJob, copied: Result<()>) -> Result<Backup> {
        self.busy = false;
        let saved = copied.and_then(|()| {
            let dir = self.directory()?;
            std::fs::rename(&job.target, dir.join(&job.id))?;
            let (saved, _) = inspect(&dir, &job.id).ok_or_else(|| Error::internal("Incomplete backup"))?;
            if job.kind == "auto" {
                let older = self.list()?.into_iter().filter(|backup| backup.kind == "auto" && backup.id != job.id);
                for backup in older.skip(AUTO_KEPT - 1) {
                    std::fs::remove_file(dir.join(backup.id))?;
                }
                self.auto_error = false;
            }
            Ok(saved)
        });
        saved.map_err(|_| {
            let _ = std::fs::remove_file(&job.target);
            Error::new(Code::Unavailable, "Failed to save a local backup")
        })
    }

    fn verify(&self, engine: &Engine, id: &str, revision: &str, delivering: bool, known: Option<&str>) -> Result<String> {
        if Self::focusing(engine)? {
            return Err(Error::invalid_state("Finish the current focus session before restoring"));
        }
        if delivering || revision != self.revision(engine)? {
            return Err(Error::invalid_state(
                "Data changed or reminders are being delivered. Refresh and confirm again.",
            ));
        }
        let (_, identity) = inspect(&self.directory()?, id).ok_or_else(|| Error::not_found("backup", id))?;
        if known.is_some_and(|known| known != identity) {
            return Err(Error::invalid_state("The selected backup has changed"));
        }
        Ok(identity)
    }
    pub fn restore_begin(&mut self, engine: &Engine, id: &str, revision: &str, delivering: bool) -> Result<Restore> {
        if self.busy {
            return Err(Error::invalid_state("Backup or restore already in progress"));
        }
        let identity = self.verify(engine, id, revision, delivering, None)?;
        let job = self.begin(engine, "safety")?;
        Ok(Restore { job, id: id.into(), revision: revision.into(), identity })
    }
    /// Returns the safety copy that undoes the restore.
    pub fn restore_finish(&mut self, engine: &Engine, restore: &Restore, copied: Result<()>, delivering: bool) -> Result<Backup> {
        let safety = self.finish(&restore.job, copied)?;
        let verify = || {
            self.verify(engine, &restore.id, &restore.revision, delivering, Some(&restore.identity)).map(|_| ())
        };
        verify()?;
        restore::restore(engine, &self.directory()?.join(&restore.id), verify)?;
        Ok(safety)
    }

    // ---- automatic copies ----------------------------------------------------------------------

    /// At startup: when the next one is due, and arm it if there is anything worth keeping.
    pub fn start(&mut self, engine: &Engine) -> Result<()> {
        if self.database.is_none() {
            return Ok(());
        }
        match self.list() {
            Ok(backups) => {
                let last = backups.iter().find(|backup| backup.kind == "auto").and_then(|backup| ms(&backup.created_at));
                self.due = last.map_or(0, |last| last.min(engine.now_ms()) + DAY_MS);
            }
            Err(_) => self.auto_error = true,
        }
        if engine.exists(
            "SELECT 1 FROM tasks UNION ALL SELECT 1 FROM trash_tasks
      UNION ALL SELECT 1 FROM periodic_reminders UNION ALL SELECT 1 FROM series LIMIT 1",
            [],
        )? {
            self.changed(engine.now_ms());
        }
        Ok(())
    }
    /// Something changed: arm the next automatic copy, at least five seconds away.
    pub fn changed(&mut self, now: i64) {
        if self.database.is_some() && self.armed.is_none() {
            self.armed = Some((now + 5_000).max(self.due));
        }
    }
    pub fn next_auto(&self) -> Option<i64> {
        self.armed
    }
    pub fn auto_begin(&mut self, engine: &Engine) -> Result<CopyJob> {
        self.armed = None;
        self.due = engine.now_ms() + DAY_MS;
        let job = self.begin(engine, "auto");
        if job.is_err() {
            self.auto_failed(engine.now_ms());
        }
        job
    }
    pub fn auto_finish(&mut self, engine: &Engine, job: &CopyJob, copied: Result<()>) -> Result<Backup> {
        let saved = self.finish(job, copied);
        if saved.is_err() {
            self.auto_failed(engine.now_ms());
        }
        saved
    }
    fn auto_failed(&mut self, now: i64) {
        self.auto_error = true;
        self.due = now + HOUR_MS;
        self.armed = Some(self.due);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_our_own_names_count() {
        let id = "todocue-2026-09-07T01-02-03-004Z-manual-01234567-89ab-cdef-0123-456789abcdef.sqlite";
        assert_eq!(parse_name(id), Some(("2026-09-07T01:02:03.004Z".into(), "manual".into())));
        assert_eq!(parse_name("todocue-2026-09-07T01-02-03-004Z-pre-v7.sqlite").unwrap().1, "migration");
        for bad in ["other.sqlite", "../todocue.sqlite", "todocue-2026-99-07T01-02-03-004Z-pre-v7.sqlite", &id.replace("manual", "mine")] {
            assert_eq!(parse_name(bad), None, "{bad}");
        }
    }
}
