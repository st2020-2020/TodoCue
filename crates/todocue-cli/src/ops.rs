//! Running, installing and checking the runtime.

use crate::{args::Parsed, client::Client, show::text, tasks::Shown};
use serde_json::{json, Value};
use todocue_server::{
    core::{db, time::SystemClock, Code, Engine, Error, Result, VERSION},
    home::Home,
    notifier::{Helper, Notifier},
    Host, Options,
};

/// `None`: the command does not belong here.
pub fn run(home: &Home, p: &Parsed) -> Option<Result<Shown>> {
    Some(match p.command {
        "serve" => serve(home, p),
        "export" => export(home, p),
        "doctor" => doctor(home, p),
        "bootstrap" | "install" | "windows-integration" => service::run(home, p),
        name if name.starts_with("service ") => service::run(home, p),
        _ => return None,
    })
}

fn port(p: &Parsed) -> Result<Option<u16>> {
    p.get("port").map(|port| port.parse().map_err(|_| Error::validation("--port requires a port number"))).transpose()
}

fn serve(home: &Home, p: &Parsed) -> Result<Shown> {
    let timezone = std::env::var("TODOCUE_TZ").ok().filter(|zone| !zone.is_empty());
    let host = Host::start(Options { home: home.clone(), port: port(p)?, timezone, notifier: None })?;
    println!("listening on {}", host.base_url);
    loop {
        std::thread::park();
    }
}

fn export(home: &Home, p: &Parsed) -> Result<Shown> {
    let bundle = if home.running().is_some() {
        Client::connect(home, "cli")?.get("/export")?
    } else {
        let database = home.database();
        if !database.is_file() {
            return Err(Error::new(Code::NotFound, format!("no database at {}", database.display())));
        }
        let opened = db::open(Some(&database), Some(&home.file("backups")))?;
        Engine::new(opened.db, Box::new(SystemClock), None)?.export()?
    };
    let Some(out) = p.get("out") else {
        let whole = serde_json::to_string_pretty(&bundle)?;
        return Ok((bundle, whole));
    };
    std::fs::write(out, serde_json::to_string_pretty(&bundle)? + "\n")
        .map_err(|error| Error::internal(format!("cannot write {out}: {error}")))?;
    Ok((json!({ "out": out }), format!("exported to {out}")))
}

fn doctor(home: &Home, p: &Parsed) -> Result<Shown> {
    let mut checks: Vec<Value> = Vec::new();
    let mut add = |name: &str, level: &str, detail: String| {
        checks.push(json!({ "name": name, "ok": level == "ok", "level": level, "detail": detail }));
    };
    let warn = |ok: bool| if ok { "ok" } else { "warn" };
    let (path, database) = (home.0.display().to_string(), home.database());
    let found = home.0.is_dir();
    add("home", warn(found), if found { path.clone() } else { format!("{path} missing; run `todocue install`") });
    let found = database.is_file();
    let detail = if found { database.display().to_string() } else { "no database yet (created on first runtime start)".into() };
    add("database", warn(found), detail);
    let (ready, detail) = service::state(home);
    add("launchAgent", warn(ready), detail);
    let notifier = Helper::new(&home.0);
    let status = notifier.status();
    let helper = status["path"].as_str();
    let missing = if cfg!(windows) {
        "TodoCueNotifier.exe not found; reinstall the Windows app and open it once"
    } else {
        "TodoCueNotifier not found; reminders fall back to osascript (no click-through)"
    };
    add("notifierHelper", warn(helper.is_some()), helper.unwrap_or(missing).into());
    let running = home.running();
    match &running {
        Some((pid, base)) => add("runtime", "ok", format!("reachable at {base} (pid {pid})")),
        None => add("runtime", "error", "not reachable; run `todocue service start` or `todocue serve`".into()),
    }
    // Needs only the helper, so it works with the runtime down.
    if p.has("open-notification-settings") {
        let reply = notifier.open_settings();
        let opened = reply["ok"] == true;
        let detail = if opened {
            format!("opened {}", text(&reply["url"]))
        } else if cfg!(windows) {
            "could not open Windows Settings; open Settings > System > Notifications > TodoCue".into()
        } else {
            "could not open System Settings; open it manually: System Settings › Notifications › TodoCueNotifier".into()
        };
        add("notificationSettings", warn(opened), detail);
    }
    let allowed = |value: &Value| matches!(value["authorization"].as_str(), Some("authorized" | "provisional"));
    let mut report = Value::Null;
    if running.is_some() {
        let client = Client::connect(home, "cli")?;
        if p.has("request-notifications") {
            let reply = client.post("/notifications/request-authorization", &json!({}))?;
            if reply["needsSystemSettings"] == true {
                add("notificationSettings", "warn", if cfg!(windows) {
                    "Enable TodoCue in Settings > Notifications, or run `todocue doctor --open-notification-settings`"
                } else {
                    "macOS will not prompt again — enable TodoCueNotifier in System Settings › Notifications, or run `todocue doctor --open-notification-settings`"
                }.into());
            }
            add("notificationRequest", warn(allowed(&reply)), format!("authorization now: {}", text(&reply["authorization"])));
        }
        report = client.get("/doctor")?;
        for check in report["checks"].as_array().into_iter().flatten() {
            if !checks.iter().any(|known| known["name"] == check["name"]) {
                checks.push(check.clone());
            }
        }
        let counts = &report["counts"];
        let (failed, zone) = (counts["failedReminders"] == 0, text(&report["timezone"]).to_string());
        checks.push(json!({ "name": "reminders", "ok": failed, "level": warn(failed),
            "detail": format!("{} pending, {} failed", counts["pendingReminders"], counts["failedReminders"]) }));
        checks.push(json!({ "name": "timezone", "ok": true, "level": "ok", "detail": zone }));
    } else if helper.is_some() {
        let level = if status["authorization"] == "denied" { "error" } else { warn(allowed(&status)) };
        checks.push(json!({ "name": "notificationAuthorization", "ok": level == "ok", "level": level,
            "detail": format!("authorization: {}", text(&status["authorization"])) }));
    }
    let ok = checks.iter().all(|check| check["level"] != "error");
    let mut out = vec![format!("TodoCue doctor · cli {VERSION} · Rust")];
    out.extend(checks.iter().map(|check| {
        let mark = match text(&check["level"]) {
            "ok" => "✓",
            "warn" => "!",
            _ => "✗",
        };
        format!("{mark} {:26} {}", text(&check["name"]), text(&check["detail"]))
    }));
    out.push(if ok { "\nall critical checks passed" } else { "\nsome checks failed" }.into());
    let value = json!({ "ok": ok, "cliVersion": VERSION, "node": null, "home": path, "checks": checks, "runtime": report });
    Ok((value, out.join("\n")))
}

#[cfg(windows)]
mod service {
    use super::*;
    use std::{path::PathBuf, time::Duration};
    use todocue_service::{installer, reachable, wait_reachable, Install, POINTER};

    /// The folder of the installed app: where this program is, or where its copy in the data
    /// directory came from.
    fn app() -> Result<PathBuf> {
        let exe = std::env::current_exe()?;
        let dir = exe.parent().map(PathBuf::from).unwrap_or_default();
        let noted = std::fs::read_to_string(dir.join(POINTER)).ok();
        Ok(noted.and_then(|root| Some(PathBuf::from(root.trim()).parent()?.to_path_buf())).unwrap_or(dir))
    }
    fn install(home: &Home) -> Result<Install> {
        Ok(Install::new(&app()?, &home.0))
    }
    fn say(error: String) -> Error {
        Error::internal(error)
    }
    pub fn state(home: &Home) -> (bool, String) {
        let Ok(install) = install(home) else { return (false, "Windows user task not installed".into()) };
        let status = install.status();
        let detail = match (status.installed, &status.running) {
            (false, _) => "Windows user task not installed",
            (true, Some(_)) => "Windows user task running",
            (true, None) => "Windows user task installed; runtime offline",
        };
        (status.installed && status.running.is_some(), detail.into())
    }

    pub fn run(home: &Home, p: &Parsed) -> Result<Shown> {
        let install = install(home)?;
        let healthy = |seconds: u64| wait_reachable(&install.home, Duration::from_secs(seconds));
        match p.command {
            "windows-integration" => {
                if !["stop", "start", "uninstall"].contains(&p.arg(0)) {
                    return Err(Error::internal("Invalid Windows installer action"));
                }
                installer(&install.app, p.arg(0)).map_err(say)?;
                Ok((json!({ "ok": true }), String::new()))
            }
            "bootstrap" | "install" => {
                let cli = install.bootstrap().map_err(say)?;
                let mut value = json!({ "running": true, "cli": cli, "app": install.app });
                if p.command == "bootstrap" {
                    return Ok((value, "TodoCue runtime is ready".into()));
                }
                value["authorization"] = if p.has("skip-notifications") {
                    Value::Null
                } else {
                    Client::connect(home, "cli")?.post("/notifications/request-authorization", &json!({}))?
                };
                Ok((value, format!("TodoCue installed; data: {}", install.home.display())))
            }
            "service install" => {
                home.prepare()?;
                let file = install.install(port(p)?).map_err(say)?;
                let up = healthy(15);
                let state = if up {
                    "is running".into()
                } else {
                    format!("did not report healthy; check {}", home.file("logs").display())
                };
                let text = format!("installed {}\nruntime {state}", file.display());
                Ok((json!({ "plist": file, "running": up }), text))
            }
            "service uninstall" => {
                let removed = install.uninstall().map_err(say)?;
                let text = if removed {
                    format!("removed Windows user task; data kept in {}", install.home.display())
                } else {
                    "service was not installed".into()
                };
                Ok((json!({ "removed": removed }), text))
            }
            "service start" | "service restart" => {
                if p.command == "service restart" {
                    install.stop().map_err(say)?;
                }
                install.start().map_err(say)?;
                let up = healthy(15);
                let text = match (p.command, up) {
                    ("service start", true) => "runtime is running",
                    ("service start", false) => "runtime not healthy yet",
                    (_, true) => "runtime restarted",
                    _ => "runtime not healthy after restart",
                };
                Ok((json!({ "running": up }), text.into()))
            }
            "service stop" => {
                install.stop().map_err(say)?;
                let alive = reachable(&install.home);
                let text = alive.as_ref().map_or("runtime stopped".into(), |running| {
                    format!("runtime still reachable (pid {}); it may have been started manually", running.pid)
                });
                Ok((json!({ "running": alive.is_some(), "out": "" }), text))
            }
            _ => {
                let status = install.status();
                let (_, detail) = state(home);
                let runtime = status.running.as_ref().map(|r| {
                    json!({ "baseUrl": r.base_url, "pid": r.pid, "startedAt": r.started_at, "runtimeVersion": r.version })
                });
                let line = status.running.as_ref().map_or("runtime: not reachable".into(), |r| {
                    format!("runtime: reachable at {} (pid {}, v{})", r.base_url, r.pid, r.version)
                });
                let agent = json!({ "installed": status.installed, "loaded": status.running.is_some(),
                    "pid": status.running.as_ref().map(|r| r.pid), "detail": detail });
                Ok((json!({ "launchAgent": agent, "runtime": runtime }), format!("Windows user task: {detail}\n{line}")))
            }
        }
    }
}
#[cfg(not(windows))]
mod service {
    use super::*;
    pub fn state(_: &Home) -> (bool, String) {
        (false, "Foreground runtime; background service is not installed".into())
    }
    pub fn run(_: &Home, _: &Parsed) -> Result<Shown> {
        Err(Error::internal("This build manages the background service on Windows only; use `todocue serve`"))
    }
}
