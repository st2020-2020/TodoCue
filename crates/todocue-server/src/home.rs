//! The data directory: where things are, the access token, and who is running on it.

use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    path::{Path, PathBuf},
    time::Duration,
};
use todocue_core::{error::Result, files, ids, Error};

pub const DEFAULT_PORT: u16 = 47831;

#[derive(Clone, Debug)]
pub struct Home(pub PathBuf);

impl Home {
    /// `--home`, then `TODOCUE_HOME`, then `~/.todocue`.
    pub fn resolve(explicit: Option<&str>) -> Self {
        let user = std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from).unwrap_or_default();
        let given = explicit.map(str::to_string).or_else(|| std::env::var("TODOCUE_HOME").ok().filter(|home| !home.is_empty()));
        let path = match given {
            None => user.join(".todocue"),
            Some(given) => match given.strip_prefix('~') {
                Some("") => user,
                Some(rest) if rest.starts_with(['/', '\\']) => user.join(&rest[1..]),
                _ => PathBuf::from(given),
            },
        };
        Self(std::path::absolute(&path).unwrap_or(path))
    }
    pub fn file(&self, name: &str) -> PathBuf {
        self.0.join(name)
    }
    pub fn database(&self) -> PathBuf {
        self.file("todocue.sqlite")
    }
    fn startup_error(&self) -> PathBuf {
        self.0.join("logs").join("startup-error.json")
    }
    pub fn prepare(&self) -> Result<()> {
        for name in ["logs", "backups", "bin"] {
            std::fs::create_dir_all(self.file(name))?;
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&self.0, std::fs::Permissions::from_mode(0o700));
        }
        Ok(())
    }
    /// The persistent API token, made on first use.
    pub fn token(&self) -> Result<String> {
        let path = self.file("token");
        if let Ok(token) = std::fs::read_to_string(&path) {
            if token.trim().len() >= 20 {
                return Ok(token.trim().into());
            }
        }
        let token = ids::secret();
        std::fs::write(&path, format!("{token}\n"))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
        }
        Ok(token)
    }

    pub fn publish(&self, base_url: &str, token: &str, started_at: &str) -> Result<()> {
        let info = json!({ "baseUrl": base_url, "token": token, "pid": std::process::id(), "startedAt": started_at,
            "runtimeVersion": todocue_core::VERSION });
        files::write_json(&self.file("connection.json"), &info)?;
        Ok(std::fs::write(self.file("runtime.pid"), format!("{}\n", std::process::id()))?)
    }
    /// Only what this process published.
    pub fn withdraw(&self) {
        let ours = |info: &Value| info["pid"] == std::process::id();
        if files::read_json(&self.file("connection.json")).as_ref().is_some_and(ours) {
            let _ = std::fs::remove_file(self.file("connection.json"));
            let _ = std::fs::remove_file(self.file("runtime.pid"));
        }
    }
    /// The runtime already serving this directory. It must accept our token: after a port change
    /// the old address can belong to another directory's runtime.
    pub fn running(&self) -> Option<(u64, String)> {
        let info = files::read_json(&self.file("connection.json"))?;
        let base = info["baseUrl"].as_str()?.to_string();
        let address: SocketAddr = base.strip_prefix("http://")?.parse().ok()?;
        let get = |path: &str| -> Option<String> {
            let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(1500)).ok()?;
            stream.set_read_timeout(Some(Duration::from_secs(3))).ok()?;
            let token = info["token"].as_str().unwrap_or_default();
            write!(stream, "GET {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n").ok()?;
            let mut reply = String::new();
            stream.read_to_string(&mut reply).ok()?;
            reply.starts_with("HTTP/1.1 200").then_some(reply)
        };
        let health = get("/v1/health")?;
        get("/v1/context")?;
        let body: Value = serde_json::from_str(health.split("\r\n\r\n").nth(1)?.trim()).ok()?;
        Some((body["pid"].as_u64()?, base))
    }

    /// The desktop app shows this instead of a bare "cannot connect".
    pub fn record_failure(&self, error: &Error) {
        let _ = std::fs::create_dir_all(self.file("logs"));
        let at = todocue_core::time::iso(todocue_core::time::Clock::now_ms(&todocue_core::time::SystemClock));
        let value = json!({ "at": at, "code": error.sqlite, "message": error.message });
        let _ = std::fs::write(self.startup_error(), value.to_string());
    }
    pub fn clear_failure(&self) {
        let _ = std::fs::remove_file(self.startup_error());
    }
}

/// `logs/runtime.log`, a line at a time.
pub fn log(home: Option<&Path>, level: &str, message: &str) {
    let at = todocue_core::time::iso(todocue_core::time::Clock::now_ms(&todocue_core::time::SystemClock));
    let line = format!("{at} [{level}] {message}\n");
    let file = home.map(|home| home.join("logs").join("runtime.log"));
    match file.and_then(|path| std::fs::OpenOptions::new().create(true).append(true).open(path).ok()) {
        Some(mut file) => {
            let _ = file.write_all(line.as_bytes());
        }
        None => eprint!("{line}"),
    }
}
