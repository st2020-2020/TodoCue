//! The background runtime: `todocue-runtime --home DIR`, started at logon by a scheduled task or by
//! the desktop app, until it is asked to stop.
#![cfg_attr(windows, windows_subsystem = "windows")]

use std::io::{Read, Write};
use todocue_server::{home::Home, Host, Options};

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let after = |flag: &str| args.iter().position(|arg| arg == flag).and_then(|at| args.get(at + 1)).cloned();
    // There is no console behind a windowless program, only whatever output it was given.
    let say = |line: &str| drop(writeln!(std::io::stdout(), "{line}"));
    let fail = |message: &str| -> ! {
        let _ = writeln!(std::io::stderr(), "{message}");
        std::process::exit(1)
    };
    if args.iter().any(|arg| arg == "--version") {
        return say(todocue_server::core::VERSION);
    }
    let home = Home::resolve(after("--home").as_deref());

    #[cfg(windows)]
    let (_guard, stop) = match (todocue_service::RunGuard::take(&home.0), todocue_service::StopSignal::listen(&home.0)) {
        (Ok(Some(guard)), Ok(stop)) => (guard, stop),
        (Ok(None), _) => fail("TodoCue runtime already running on this data directory"),
        (Err(error), _) | (_, Err(error)) => fail(&error),
    };

    // The port chosen for this directory; it survives upgrades in the service's own file.
    let kept = || todocue_server::core::files::read_json(&home.file("windows-runtime.json"))?["port"].as_u64();
    let options = Options {
        port: after("--port").and_then(|port| port.parse().ok()).or_else(|| u16::try_from(kept()?).ok()),
        timezone: std::env::var("TODOCUE_TZ").ok().filter(|zone| !zone.is_empty()),
        notifier: None,
        home,
    };
    let host = match Host::start(options) {
        Ok(host) => host,
        Err(error) => fail(&error.message),
    };
    say(&format!("listening on {}", host.base_url));
    if args.iter().any(|arg| arg == "--until-stdin-closes") {
        let _ = std::io::stdin().read_to_end(&mut Vec::new());
    } else {
        #[cfg(windows)]
        stop.wait();
        #[cfg(not(windows))]
        loop {
            std::thread::park();
        }
    }
    host.stop();
}
