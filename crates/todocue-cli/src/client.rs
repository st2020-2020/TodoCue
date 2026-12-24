//! Requests to the runtime over HTTP, as any other local client makes them.

use serde_json::Value;
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    time::Duration,
};
use todocue_server::{
    core::{files, Code, Error, Result},
    home::Home,
};

pub struct Client {
    address: SocketAddr,
    token: String,
    origin: String,
}

pub fn encode(text: &str) -> String {
    text.bytes().fold(String::new(), |mut out, b| {
        if b.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&b) {
            out.push(b as char);
        } else {
            out += &format!("%{b:02X}");
        }
        out
    })
}
/// Null is left out and a list is joined with commas.
pub fn query(fields: &Value) -> String {
    let pairs: Vec<String> = fields
        .as_object()
        .into_iter()
        .flatten()
        .filter_map(|(key, value)| {
            let text = match value {
                Value::Null => return None,
                Value::String(text) => text.clone(),
                Value::Array(items) => {
                    items.iter().map(|item| item.as_str().map_or_else(|| item.to_string(), str::to_string)).collect::<Vec<_>>().join(",")
                }
                other => other.to_string(),
            };
            Some(format!("{}={}", encode(key), encode(&text)))
        })
        .collect();
    if pairs.is_empty() { String::new() } else { format!("?{}", pairs.join("&")) }
}

impl Client {
    pub fn connect(home: &Home, origin: &str) -> Result<Self> {
        let info = files::read_json(&home.file("connection.json")).unwrap_or_default();
        let address = info["baseUrl"].as_str().and_then(|url| url.strip_prefix("http://")?.trim_end_matches('/').parse().ok());
        match (address, info["token"].as_str()) {
            (Some(address), Some(token)) => Ok(Self { address, token: token.into(), origin: origin.into() }),
            _ => Err(Error::new(Code::Unavailable, "TodoCue runtime is not running (no connection file)").with(serde_json::json!({
                "hint": "run `todocue service start`, or `todocue serve` in a terminal, or `todocue install` for first-time setup"
            }))),
        }
    }
    pub fn get(&self, path: &str) -> Result<Value> {
        self.send("GET", path, None, None)
    }
    pub fn post(&self, path: &str, body: &Value) -> Result<Value> {
        self.send("POST", path, Some(body), None)
    }
    /// `key` makes a retry of the same request safe.
    pub fn send(&self, method: &str, path: &str, body: Option<&Value>, key: Option<&str>) -> Result<Value> {
        let (status, reply) = self.exchange(method, path, body, key).map_err(|error| {
            Error::new(Code::Unavailable, format!("cannot reach the TodoCue runtime at {}: {error}", self.address))
        })?;
        let value: Value = serde_json::from_slice(&reply).unwrap_or_default();
        if (200..300).contains(&status) {
            return Ok(value);
        }
        let error = &value["error"];
        let code = error["code"].as_str().and_then(Code::from_name).unwrap_or(Code::Internal);
        let message = error["message"].as_str().map_or_else(|| format!("HTTP {status}"), str::to_string);
        Err(Error { details: error.get("details").cloned(), ..Error::new(code, message) })
    }
    fn exchange(&self, method: &str, path: &str, body: Option<&Value>, key: Option<&str>) -> std::io::Result<(u16, Vec<u8>)> {
        let mut stream = TcpStream::connect_timeout(&self.address, Duration::from_secs(3))?;
        // The prompt for notifications waits for a person.
        let patience = if path.starts_with("/notifications/") { 130 } else { 30 };
        stream.set_read_timeout(Some(Duration::from_secs(patience)))?;
        stream.set_nodelay(true)?;
        let body = body.map(Value::to_string);
        let clean = |text: &str| text.chars().filter(|c| !c.is_control()).collect::<String>();
        let mut head = format!(
            "{method} /v1{path} HTTP/1.1\r\nHost: {}\r\nAuthorization: Bearer {}\r\nX-TodoCue-Origin: {}\r\nConnection: close\r\n",
            self.address,
            clean(&self.token),
            clean(&self.origin)
        );
        if let Some(key) = key {
            head += &format!("Idempotency-Key: {}\r\n", clean(key));
        }
        if let Some(body) = &body {
            head += &format!("Content-Type: application/json\r\nContent-Length: {}\r\n", body.len());
        }
        head += "\r\n";
        stream.write_all(head.as_bytes())?;
        stream.write_all(body.unwrap_or_default().as_bytes())?;
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply)?;
        let broken = || std::io::Error::new(std::io::ErrorKind::InvalidData, "unexpected reply");
        let end = reply.windows(4).position(|bytes| bytes == b"\r\n\r\n").ok_or_else(broken)?;
        let head = String::from_utf8_lossy(&reply[..end]).to_ascii_lowercase();
        let status = head.split(' ').nth(1).and_then(|status| status.parse().ok()).ok_or_else(broken)?;
        let body = reply.split_off(end + 4);
        // A Node runtime from an earlier version may answer in chunks.
        let body = if head.contains("transfer-encoding: chunked") { unchunk(&body).ok_or_else(broken)? } else { body };
        Ok((status, body))
    }
}
fn unchunk(mut bytes: &[u8]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    loop {
        let end = bytes.windows(2).position(|pair| pair == b"\r\n")?;
        let size = usize::from_str_radix(std::str::from_utf8(&bytes[..end]).ok()?.split(';').next()?.trim(), 16).ok()?;
        if size == 0 {
            return Some(out);
        }
        out.extend_from_slice(bytes.get(end + 2..end + 2 + size)?);
        bytes = bytes.get(end + 4 + size..)?;
    }
}
