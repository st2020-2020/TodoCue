use crate::{home_id, normalize, same_path, signal, Result, StopSignal};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::{SocketAddr, TcpStream},
    os::windows::process::CommandExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
    ptr::null,
    time::{Duration, Instant},
};
use windows_registry::{Type, CURRENT_USER};
use windows_sys::Win32::{
    Foundation::CloseHandle,
    System::Threading::{CreateProcessW, PROCESS_INFORMATION, STARTUPINFOW},
    UI::WindowsAndMessaging::{SendMessageTimeoutW, HWND_BROADCAST, SMTO_ABORTIFHUNG, WM_SETTINGCHANGE},
};

const NO_WINDOW: u32 = 0x0800_0000;
const DETACHED: u32 = 0x0000_0008;
/// HRESULT of ERROR_FILE_NOT_FOUND
const NOT_FOUND: u32 = 0x8007_0002;
const MANIFEST: &str = "windows-runtime.json";
/// Beside `todocue.exe` in the data directory: which installation it belongs to.
pub const POINTER: &str = "todocue-runtime-path.txt";

fn text(error: impl std::fmt::Display) -> String {
    error.to_string()
}
fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_slice(&std::fs::read(path).ok()?).ok()
}
fn write_json(path: &Path, value: &Value) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(text)?;
    }
    let temporary = path.with_extension(format!("{}.tmp", std::process::id()));
    std::fs::write(&temporary, serde_json::to_string_pretty(value).map_err(text)?).map_err(text)?;
    std::fs::rename(&temporary, path).map_err(text)
}
/// Run a system tool without a window; its output, or what it complained about.
fn tool(program: &str, args: &[&str]) -> Result<String> {
    let output = Command::new(program)
        .args(args)
        .creation_flags(NO_WINDOW)
        .stdin(Stdio::null())
        .output()
        .map_err(|error| format!("{program}: {error}"))?;
    if output.status.success() {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let said = String::from_utf8_lossy(&output.stderr);
    Err(format!("{program} failed ({}): {}", output.status, said.trim()))
}

/// One installation (the folder with `todocue-desktop.exe`) serving one data directory.
#[derive(Clone, Debug)]
pub struct Install {
    pub app: PathBuf,
    pub home: PathBuf,
}
#[derive(Clone, Debug)]
pub struct Status {
    pub installed: bool,
    pub running: Option<Running>,
}
#[derive(Clone, Debug)]
pub struct Running {
    pub base_url: String,
    pub pid: u64,
    pub started_at: String,
    pub version: String,
}

/// The runtime answering for this directory, if it accepts the directory's token: after a port
/// change the address on file can belong to someone else.
pub fn reachable(home: &Path) -> Option<Running> {
    let info = read_json(&home.join("connection.json"))?;
    let base_url = info["baseUrl"].as_str()?.to_string();
    let address: SocketAddr = base_url.strip_prefix("http://")?.trim_end_matches('/').parse().ok()?;
    let get = |path: &str| -> Option<Value> {
        let mut stream = TcpStream::connect_timeout(&address, Duration::from_millis(800)).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(10))).ok()?;
        let token = info["token"].as_str()?;
        write!(stream, "GET {path} HTTP/1.1\r\nHost: {address}\r\nAuthorization: Bearer {token}\r\nConnection: close\r\n\r\n").ok()?;
        let mut reply = Vec::new();
        stream.read_to_end(&mut reply).ok()?;
        let reply = String::from_utf8_lossy(&reply);
        let (head, body) = reply.split_once("\r\n\r\n")?;
        head.starts_with("HTTP/1.1 200").then_some(())?;
        // Node may send the body in chunks; the JSON object is what matters.
        serde_json::from_str(body.get(body.find('{')?..=body.rfind('}')?)?).ok()
    };
    let health = get("/v1/health")?;
    get("/v1/context")?;
    let field = |key: &str| info[key].as_str().unwrap_or_default().to_string();
    Some(Running {
        base_url,
        pid: health["pid"].as_u64()?,
        started_at: field("startedAt"),
        version: health["runtimeVersion"].as_str().unwrap_or_default().into(),
    })
}
fn wait_until(limit: Duration, mut check: impl FnMut() -> bool) -> bool {
    let end = Instant::now() + limit;
    loop {
        if check() {
            return true;
        }
        if Instant::now() >= end {
            return false;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}
pub fn wait_reachable(home: &Path, limit: Duration) -> bool {
    wait_until(limit, || reachable(home).is_some())
}

// ---- registrations ---------------------------------------------------------------------------------

fn homes_directory() -> Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA").ok_or("LOCALAPPDATA is not set")?;
    Ok(PathBuf::from(local).join("TodoCue").join("homes"))
}

impl Install {
    pub fn new(app: &Path, home: &Path) -> Self {
        Self { app: normalize(app), home: normalize(&std::path::absolute(home).unwrap_or_else(|_| home.into())) }
    }
    fn exe(&self, name: &str) -> PathBuf {
        self.app.join(name)
    }
    /// How an installation is written down everywhere. Earlier versions kept Node in this folder;
    /// the name stays so registrations and links keep matching.
    fn root(&self) -> PathBuf {
        self.app.join("runtime")
    }
    pub fn task_name(&self) -> String {
        format!("TodoCue-Runtime-{}", home_id(&self.home))
    }
    fn manifest(&self) -> Option<Value> {
        read_json(&self.home.join(MANIFEST))
    }
    /// The port chosen for this directory, kept across upgrades.
    pub fn port(&self) -> Option<u16> {
        self.manifest()?["port"].as_u64().and_then(|port| u16::try_from(port).ok())
    }
    fn wanted_manifest(&self, port: Option<u16>) -> Value {
        let mut value = json!({ "home": self.home, "hostPath": self.exe("todocue-runtime.exe"),
            "notifierPath": self.exe("TodoCueNotifier.exe") });
        if let Some(port) = port {
            value["port"] = json!(port);
        }
        value
    }
    fn registration(&self) -> Result<PathBuf> {
        Ok(homes_directory()?.join(format!("{}.json", home_id(&self.home))))
    }
    fn register(&self, path_managed: bool) -> Result<()> {
        let file = self.registration()?;
        let mut value = read_json(&file)
            .filter(|value| value["runtimeRoot"].as_str().is_some_and(|root| same_path(Path::new(root), &self.root())))
            .unwrap_or_else(|| json!({}));
        value["id"] = json!(home_id(&self.home));
        value["home"] = json!(self.home);
        value["runtimeRoot"] = json!(self.root());
        value["cliPathManaged"] = json!(path_managed || value["cliPathManaged"] == true);
        write_json(&file, &value)
    }

    // ---- the task ------------------------------------------------------------------------------

    pub fn task_exists(&self) -> bool {
        tool("schtasks.exe", &["/Query", "/TN", &self.task_name()]).is_ok()
    }
    pub fn status(&self) -> Status {
        Status { installed: self.manifest().is_some() && self.task_exists(), running: reachable(&self.home) }
    }
    /// Register (or replace) the logon task and start it.
    pub fn install(&self, port: Option<u16>) -> Result<PathBuf> {
        for name in ["todocue-runtime.exe", "TodoCueNotifier.exe"] {
            if !self.exe(name).is_file() {
                return Err(missing(&self.exe(name)));
            }
        }
        std::fs::create_dir_all(&self.home).map_err(text)?;
        let sid = user_sid()?;
        // The token is in here: only this user. icacls needs the * before a numeric SID.
        let home = self.home.to_string_lossy();
        tool("icacls.exe", &[&home, "/inheritance:r", "/grant:r", &format!("*{sid}:(OI)(CI)F")])?;
        let file = self.home.join("runtime-task.xml");
        let utf16: Vec<u8> = format!("\u{feff}{}", task_xml(&self.exe("todocue-runtime.exe"), &self.home, &sid))
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect();
        std::fs::write(&file, utf16).map_err(text)?;
        self.stop()?;
        tool("schtasks.exe", &["/Create", "/TN", &self.task_name(), "/XML", &file.to_string_lossy(), "/F"])?;
        // Written last: it says the installation is complete.
        write_json(&self.home.join(MANIFEST), &self.wanted_manifest(port))?;
        self.register(false)?;
        self.start()?;
        Ok(file)
    }
    /// Through the task, so it is restarted when it fails; directly when the task cannot (disabled,
    /// or no Task Scheduler). Two at once are harmless: the second one leaves.
    pub fn start(&self) -> Result<()> {
        if signal::running(&self.home) && wait_reachable(&self.home, Duration::from_secs(10)) {
            return Ok(());
        }
        let task = tool("schtasks.exe", &["/Run", "/TN", &self.task_name()]);
        if task.is_ok() && wait_until(Duration::from_secs(5), || signal::running(&self.home)) {
            return Ok(());
        }
        self.spawn()
    }
    /// With no handle of ours: a background program that keeps an output pipe open keeps whoever reads
    /// it (the installer, a script) waiting. `Command` always lets children inherit.
    fn spawn(&self) -> Result<()> {
        let wide = |text: &str| text.encode_utf16().chain([0]).collect::<Vec<u16>>();
        let program = self.exe("todocue-runtime.exe").to_string_lossy().into_owned();
        let mut line = wide(&format!("{} --home {}", quote(&program), quote(&self.home.to_string_lossy())));
        let startup = STARTUPINFOW { cb: std::mem::size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut started = PROCESS_INFORMATION::default();
        // SAFETY: every pointer is to a live, zero-terminated buffer; the handles are closed below.
        let ok = unsafe {
            CreateProcessW(wide(&program).as_ptr(), line.as_mut_ptr(), null(), null(), 0, DETACHED, null(),
                wide(&self.app.to_string_lossy()).as_ptr(), &startup, &mut started)
        };
        if ok == 0 {
            return Err(format!("could not start todocue-runtime.exe: {}", std::io::Error::last_os_error()));
        }
        unsafe {
            CloseHandle(started.hThread);
            CloseHandle(started.hProcess);
        }
        Ok(())
    }
    /// Ask it to finish what it is doing; end it if it does not.
    pub fn stop(&self) -> Result<()> {
        if !signal::running(&self.home) {
            return Ok(());
        }
        let asked = StopSignal::send(&self.home);
        if wait_until(Duration::from_secs(5), || !signal::running(&self.home)) {
            return Ok(());
        }
        drop(asked);
        // An older version does not listen for that.
        let _ = tool("schtasks.exe", &["/End", "/TN", &self.task_name()]);
        if wait_until(Duration::from_secs(10), || !signal::running(&self.home)) {
            return Ok(());
        }
        Err("TodoCue runtime did not stop".into())
    }
    pub fn uninstall(&self) -> Result<bool> {
        self.stop()?;
        let existed = self.task_exists();
        if existed {
            tool("schtasks.exe", &["/Delete", "/TN", &self.task_name(), "/F"])?;
        }
        let _ = std::fs::remove_file(self.home.join(MANIFEST));
        Ok(existed)
    }

    // ---- the command ---------------------------------------------------------------------------

    /// `<home>\bin\todocue.exe`, with a note of where it came from.
    pub fn install_cli(&self) -> Result<PathBuf> {
        let (source, bin) = (self.exe("todocue-cli.exe"), self.home.join("bin"));
        let target = bin.join("todocue.exe");
        std::fs::create_dir_all(&bin).map_err(text)?;
        let new = std::fs::read(&source).map_err(|_| missing(&source))?;
        // Copies moved aside earlier, once nothing runs them any more.
        for entry in std::fs::read_dir(&bin).into_iter().flatten().flatten() {
            if entry.file_name().to_string_lossy().starts_with("todocue.old-") {
                let _ = std::fs::remove_file(entry.path());
            }
        }
        if std::fs::read(&target).ok().as_ref() != Some(&new) {
            let temporary = bin.join(format!("todocue.{}.tmp", std::process::id()));
            std::fs::write(&temporary, &new).map_err(text)?;
            if std::fs::rename(&temporary, &target).is_err() {
                // In use (an agent's MCP server, usually): Windows lets a running program be renamed.
                let aside = bin.join(format!("todocue.old-{}.exe", std::process::id()));
                let moved = std::fs::rename(&target, &aside).and_then(|()| std::fs::rename(&temporary, &target));
                if let Err(error) = moved {
                    let _ = std::fs::remove_file(&temporary);
                    return Err(format!("could not update {}: {error}", target.display()));
                }
            }
        }
        std::fs::write(bin.join(POINTER), self.root().to_string_lossy().as_bytes()).map_err(text)?;
        Ok(target)
    }

    /// Up to 0.10.3 the runtime was Node, in this folder. The installer removes it, except for what
    /// a program still had open then (an agent's MCP server).
    fn remove_node_runtime(&self) {
        if self.root().join("bin").join("node.exe").is_file() {
            let _ = std::fs::remove_dir_all(self.root());
        }
    }

    /// Everything a first launch or an upgrade needs; quick when nothing changed. Returns the
    /// command's path.
    pub fn bootstrap(&self) -> Result<PathBuf> {
        for name in ["logs", "backups", "bin"] {
            std::fs::create_dir_all(self.home.join(name)).map_err(text)?;
        }
        self.remove_node_runtime();
        let cli = self.install_cli()?;
        let managed = add_to_path(&self.home.join("bin"))?;
        self.register(managed)?;
        let port = self.port();
        if self.manifest() != Some(self.wanted_manifest(port)) || !self.task_exists() {
            self.install(port)?;
        } else {
            self.start()?;
        }
        if wait_reachable(&self.home, Duration::from_secs(20)) {
            return Ok(cli);
        }
        // Running but not answering: once more from the start.
        self.stop()?;
        self.start()?;
        if wait_reachable(&self.home, Duration::from_secs(30)) {
            return Ok(cli);
        }
        Err(format!("Windows runtime did not start; see {}", self.home.join("logs").display()))
    }
}

// ---- the installer ---------------------------------------------------------------------------------

/// Data directories this installation serves.
fn registered(app: &Path) -> Vec<(PathBuf, Value)> {
    let root = app.join("runtime");
    let entries = homes_directory().and_then(|dir| std::fs::read_dir(dir).map_err(text));
    entries
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let value = read_json(&entry.path())?;
            let home = PathBuf::from(value["home"].as_str()?);
            let id = value["id"].as_str()?;
            let ours = same_path(Path::new(value["runtimeRoot"].as_str()?), &root)
                && id == home_id(&home)
                && entry.file_name().to_string_lossy() == format!("{id}.json");
            ours.then(|| (entry.path(), value))
        })
        .collect()
}

/// What the installer calls around replacing files: `stop`, `start` and `uninstall`.
pub fn installer(app: &Path, action: &str) -> Result<()> {
    if action != "stop" {
        Install::new(app, app).remove_node_runtime();
    }
    for (file, mut value) in registered(app) {
        let install = Install::new(app, Path::new(value["home"].as_str().unwrap_or_default()));
        // The task may belong to another installation that took this directory over.
        let owned = install.manifest().is_some_and(|manifest| {
            manifest["hostPath"].as_str().and_then(|host| Path::new(host).parent()).is_some_and(|dir| same_path(dir, &install.app))
        });
        match action {
            "stop" if owned => {
                value["resumeAfterUpgrade"] = json!(value["resumeAfterUpgrade"] == true || signal::running(&install.home));
                write_json(&file, &value)?;
                install.stop()?;
            }
            "start" => {
                install.install_cli()?;
                if owned && value["resumeAfterUpgrade"] == true {
                    install.start()?;
                    if !wait_reachable(&install.home, Duration::from_secs(20)) {
                        return Err(format!("Windows runtime did not recover; see {}", install.home.join("logs").display()));
                    }
                    value["resumeAfterUpgrade"] = json!(false);
                    write_json(&file, &value)?;
                }
            }
            "uninstall" => {
                if owned {
                    install.uninstall()?;
                }
                remove_autostart(&install);
                remove_cli(&install, value["cliPathManaged"] == true)?;
                let _ = std::fs::remove_file(&file);
            }
            _ => {}
        }
    }
    Ok(())
}
fn remove_autostart(install: &Install) {
    const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
    const APPROVED: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run";
    let name = format!("TodoCue {}", home_id(&install.home));
    let Ok(run) = CURRENT_USER.options().read().write().open(RUN) else { return };
    let ours = format!("\"{}\"", install.exe("todocue-desktop.exe").display()).to_lowercase();
    if run.get_string(&name).is_ok_and(|command| command.to_lowercase().starts_with(&ours)) {
        let _ = run.remove_value(&name);
        let _ = CURRENT_USER.options().write().open(APPROVED).and_then(|key| key.remove_value(&name));
    }
}
fn remove_cli(install: &Install, managed: bool) -> Result<()> {
    let bin = install.home.join("bin");
    let pointer = bin.join(POINTER);
    let ours = std::fs::read_to_string(&pointer).is_ok_and(|root| same_path(Path::new(root.trim()), &install.root()));
    if ours {
        let _ = std::fs::remove_file(bin.join("todocue.exe"));
        let _ = std::fs::remove_file(&pointer);
        if managed {
            change_path(|entries| entries.retain(|entry| !same_path(Path::new(entry), &bin)))?;
        }
    }
    Ok(())
}

// ---- PATH ------------------------------------------------------------------------------------------

/// Whether it had to be added.
fn add_to_path(bin: &Path) -> Result<bool> {
    let bin = bin.to_path_buf();
    change_path(|entries| {
        if !entries.iter().any(|entry| same_path(Path::new(entry), &bin)) {
            entries.push(bin.to_string_lossy().into_owned());
        }
    })
}
/// Edit the user's PATH, keeping `%VARIABLES%` in it as they are. Whether it changed.
fn change_path(edit: impl FnOnce(&mut Vec<String>)) -> Result<bool> {
    let key = CURRENT_USER.create("Environment").map_err(text)?;
    let (current, kind) = match key.get_value("Path") {
        Ok(value) if matches!(value.ty(), Type::String | Type::ExpandString) => {
            (String::try_from(value.clone()).map_err(text)?, value.ty())
        }
        Err(error) if error.code().0 as u32 == NOT_FOUND => (String::new(), Type::ExpandString),
        // Never replace something that is there but could not be read or understood.
        Ok(_) => return Err("The user PATH has an unexpected type; it was left alone".into()),
        Err(error) => return Err(format!("The user PATH could not be read; it was left alone: {error}")),
    };
    let before: Vec<String> = current.split(';').filter(|entry| !entry.is_empty()).map(str::to_string).collect();
    let mut entries = before.clone();
    edit(&mut entries);
    if entries == before {
        return Ok(false);
    }
    let joined = entries.join(";");
    match kind {
        Type::String => key.set_string("Path", &joined),
        _ => key.set_expand_string("Path", &joined),
    }
    .map_err(text)?;
    // New terminals see it without signing in again.
    let name: Vec<u16> = "Environment".encode_utf16().chain([0]).collect();
    unsafe {
        SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, 0, name.as_ptr() as isize, SMTO_ABORTIFHUNG, 1000, std::ptr::null_mut())
    };
    Ok(true)
}

// ---- details ---------------------------------------------------------------------------------------

/// The desktop app recognizes these words and says what to do.
fn missing(file: &Path) -> String {
    format!("Packaged runtime missing: {}. Reinstall TodoCue.", file.display())
}
fn user_sid() -> Result<String> {
    let output = tool("whoami.exe", &["/user", "/fo", "csv", "/nh"])?;
    let sid = output.trim().rsplit(',').next().unwrap_or("").trim().trim_matches('"').to_string();
    let digits = |part: &str| !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit());
    let valid = sid.strip_prefix("S-1-").is_some_and(|rest| rest.split('-').count() > 1 && rest.split('-').all(digits));
    if valid { Ok(sid) } else { Err("Invalid Windows user SID".into()) }
}
fn quote(value: &str) -> String {
    // Backslashes only matter before a quote, and the closing one is a quote.
    let tail = value.len() - value.trim_end_matches('\\').len();
    format!("\"{value}{}\"", "\\".repeat(tail))
}
fn task_xml(host: &Path, home: &Path, sid: &str) -> String {
    let xml = |value: &str| value.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
    let (command, arguments) = (xml(&host.to_string_lossy()), xml(&quote(&home.to_string_lossy())));
    format!(
        "<?xml version=\"1.0\" encoding=\"UTF-16\"?>\n<Task version=\"1.2\" xmlns=\"http://schemas.microsoft.com/windows/2004/02/mit/task\"><RegistrationInfo><Description>TodoCue local reminder runtime</Description></RegistrationInfo><Triggers><LogonTrigger><Enabled>true</Enabled><UserId>{sid}</UserId></LogonTrigger></Triggers><Principals><Principal id=\"User\"><UserId>{sid}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel></Principal></Principals><Settings><MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy><DisallowStartIfOnBatteries>false</DisallowStartIfOnBatteries><StopIfGoingOnBatteries>false</StopIfGoingOnBatteries><ExecutionTimeLimit>PT0S</ExecutionTimeLimit><RestartOnFailure><Interval>PT1M</Interval><Count>3</Count></RestartOnFailure></Settings><Actions Context=\"User\"><Exec><Command>{command}</Command><Arguments>--home {arguments}</Arguments></Exec></Actions></Task>"
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_task_quotes_odd_paths_and_the_sid_is_real() {
        let xml = task_xml(Path::new(r"C:\A & B\todocue-runtime.exe"), Path::new(r"D:\"), "S-1-5-21-1");
        assert!(xml.contains(r"<Command>C:\A &amp; B\todocue-runtime.exe</Command><Arguments>--home &quot;D:\\&quot;</Arguments>"));
        assert!(user_sid().unwrap().starts_with("S-1-5-21-"));
    }

    #[test]
    fn what_is_left_of_the_node_runtime_goes_and_nothing_else() {
        let install = Install::new(&std::env::temp_dir().join(format!("todocue-node-{}", std::process::id())), Path::new("."));
        let (bin, other) = (install.root().join("bin"), install.app.join("keep.txt"));
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(&other, "").unwrap();
        install.remove_node_runtime();
        assert!(bin.is_dir(), "not a Node runtime");
        std::fs::write(bin.join("node.exe"), "").unwrap();
        install.remove_node_runtime();
        assert!(!install.root().exists() && other.is_file());
        std::fs::remove_dir_all(&install.app).unwrap();
    }

    #[test]
    fn a_command_in_use_is_replaced_without_waiting() {
        let root = std::env::temp_dir().join(format!("todocue-cli-swap-{}", std::process::id()));
        let install = Install::new(&root.join("app"), &root.join("home"));
        std::fs::create_dir_all(&install.app).unwrap();
        // Any program that keeps running will do.
        let system = PathBuf::from(std::env::var_os("SystemRoot").unwrap()).join("System32").join("PING.EXE");
        std::fs::copy(&system, install.exe("todocue-cli.exe")).unwrap();
        let target = install.install_cli().unwrap();
        let mut busy = Command::new(&target).args(["-n", "30", "127.0.0.1"]).stdout(Stdio::null()).spawn().unwrap();
        std::fs::write(install.exe("todocue-cli.exe"), b"newer").unwrap();
        let swapped = install.install_cli();
        busy.kill().unwrap();
        busy.wait().unwrap();
        assert_eq!(std::fs::read(swapped.unwrap()).unwrap(), b"newer");
        install.install_cli().unwrap();
        let left = std::fs::read_dir(install.home.join("bin")).unwrap().count();
        assert_eq!(left, 2, "the copy moved aside is cleaned up next time");
        std::fs::remove_dir_all(root).unwrap();
    }
}
