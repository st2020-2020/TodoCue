//! System notifications through the TodoCueNotifier helper (its contract is in
//! `apps/macos/README.md`), with osascript as the macOS fallback.

use serde_json::{json, Value};
use std::{
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

pub type Outcome = Result<Value, String>;

pub struct Delivered {
    pub channel: String,
    /// The notification took the buttons; their tickets must stay valid.
    pub buttons: bool,
}

pub trait Notifier: Send + Sync {
    /// `tickets` are the one-time buttons, for a helper that can show them.
    fn deliver(&self, payload: &Value, tickets: Option<&Value>) -> Result<Delivered, String>;
    fn status(&self) -> Value;
    fn authorize(&self) -> Value;
    fn open_settings(&self) -> Value;
    /// Whether buttons are worth issuing.
    fn takes_buttons(&self) -> bool {
        false
    }
}

const MISSING: &str = "NOTIFIER_UNAVAILABLE: TodoCueNotifier helper not found";

pub struct Helper {
    home: PathBuf,
    candidates: Vec<PathBuf>,
}

impl Helper {
    pub fn new(home: &Path) -> Self {
        let mut candidates: Vec<PathBuf> = std::env::var_os("TODOCUE_NOTIFIER").map(PathBuf::from).into_iter().collect();
        let beside = std::env::current_exe().ok().and_then(|exe| exe.parent().map(Path::to_path_buf));
        if cfg!(windows) {
            candidates.extend(beside.map(|dir| dir.join("TodoCueNotifier.exe")));
            candidates.push(home.join("bin").join("TodoCueNotifier.exe"));
        } else {
            let app = "TodoCueNotifier.app/Contents/MacOS/TodoCueNotifier";
            candidates.extend(beside.map(|dir| dir.join("../../Helpers").join(app)));
            candidates.push(home.join("bin").join(app));
            let user = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
            candidates.extend([user.join("Applications").join(app), Path::new("/Applications").join(app)]);
        }
        Self { home: home.into(), candidates }
    }
    fn helper(&self) -> Option<&PathBuf> {
        self.candidates.iter().find(|path| path.is_file())
    }
    /// Run the helper and read the one JSON line it prints, on failure too.
    fn run(&self, args: &[String], limit: Duration, tickets: Option<&Value>) -> Outcome {
        let helper = self.helper().ok_or(MISSING)?;
        let mut command = Command::new(helper);
        command.args(args).env_remove("TODOCUE_TOAST_TICKETS");
        // A click relaunches the helper without arguments, so it is told now which data it is for.
        if cfg!(windows) || args.first().is_some_and(|arg| arg == "deliver") {
            command.arg("--home").arg(&self.home);
        }
        if let Some(tickets) = tickets {
            command.env("TODOCUE_TOAST_TICKETS", tickets.to_string());
        }
        let output = run_limited(command, limit).map_err(|error| format!("helper failed: {error}"))?;
        let line = output.trim().lines().last().unwrap_or("");
        serde_json::from_str(line).map_err(|_| "helper returned invalid output".into())
    }
    fn language(&self, payload: &Value) -> Option<String> {
        let given = payload["language"].as_str().map(str::trim).filter(|language| !language.is_empty());
        given.map(str::to_string).or_else(|| {
            let settings = todocue_core::files::read_json(&self.home.join("desktop-preview-settings.json"))?;
            settings["language"].as_str().filter(|language| ["zh-CN", "en"].contains(language)).map(str::to_string)
        })
    }
    fn arguments(&self, payload: &Value, windows: bool) -> Vec<String> {
        let mut args = vec!["deliver".to_string(), "--id".into(), payload["id"].as_str().unwrap_or("").into()];
        let language = if windows { self.language(payload) } else { None };
        let primary = language.as_deref().and_then(|language| language.split(['-', '_']).next()).map(str::to_lowercase);
        for field in ["title", "body", "subtitle"] {
            let own = payload[field].as_str();
            let english = payload["english"][field].as_str().filter(|_| windows);
            let value = if primary.as_deref() == Some("en") { english.or(own) } else { own }.unwrap_or("");
            if !value.is_empty() || field == "title" {
                args.extend([format!("--{field}"), value.into()]);
            }
            // Without a known language the helper gets both and picks by the system's.
            if let (Some(english), None | Some(_)) = (english, primary.as_deref()) {
                if !matches!(primary.as_deref(), Some("en" | "zh")) {
                    args.extend([format!("--{field}-en"), english.into()]);
                }
            }
        }
        let flags =
            [("taskId", "--task-id"), ("periodicId", "--periodic-id"), ("occurrenceId", "--occurrence-id"), ("round", "--round"), ("thread", "--thread")];
        for (key, flag) in flags {
            match &payload[key] {
                Value::String(text) => args.extend([flag.into(), text.clone()]),
                Value::Number(number) => args.extend([flag.into(), number.to_string()]),
                _ => {}
            }
        }
        args.extend(language.into_iter().flat_map(|language| ["--language".into(), language]));
        if payload["sound"] != false {
            args.push("--sound".into());
        }
        args
    }
    fn osascript(payload: &Value) -> Result<Delivered, String> {
        let quote = |key: &str| payload[key].as_str().unwrap_or("").replace('\\', "\\\\").replace('"', "\\\"");
        let mut script = format!("display notification \"{}\" with title \"{}\"", quote("body"), quote("title"));
        if payload["subtitle"].is_string() {
            script += &format!(" subtitle \"{}\"", quote("subtitle"));
        }
        let mut command = Command::new("/usr/bin/osascript");
        command.args(["-e", &script]);
        run_limited(command, Duration::from_secs(10))?;
        Ok(Delivered { channel: "osascript".into(), buttons: false })
    }
    fn describe(&self, reply: Outcome, keep: bool) -> Value {
        let path = self.helper().map(|path| path.to_string_lossy());
        let reply = match reply {
            Ok(reply) => reply,
            Err(error) => {
                return json!({ "available": keep, "path": path, "authorization": "unknown", "detail": error })
            }
        };
        let style = reply["alertStyle"].as_str();
        let authorization = reply["authorization"]
            .as_str()
            .filter(|value| ["authorized", "provisional", "denied", "notDetermined"].contains(value))
            .unwrap_or("unknown");
        let detail = reply["detail"].as_str().map(str::to_string).or(style.map(|style| format!("alert style: {style}")));
        let mut status = json!({ "available": true, "path": path, "authorization": authorization, "detail": detail,
            "alertStyle": style, "needsSystemSettings": reply["needsSystemSettings"] == true });
        for key in ["visible", "registered"] {
            if reply[key].is_boolean() {
                status[key] = reply[key].clone();
            }
        }
        status
    }
}

impl Notifier for Helper {
    fn takes_buttons(&self) -> bool {
        cfg!(windows) && self.helper().is_some()
    }
    fn deliver(&self, payload: &Value, tickets: Option<&Value>) -> Result<Delivered, String> {
        if self.helper().is_none() {
            return if cfg!(target_os = "macos") { Self::osascript(payload) } else { Err(MISSING.into()) };
        }
        let reply = self.run(&self.arguments(payload, cfg!(windows)), Duration::from_secs(15), tickets)?;
        if reply["ok"] != true {
            let error = reply["error"].as_str().unwrap_or("helper reported failure");
            // A ticket must never reach a log or a client.
            return Err(if tickets.is_some() { redact(error) } else { error.into() });
        }
        let channel = reply["channel"].as_str().unwrap_or("helper");
        let toast = channel == "windows-toast";
        let channel = if tickets.is_some() && !toast { "helper" } else { channel };
        Ok(Delivered { channel: channel.into(), buttons: toast && reply["actions"] == true })
    }
    fn status(&self) -> Value {
        if self.helper().is_some() {
            return self.describe(self.run(&["status".into()], Duration::from_secs(10), None), false);
        }
        let fallback = cfg!(target_os = "macos");
        let detail = if fallback {
            "helper not installed; reminders fall back to osascript notifications (no click-through)"
        } else {
            "helper not installed"
        };
        json!({ "available": false, "path": null, "authorization": "unknown", "degraded": fallback, "detail": detail })
    }
    fn authorize(&self) -> Value {
        if self.helper().is_none() {
            return self.status();
        }
        // The one call that waits for a person to answer a prompt.
        self.describe(self.run(&["request".into()], Duration::from_secs(120), None), true)
    }
    fn open_settings(&self) -> Value {
        let reply = self.run(&["open-settings".into()], Duration::from_secs(10), None).unwrap_or_default();
        json!({ "ok": reply["ok"] == true, "url": reply["url"].as_str() })
    }
}

/// Replace anything that could be a ticket (64 hex digits).
fn redact(text: &str) -> String {
    let mut out = String::new();
    let mut run = String::new();
    for c in text.chars().chain(['\0']) {
        if c.is_ascii_hexdigit() {
            run.push(c);
            continue;
        }
        out += if run.len() >= 64 { "[redacted]" } else { &run };
        run.clear();
        if c != '\0' {
            out.push(c);
        }
    }
    out
}

/// Standard output of a command that must end in time. A helper's error line is output too, so the
/// exit code does not matter here.
///
/// Even starting it can take half a minute: a virus scanner looks at a program it has never seen
/// inside the very call that starts it. Whoever asked gets an answer in time all the same.
fn run_limited(command: Command, limit: Duration) -> Result<String, String> {
    let (sender, answer) = std::sync::mpsc::channel();
    std::thread::spawn(move || drop(sender.send(run_to_end(command, limit))));
    answer.recv_timeout(limit + Duration::from_millis(500)).unwrap_or_else(|_| Err("timed out".into()))
}
fn run_to_end(mut command: Command, limit: Duration) -> Result<String, String> {
    let start = Instant::now();
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x0800_0000);
    }
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|error| error.to_string())?;
    let mut stdout = child.stdout.take().ok_or("no output")?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = stdout.by_ref().take(1024 * 1024).read_to_string(&mut text);
        text
    });
    // One that starts after its time is up is stopped before it can show anything.
    while child.try_wait().map_err(|error| error.to_string())?.is_none() {
        if start.elapsed() > limit {
            let _ = child.kill();
            let _ = child.wait();
            return Err("timed out".into());
        }
        std::thread::sleep(Duration::from_millis(15));
    }
    reader.join().map_err(|_| "unreadable output".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn helper(home: &Path) -> Helper {
        Helper { home: home.into(), candidates: Vec::new() }
    }
    fn home(name: &str) -> PathBuf {
        let home = std::env::temp_dir().join(format!("todocue-notifier-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&home).unwrap();
        home
    }
    fn words(args: Vec<String>) -> String {
        args.join(" ")
    }

    // The same argument lists as packages/engine/test/notifier.test.ts.
    #[test]
    fn windows_gets_both_languages_until_one_is_known() {
        let home = home("lang");
        let settings = home.join("desktop-preview-settings.json");
        let _ = std::fs::remove_file(&settings);
        let payload = json!({ "id": "r_123", "taskId": "t_123", "title": "Reminder", "subtitle": "提醒", "english": { "subtitle": "Reminder" } });
        let both = "deliver --id r_123 --title Reminder --subtitle 提醒 --subtitle-en Reminder --task-id t_123 --sound";
        assert_eq!(words(helper(&home).arguments(&payload, true)), both);
        std::fs::write(&settings, r#"{"language":"unsupported"}"#).unwrap();
        assert_eq!(words(helper(&home).arguments(&payload, true)), both);

        std::fs::write(&settings, r#"{"language":"en"}"#).unwrap();
        let payload = json!({ "id": "n_1", "title": "用户标题", "body": "喝水", "english": { "body": "Drink water" }, "periodicId": "p_1", "sound": false });
        assert_eq!(
            words(helper(&home).arguments(&payload, true)),
            "deliver --id n_1 --title 用户标题 --body Drink water --periodic-id p_1 --language en"
        );
        let mut chinese = payload.clone();
        chinese["language"] = json!("zh-CN");
        assert!(words(helper(&home).arguments(&chinese, true)).contains("喝水"));
        assert_eq!(words(helper(&home).arguments(&payload, false)), "deliver --id n_1 --title 用户标题 --body 喝水 --periodic-id p_1");
        std::fs::remove_dir_all(home).unwrap();
    }

    #[test]
    fn tickets_are_redacted_and_a_missing_helper_is_said_plainly() {
        assert_eq!(redact(&format!("bad {}!", "a1".repeat(32))), "bad [redacted]!");
        assert_eq!(redact("code abc"), "code abc");
        let home = home("missing");
        assert_eq!(helper(&home).open_settings(), json!({ "ok": false, "url": null }));
        assert_eq!(helper(&home).status()["available"], false);
        std::fs::remove_dir_all(home).unwrap();
    }
}
