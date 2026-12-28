//! Attachments from local paths. Only the command line and MCP read files; the runtime never opens
//! a path it is given.

use base64::{engine::general_purpose::STANDARD, Engine};
use serde_json::{json, Value};
use std::io::Read;
use todocue_server::core::{Error, Result};

const FILE: u64 = 10 * 1024 * 1024;
const TOTAL: usize = 30 * 1024 * 1024;

pub fn read(paths: &[String]) -> Result<Vec<Value>> {
    if paths.len() > 20 {
        return Err(Error::validation("at most 20 attachments per task"));
    }
    let mut total = 0;
    let mut files = Vec::new();
    for path in paths {
        let about = json!({ "path": path });
        let cannot = |error: std::io::Error| Error::internal(format!("cannot read {path}: {error}"));
        let file = std::fs::File::open(path).map_err(cannot)?;
        let meta = file.metadata().map_err(cannot)?;
        if !meta.is_file() {
            return Err(Error::validation("attachment must be a regular file").with(about));
        }
        let mut data = Vec::new();
        file.take(FILE + 1).read_to_end(&mut data).map_err(cannot)?;
        if data.len() as u64 > FILE {
            return Err(Error::validation("attachment exceeds 10 MiB").with(about));
        }
        if data.len() as u64 != meta.len() {
            return Err(Error::validation("attachment changed while reading; retry").with(about));
        }
        total += data.len();
        if total > TOTAL {
            return Err(Error::validation("attachments exceed 30 MiB in total"));
        }
        let name = std::path::Path::new(path).file_name().unwrap_or_default().to_string_lossy();
        files.push(json!({ "name": name, "dataBase64": STANDARD.encode(data) }));
    }
    Ok(files)
}
