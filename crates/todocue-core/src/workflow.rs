//! What an agent notes about a task (folder, branch, links, progress) and the one outside event the
//! task may wait for. Closing the task clears the wait (database trigger).

use crate::{
    engine::Engine,
    error::{Error, Result},
    ids,
    input::{self, Reader},
};
use rusqlite::params;
use serde_json::{json, Map, Value};

const KINDS: &[&str] = &["build", "test", "pr", "file", "reply"];

/// Control characters and the ones that reorder text on screen.
fn control(text: &str) -> bool {
    text.chars().any(|c| c <= '\u{1f}' || matches!(c, '\u{7f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}'))
}
fn line(value: &Value) -> input::Check<String> {
    let text = input::trimmed(1, 4096)(value)?;
    if control(&text) { Err("Invalid input".into()) } else { Ok(text) }
}
/// HTTPS, with a host and without credentials.
pub fn is_url(value: &str) -> bool {
    let Some(rest) = value.get(..8).filter(|scheme| scheme.eq_ignore_ascii_case("https://")).map(|_| &value[8..]) else {
        return false;
    };
    if control(value) || value.contains(|c: char| c.is_whitespace() || c == '\\') {
        return false;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let (host, port) = match authority.rsplit_once(':') {
        Some((host, port)) if !authority.ends_with(']') => (host, port),
        _ => (authority, ""),
    };
    let bracketed = host.starts_with('[') && host.ends_with(']') && host.contains(':');
    !host.is_empty()
        && (port.is_empty() || port.parse::<u16>().is_ok())
        && (bracketed || !host.contains(['@', '[', ']', ':', '<', '>', '^', '|', '%', '"', '`', '{', '}']))
}
/// An absolute local path, POSIX or with a drive letter.
pub fn is_path(value: &str) -> bool {
    if control(value) || value.split(['\\', '/']).any(|part| part == "..") {
        return false;
    }
    if value.starts_with('/') {
        return !value.starts_with("//") && !value.contains('\\');
    }
    let bytes = value.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && matches!(bytes[2], b'\\' | b'/')
        && !value[2..].contains(['<', '>', ':', '"', '|', '?', '*'])
        && !value[3..].split(['\\', '/']).any(reserved)
}
/// `con`, `nul.txt`, `com1 ` and the like name devices on Windows.
fn reserved(part: &str) -> bool {
    let stem = part.split('.').next().unwrap_or("").trim_end_matches(' ').to_ascii_lowercase();
    matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
        || stem.len() == 4 && (stem.starts_with("com") || stem.starts_with("lpt")) && stem.as_bytes()[3].is_ascii_digit()
}
fn is_branch(value: &str) -> bool {
    let word = |c: char| c.is_alphanumeric() || c == '_';
    value.chars().next().is_some_and(word)
        && value.chars().count() <= 255
        && value.chars().all(|c| word(c) || matches!(c, '.' | '/' | '-'))
        && !value.split('/').any(|part| {
            part.is_empty() || part.starts_with('.') || part.ends_with('.') || part.ends_with(".lock") || part.contains("..")
        })
}
fn checked(ok: fn(&str) -> bool, message: &'static str) -> impl Fn(&Value) -> input::Check<Value> {
    move |value| line(value).and_then(|text| if ok(&text) { Ok(json!(text)) } else { Err(message.into()) })
}

/// The stored form: only the known fields, trimmed.
pub fn context(value: &Value) -> Result<Value> {
    const PATH: &str = "Expected an absolute local path";
    const LINK: &str = "Expected an HTTPS URL without credentials";
    let mut input = Reader::new(value);
    let mut out = Map::new();
    let mut keep = |key: &str, value: Option<Value>| value.map(|value| out.insert(key.into(), value));
    keep("directory", input.optional("directory", checked(is_path, PATH)));
    let repository = checked(|text| is_path(text) || is_url(text), "Expected a local repository or HTTPS URL");
    keep("repository", input.optional("repository", repository));
    keep("branch", input.optional("branch", checked(is_branch, "Invalid input")));
    let file = input.optional("file", checked(is_path, PATH));
    let line = input.optional("line", input::int(1, 2_147_483_647));
    if line.is_some() && file.is_none() {
        input.issue("line", "Line requires a file");
    }
    keep("file", file);
    keep("line", line.map(|line| json!(line)));
    for key in ["conversationUrl", "webUrl"] {
        keep(key, input.optional(key, checked(is_url, LINK)));
    }
    for key in ["progress", "blockers", "nextStep"] {
        keep(key, input.optional(key, |value| input::trimmed(1, 4000)(value).map(|text| json!(text))));
    }
    input.finish()?;
    Ok(Value::Object(out))
}

pub struct Claim {
    pub triggered: bool,
    pub status: String,
    /// The notification to send, unless it is being kept quiet.
    pub payload: Option<Value>,
    pub wait_id: String,
}

pub struct Workflow<'e>(&'e Engine);
impl Engine {
    pub fn workflow(&self) -> Workflow<'_> {
        Workflow(self)
    }
}

impl Workflow<'_> {
    fn read(&self, id: &str) -> Result<Value> {
        let row: Option<(i64, String, Option<String>)> =
            self.0.one("SELECT version, context, wait_data FROM task_workflows WHERE task_id = ?", [id], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?))
            })?;
        let Some((version, context, wait)) = row else { return Ok(json!({ "version": 0, "context": {}, "wait": null })) };
        let wait: Option<Value> = wait.map(|wait| serde_json::from_str(&wait)).transpose()?;
        Ok(json!({ "version": version, "context": serde_json::from_str::<Value>(&context)?, "wait": wait }))
    }
    fn save(&self, id: &str, mut state: Value) -> Result<Value> {
        state["version"] = json!(state["version"].as_i64().unwrap_or(0) + 1);
        let wait = state["wait"].is_object().then(|| state["wait"].to_string());
        self.0.run(
            "INSERT INTO task_workflows (task_id, version, context, wait_data) VALUES (?, ?, ?, ?)
      ON CONFLICT(task_id) DO UPDATE SET version = excluded.version, context = excluded.context, wait_data = excluded.wait_data",
            params![id, state["version"].as_i64(), state["context"].to_string(), wait],
        )?;
        self.0.queue("task.updated", Some(id), None);
        Ok(state)
    }
    pub fn get(&self, id: &str) -> Result<Value> {
        self.0.task(id)?;
        self.read(id)
    }
    pub fn patch(&self, id: &str, value: &Value) -> Result<Value> {
        let mut input = Reader::new(value);
        let expected = input.required("expectedVersion", input::int(0, i64::MAX));
        let context = input.raw("context").map(|value| {
            let parsed = context(value);
            input.nested("context", parsed.clone().map(|_| ()));
            parsed.unwrap_or_default()
        });
        let wait = input.nullable("wait", input::one_of(KINDS));
        if context.is_none() && wait.is_none() {
            input.issue("", "Specify context or wait");
        }
        input.finish()?;
        self.0.tx(|| {
            let task = self.0.task(id)?;
            let mut state = self.read(id)?;
            Engine::check_version(id, state["version"].as_i64().unwrap_or(0), Some(expected))?;
            if matches!(wait, Some(Some(_))) && !task.open() {
                return Err(Error::invalid_state("Only open tasks can wait for events"));
            }
            if let Some(context) = context {
                state["context"] = context;
            }
            if let Some(kind) = wait {
                state["wait"] = kind.map_or(Value::Null, |kind| {
                    json!({ "waitId": ids::uuid(), "kind": kind, "status": "waiting", "receivedAt": null })
                });
            }
            self.save(id, state)
        })
    }

    /// The awaited event happened.
    pub fn claim(&self, id: &str, value: &Value) -> Result<Claim> {
        let mut input = Reader::new(value);
        let wait_id = input.required("waitId", input::uuid);
        let kind = input.required("kind", input::one_of(KINDS));
        input.finish()?;
        self.0.tx(|| {
            let task = self.0.task(id)?;
            let mut state = self.read(id)?;
            if !task.open() || state["wait"]["waitId"] != wait_id || state["wait"]["kind"] != kind {
                return Err(Error::invalid_state("No matching wait for this task"));
            }
            let status = state["wait"]["status"].as_str().unwrap_or_default().to_string();
            if status != "waiting" {
                return Ok(Claim { triggered: false, status, payload: None, wait_id });
            }
            let quiet = self.0.quiet(false)?;
            let status = if quiet.busy() { "quiet" } else { "received" };
            state["wait"]["status"] = json!(status);
            state["wait"]["receivedAt"] = json!(self.0.now());
            self.save(id, state)?;
            let (chinese, english) = match kind.as_str() {
                "build" => ("构建已结束", "Build finished"),
                "test" => ("测试已结束", "Tests finished"),
                "pr" => ("PR 已合并", "Pull request merged"),
                "file" => ("文件已生成", "File generated"),
                _ => ("已收到回复", "Reply received"),
            };
            let payload = json!({ "id": format!("workflow-{wait_id}"), "taskId": id, "title": task.title,
                "body": chinese, "english": { "body": english } });
            let payload = (!quiet.busy()).then(|| crate::policy::content(payload, quiet.privacy));
            Ok(Claim { triggered: true, status: status.into(), payload, wait_id })
        })
    }
    /// How the notification went, unless the wait was replaced or closed meanwhile.
    pub fn settle(&self, id: &str, wait_id: &str, delivered: bool) -> Result<()> {
        self.0.tx(|| {
            let mut state = self.read(id)?;
            if state["wait"]["waitId"] == wait_id && state["wait"]["status"] == "received" {
                state["wait"]["status"] = json!(if delivered { "submitted" } else { "failed" });
                self.save(id, state)?;
            }
            Ok(())
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn links_paths_and_branches() {
        for good in ["https://example.com", "HTTPS://a.b/c?d#e", "https://a.b:8443/x", "https://[::1]/x"] {
            assert!(is_url(good), "{good}");
        }
        for bad in ["http://a.b", "https://", "https://u:p@a.b", "https://a.b/ x", "https:///a", "https://a.b:99999", "https://a\\b"] {
            assert!(!is_url(bad), "{bad}");
        }
        for good in ["/home/me", "C:\\work\\a.txt", "d:/x"] {
            assert!(is_path(good), "{good}");
        }
        for bad in ["//server", "\\\\server\\x", "C:\\a\\..\\b", "C:\\con.txt", "C:\\a:b", "C:x", "relative", "/a\\b"] {
            assert!(!is_path(bad), "{bad}");
        }
        assert!(is_branch("feat/中文-1.2") && !is_branch("a..b") && !is_branch("x/.y") && !is_branch("-x") && !is_branch("a.lock"));
    }
}
