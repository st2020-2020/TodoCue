//! Small JSON files beside the database, private to the user and replaced atomically.

use crate::{error::Result, ids};
use serde::Serialize;
use serde_json::Value;
use std::path::Path;

pub fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", ids::uuid()));
    let written = (|| {
        std::fs::write(&temporary, serde_json::to_string_pretty(value)? + "\n")?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&temporary, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(std::fs::rename(&temporary, path)?)
    })();
    if written.is_err() {
        let _ = std::fs::remove_file(&temporary);
    }
    written
}
/// `None` when it is missing or unreadable.
pub fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}
