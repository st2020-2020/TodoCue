//! Attachment bytes live in the task's own database: one transaction, one backup, no stray files.

use crate::{
    engine::Engine,
    error::{Error, Result},
    ids,
    input::{self, Reader},
    model::Attachment,
};
use base64::{engine::general_purpose::STANDARD, Engine as _};
use rusqlite::{params, Row};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::collections::HashSet;

pub const MAX_BYTES: usize = 10 * 1024 * 1024;
const MAX_TASK_BYTES: usize = 30 * 1024 * 1024;
const MAX_FILES: usize = 20;
const COLUMNS: &str = "id, task_id, name, media_type, size, sha256, created_at";

#[derive(Clone, Debug, Default)]
pub struct Upload {
    pub name: String,
    pub media_type: Option<String>,
    pub data: String,
}

fn media_type(value: &Value) -> input::Check<String> {
    let text = input::text(0, 127)(value)?;
    let part = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"!#$&^_.+-".contains(&b));
    match text.split_once('/') {
        Some((kind, sub)) if part(kind) && part(sub) => Ok(text),
        _ => Err("Invalid string: must match pattern /^[a-zA-Z0-9!#$&^_.+-]+\\/[a-zA-Z0-9!#$&^_.+-]+$/".into()),
    }
}
fn file_name(value: &Value) -> input::Check<String> {
    let name = input::trimmed(1, 255)(value)?;
    if name.chars().any(|c| c < ' ' || c == '\u{7f}' || c == '/' || c == '\\') {
        Err("use a filename without path separators or control characters".into())
    } else if name == "." || name == ".." {
        Err("invalid filename".into())
    } else {
        Ok(name)
    }
}

impl Upload {
    /// Whether a stored file's name and type are ones this app would have accepted.
    pub(crate) fn check(value: &Value) -> bool {
        file_name(&value["name"]).as_deref() == Ok(value["name"].as_str().unwrap_or("")) && media_type(&value["mediaType"]).is_ok()
    }
    pub fn read_list(input: &mut Reader, key: &'static str, min: usize) -> Option<Vec<Self>> {
        let value = input.raw(key)?;
        let items = match input::list(min, MAX_FILES, |item| Ok(item.clone()))(value) {
            Ok(items) => items,
            Err(message) => {
                input.issue(key, message);
                return None;
            }
        };
        let mut uploads = Vec::new();
        for (index, item) in items.iter().enumerate() {
            let mut file = Reader::new(item);
            let upload = Self {
                name: file.required("name", file_name),
                media_type: file.optional("mediaType", media_type),
                data: file.required("dataBase64", input::text(0, 4 * MAX_BYTES.div_ceil(3))),
            };
            input.nested(&format!("{key}.{index}"), file.finish());
            uploads.push(upload);
        }
        Some(uploads)
    }
}

fn guess(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_lowercase().as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "heic" => "image/heic",
        "heif" => "image/heif",
        "tiff" | "tif" => "image/tiff",
        "svg" => "image/svg+xml",
        "pdf" => "application/pdf",
        "txt" => "text/plain",
        "md" => "text/markdown",
        "json" => "application/json",
        "csv" => "text/csv",
        "zip" => "application/zip",
        "mp4" => "video/mp4",
        "mov" => "video/quicktime",
        "mp3" => "audio/mpeg",
        _ => "application/octet-stream",
    }
}

fn from_row(row: &Row) -> rusqlite::Result<Attachment> {
    Ok(Attachment {
        id: row.get(0)?,
        task_id: row.get(1)?,
        name: row.get(2)?,
        media_type: row.get(3)?,
        size: row.get(4)?,
        sha256: row.get(5)?,
        created_at: row.get(6)?,
    })
}

impl Engine {
    pub fn attachments(&self, task_id: &str) -> Result<Vec<Attachment>> {
        self.all(&format!("SELECT {COLUMNS} FROM attachments WHERE task_id = ? ORDER BY rowid"), [task_id], from_row)
    }
    /// For a JSON array of task ids.
    pub(crate) fn attachments_of(&self, ids: &str) -> Result<Vec<Attachment>> {
        self.all(
            &format!("SELECT {COLUMNS} FROM attachments WHERE task_id IN (SELECT value FROM json_each(?)) ORDER BY rowid"),
            [ids],
            from_row,
        )
    }
    pub fn attachment(&self, task_id: &str, id: &str) -> Result<(Attachment, Vec<u8>)> {
        self.one(
            &format!("SELECT {COLUMNS}, content FROM attachments WHERE task_id = ? AND id = ?"),
            [task_id, id],
            |row| Ok((from_row(row)?, row.get(7)?)),
        )?
        .ok_or_else(|| Error::not_found("attachment", id))
    }
    pub fn add_attachments(&self, task_id: &str, files: &[Upload]) -> Result<()> {
        let existing = self.attachments(task_id)?;
        if existing.len() + files.len() > MAX_FILES {
            return Err(Error::validation("a task supports at most 20 attachments"));
        }
        let mut total: usize = existing.iter().map(|attachment| attachment.size as usize).sum();
        let mut decoded = Vec::new();
        for file in files {
            let data = STANDARD
                .decode(&file.data)
                .map_err(|_| Error::validation("invalid base64 attachment").with(json!({ "name": file.name })))?;
            if data.len() > MAX_BYTES {
                return Err(Error::validation("attachment exceeds 10 MiB").with(json!({ "name": file.name })));
            }
            total += data.len();
            decoded.push((file, data));
        }
        if total > MAX_TASK_BYTES {
            return Err(Error::validation("task attachments exceed 30 MiB in total"));
        }
        let now = self.now();
        for (file, data) in decoded {
            let kind = file.media_type.as_ref().map_or_else(|| guess(&file.name).to_string(), |kind| kind.to_lowercase());
            self.run(
                "INSERT INTO attachments (id, task_id, name, media_type, size, sha256, content, created_at) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
                params![
                    format!("a_{}", ids::uuid()),
                    task_id,
                    file.name,
                    kind,
                    data.len() as i64,
                    ids::hex(&Sha256::digest(&data)),
                    data,
                    now
                ],
            )?;
        }
        Ok(())
    }
    pub fn remove_attachments(&self, task_id: &str, ids: &[String]) -> Result<()> {
        let mut seen = HashSet::new();
        for id in ids.iter().filter(|id| seen.insert(*id)) {
            if self.run("DELETE FROM attachments WHERE task_id = ? AND id = ?", [task_id, id])? == 0 {
                return Err(Error::not_found("attachment", id));
            }
        }
        Ok(())
    }
    pub(crate) fn export_attachments(&self) -> Result<Vec<Value>> {
        self.all(&format!("SELECT {COLUMNS}, content FROM attachments ORDER BY rowid"), [], |row| {
            let mut value = json!(from_row(row)?);
            value["dataBase64"] = json!(STANDARD.encode(row.get_ref(7)?.as_blob()?));
            Ok(value)
        })
    }
}
