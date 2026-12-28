//! Stands in for TodoCueNotifier in tests: writes down what it was asked and answers as told.
use std::io::Write;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let var = |name: &str| std::env::var(name).unwrap_or_default();
    let tickets = var("TODOCUE_TOAST_TICKETS");
    let line = serde_json::json!({ "args": args, "tickets": serde_json::from_str::<serde_json::Value>(&tickets).ok() });
    if let Ok(mut log) = std::fs::OpenOptions::new().create(true).append(true).open(var("TODOCUE_FAKE_NOTIFIER_LOG")) {
        let _ = writeln!(log, "{line}");
    }
    let refuse = std::path::Path::new(&var("TODOCUE_FAKE_NOTIFIER_LOG")).with_extension("fail").exists();
    if refuse {
        println!(r#"{{"ok":false,"error":"denied"}}"#);
        std::process::exit(1);
    }
    let actions = !tickets.is_empty();
    println!("{}", serde_json::json!({ "ok": true, "authorization": "authorized", "channel": "windows-toast", "actions": actions }));
}
