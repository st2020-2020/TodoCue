//! A place all the computers can reach: a folder that something else keeps in sync, or a WebDAV
//! server. Paths are `vault.json`, `devices/<name>` and `files/<name>`.

use super::{Problem, Reason, Result};
use crate::web;
use base64::{engine::general_purpose::STANDARD, Engine as _};
use std::{
    io::{ErrorKind, Write},
    path::PathBuf,
    time::UNIX_EPOCH,
};

const FOLDERS: [&str; 2] = ["devices", "files"];
const TIMEOUT_MS: i32 = 30_000;
const REPLY_LIMIT: usize = 128 * 1024 * 1024;
const PROPS: &str = r#"<?xml version="1.0" encoding="utf-8"?><propfind xmlns="DAV:"><prop><getetag/><getlastmodified/><getcontentlength/><resourcetype/></prop></propfind>"#;

/// `tag` changes whenever the content does.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub name: String,
    pub tag: String,
    /// Milliseconds, 0 when unknown.
    pub modified: i64,
}

#[derive(Clone)]
pub enum Storage {
    Folder(PathBuf),
    WebDav { root: String, authorization: Option<String> },
}

/// The cloud drive has the file open for a moment, to send or to receive it.
fn patiently<T>(mut work: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
    const SHARING_VIOLATION: i32 = 32;
    for _ in 0..4 {
        match work() {
            Err(error) if error.kind() == ErrorKind::PermissionDenied || error.raw_os_error() == Some(SHARING_VIOLATION) => {
                std::thread::sleep(std::time::Duration::from_millis(250));
            }
            done => return done,
        }
    }
    work()
}

fn folder_problem(error: &std::io::Error) -> Problem {
    let reason = if matches!(error.kind(), ErrorKind::StorageFull | ErrorKind::QuotaExceeded) { Reason::Full } else { Reason::Folder };
    Problem::new(reason, error.to_string())
}

impl Storage {
    pub fn web_dav(url: &str, user: &str, password: &str) -> Self {
        let authorization = (!user.is_empty() || !password.is_empty()).then(|| format!("Basic {}", STANDARD.encode(format!("{user}:{password}"))));
        Self::WebDav { root: format!("{}/TodoCue", url.trim_end_matches('/')), authorization }
    }

    /// Make the folders. Fails when the place itself cannot be used.
    pub fn prepare(&self) -> Result<()> {
        match self {
            Self::Folder(root) => {
                // Its parent must exist: a cloud drive that is not running must not turn into a plain folder.
                let parent = root.parent().unwrap_or(root);
                std::fs::metadata(parent).map_err(|error| folder_problem(&error))?;
                for folder in FOLDERS {
                    std::fs::create_dir_all(root.join(folder)).map_err(|error| folder_problem(&error))?;
                }
            }
            Self::WebDav { .. } => {
                // 405: it is already there.
                for folder in ["", "devices/", "files/"] {
                    self.call("MKCOL", folder, &[], "", &[405])?;
                }
            }
        }
        Ok(())
    }

    pub fn list(&self, folder: &str) -> Result<Vec<Entry>> {
        match self {
            Self::Folder(root) => list_folder(&root.join(folder)).map_err(|error| folder_problem(&error)),
            Self::WebDav { .. } => {
                let headers = "Depth: 1\nContent-Type: application/xml; charset=utf-8";
                let (_, body) = self.call("PROPFIND", &format!("{folder}/"), PROPS.as_bytes(), headers, &[])?;
                Ok(listing(&String::from_utf8_lossy(&body)))
            }
        }
    }

    pub fn read(&self, file: &str) -> Result<Option<Vec<u8>>> {
        match self {
            Self::Folder(root) => match patiently(|| std::fs::read(root.join(file))) {
                Ok(data) => Ok(Some(data)),
                Err(error) if error.kind() == ErrorKind::NotFound => Ok(None),
                Err(error) => Err(folder_problem(&error)),
            },
            Self::WebDav { .. } => {
                let (status, body) = self.call("GET", file, &[], "", &[404])?;
                Ok((status != 404).then_some(body))
            }
        }
    }

    pub fn write(&self, file: &str, data: &[u8]) -> Result<()> {
        match self {
            Self::Folder(root) => {
                // Whole or not at all, also for the program that copies the folder.
                let target = root.join(file);
                let temporary = root.join(format!("{file}.{}.tmp", std::process::id()));
                let written = std::fs::write(&temporary, data).and_then(|()| patiently(|| std::fs::rename(&temporary, &target)));
                written.map_err(|error| {
                    let _ = std::fs::remove_file(&temporary);
                    folder_problem(&error)
                })
            }
            Self::WebDav { .. } => self.call("PUT", file, data, "Content-Type: application/octet-stream", &[]).map(|_| ()),
        }
    }

    /// False when somebody else made it first.
    pub fn create(&self, file: &str, data: &[u8]) -> Result<bool> {
        match self {
            Self::Folder(root) => {
                match std::fs::OpenOptions::new().write(true).create_new(true).open(root.join(file)).and_then(|mut file| file.write_all(data)) {
                    Ok(()) => Ok(true),
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => Ok(false),
                    Err(error) => Err(folder_problem(&error)),
                }
            }
            Self::WebDav { .. } => {
                let headers = "Content-Type: application/octet-stream\nIf-None-Match: *";
                Ok(self.call("PUT", file, data, headers, &[412])?.0 != 412)
            }
        }
    }

    pub fn remove(&self, file: &str) -> Result<()> {
        match self {
            Self::Folder(root) => match patiently(|| std::fs::remove_file(root.join(file))) {
                Err(error) if error.kind() != ErrorKind::NotFound => Err(folder_problem(&error)),
                _ => Ok(()),
            },
            Self::WebDav { .. } => self.call("DELETE", file, &[], "", &[404]).map(|_| ()),
        }
    }

    fn call(&self, method: &str, file: &str, body: &[u8], headers: &str, accept: &[u16]) -> Result<(u16, Vec<u8>)> {
        let Self::WebDav { root, authorization } = self else { unreachable!("only for WebDAV") };
        let url = if file.is_empty() { root.clone() } else { format!("{root}/{file}") };
        let authorization = authorization.as_ref().map(|value| format!("Authorization: {value}"));
        let headers: Vec<&str> = authorization.as_deref().into_iter().chain([headers]).filter(|line| !line.is_empty()).collect();
        let request = web::Request { method, url: &url, headers: headers.join("\n"), body, limit: REPLY_LIMIT, timeout_ms: TIMEOUT_MS };
        let (status, reply) = web::send(&request).map_err(|error| Problem::new(Reason::Offline, error))?;
        if (200..300).contains(&status) || accept.contains(&status) {
            return Ok((status, reply));
        }
        let reason = match status {
            401 | 403 => Reason::Auth,
            404 | 409 => Reason::Folder,
            413 | 507 => Reason::Full,
            _ => Reason::Other,
        };
        Err(Problem::new(reason, format!("HTTP {status}")))
    }
}

fn list_folder(folder: &std::path::Path) -> std::io::Result<Vec<Entry>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let meta = entry.metadata()?;
        if meta.is_file() {
            let modified = meta.modified()?.duration_since(UNIX_EPOCH).unwrap_or_default();
            let tag = format!("{}-{}", meta.len(), modified.as_nanos());
            found.push(Entry { name: entry.file_name().to_string_lossy().into(), tag, modified: modified.as_millis() as i64 });
        }
    }
    Ok(found)
}

/// The files in a PROPFIND answer. Servers differ in their prefixes and in little else.
pub fn listing(xml: &str) -> Vec<Entry> {
    let mut found = Vec::new();
    let mut parts: Vec<usize> = tags(xml).into_iter().filter(|(name, _)| name == "response").map(|(_, at)| at).collect();
    parts.push(xml.len());
    for part in parts.windows(2).map(|pair| &xml[pair[0]..pair[1]]) {
        let tags = tags(part);
        let text = |wanted: &str| {
            let at = tags.iter().find(|(name, _)| name == wanted).map(|(_, at)| *at);
            let text = at.map_or("", |at| part[at..].split('<').next().unwrap_or("").trim());
            text.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&")
        };
        let href = text("href");
        if href.is_empty() || href.ends_with('/') || tags.iter().any(|(name, _)| name == "collection") {
            continue;
        }
        let (modified, tag) = (text("getlastmodified"), text("getetag"));
        let tag = if tag.is_empty() { format!("{modified}-{}", text("getcontentlength")) } else { tag };
        found.push(Entry { name: unescape(href.rsplit('/').next().unwrap_or("")), tag, modified: http_date(&modified).unwrap_or(0) });
    }
    found
}
/// Each start tag's name without its prefix, in lower case, and where its content starts.
fn tags(xml: &str) -> Vec<(String, usize)> {
    let mut found = Vec::new();
    for (open, _) in xml.match_indices('<') {
        let rest = &xml[open + 1..];
        let Some(end) = rest.find('>') else { break };
        if !rest.starts_with(['/', '?', '!']) {
            let name = rest[..end].split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("");
            found.push((name.rsplit(':').next().unwrap_or("").to_ascii_lowercase(), open + end + 2));
        }
    }
    found
}

/// `Wed, 13 Jan 2027 02:00:00 GMT`.
fn http_date(text: &str) -> Option<i64> {
    const MONTHS: &str = "JanFebMarAprMayJunJulAugSepOctNovDec";
    let mut parts = text.split_whitespace().skip(1);
    let (day, month, year, clock) = (parts.next()?, parts.next()?, parts.next()?, parts.next()?);
    let month = MONTHS.find(month).filter(|_| month.len() == 3)? / 3 + 1;
    todocue_core::time::ms(&format!("{year}-{month:02}-{day:0>2}T{clock}.000Z"))
}

fn unescape(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let escaped = (bytes[at] == b'%').then(|| text.get(at + 1..at + 3)).flatten().and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(escaped.unwrap_or(bytes[at]));
        at += if escaped.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_listings_different_servers_write() {
        let nutstore = r#"<?xml version="1.0" encoding="UTF-8" standalone="no"?><d:multistatus xmlns:d="DAV:" xmlns:s="http://ns.jianguoyun.com"><d:response><d:href>/dav/TodoCue/devices/</d:href><d:propstat><d:prop><d:getetag></d:getetag><d:resourcetype><d:collection/></d:resourcetype></d:prop></d:propstat></d:response><d:response><d:href>/dav/TodoCue/devices/0011223344556677.all</d:href><d:propstat><d:prop><d:getetag>fXaq-3</d:getetag><d:getlastmodified>Wed, 13 Jan 2027 02:00:00 GMT</d:getlastmodified><d:resourcetype/></d:prop></d:propstat></d:response></d:multistatus>"#;
        let entry = |name: &str, tag: &str, modified: i64| Entry { name: name.into(), tag: tag.into(), modified };
        assert_eq!(listing(nutstore), [entry("0011223344556677.all", "fXaq-3", 1_799_805_600_000)]);
        let apache = "<?xml version=\"1.0\"?>\n<multistatus xmlns=\"DAV:\">\n<response xmlns:lp1=\"DAV:\">\n<href>/x/a%20b.new</href><lp1:getetag>\"5-&amp;\"</lp1:getetag><lp1:getcontentlength>5</lp1:getcontentlength></response></multistatus>";
        assert_eq!(listing(apache), [entry("a b.new", "\"5-&\"", 0)]);
        assert_eq!(listing(""), []);
    }
}
