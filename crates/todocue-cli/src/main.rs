//! `todocue`: the command people and agents use, and the MCP server.

mod args;
mod client;
mod files;
mod mcp;
mod ops;
mod show;
mod table;
mod tasks;
mod when;

use args::{Parsed, Stop};
use client::Client;
use std::{io::Write, process::ExitCode};
use todocue_server::{
    core::{Error, Result},
    home::Home,
};

/// The copy in `<home>\bin` belongs to that data directory; `--home` and `TODOCUE_HOME` still win.
fn home(explicit: Option<&str>) -> Home {
    let set = std::env::var_os("TODOCUE_HOME").is_some_and(|home| !home.is_empty());
    if explicit.is_none() && !set {
        let bin = std::env::current_exe().ok().and_then(|exe| exe.parent().map(std::path::Path::to_path_buf));
        if let Some(home) = bin.filter(|bin| bin.join("todocue-runtime-path.txt").is_file()).and_then(|bin| bin.parent().map(Into::into)) {
            return Home(home);
        }
    }
    Home::resolve(explicit)
}

fn run(parsed: &Parsed) -> Result<bool> {
    let home = home(parsed.home.as_deref());
    if parsed.command == "mcp" {
        return mcp::serve(&home).map(|()| true);
    }
    let (value, text) = match ops::run(&home, parsed) {
        Some(result) => result?,
        None => {
            if parsed.command == "periodic add" && !parsed.has("every") {
                return Err(Error::validation("required option '--every <interval>' not specified"));
            }
            tasks::run(&Client::connect(&home, "cli")?, parsed)?
        }
    };
    let text = if parsed.json { serde_json::to_string_pretty(&value)? } else { text };
    // A closed pipe (`todocue list | head`) is not an error worth a message.
    let _ = writeln!(std::io::stdout(), "{text}");
    Ok(parsed.command != "doctor" || value["ok"] == true)
}

fn main() -> ExitCode {
    let input: Vec<String> = std::env::args().skip(1).collect();
    let parsed = match table::PROGRAM.parse(&input) {
        Ok(parsed) => parsed,
        Err(Stop::Say(text)) => {
            println!("{}", text.trim_end());
            return ExitCode::SUCCESS;
        }
        Err(Stop::Fail(text)) => {
            eprintln!("{}", text.trim_end());
            return ExitCode::FAILURE;
        }
    };
    match run(&parsed) {
        Ok(true) => ExitCode::SUCCESS,
        Ok(false) => ExitCode::FAILURE,
        Err(error) => {
            if parsed.json {
                eprintln!("{}", error.body());
            } else {
                eprintln!("error [{}]: {}", error.code.as_str(), error.message);
                let details = error.details.unwrap_or_default();
                if let Some(hint) = details["hint"].as_str() {
                    eprintln!("hint: {hint}");
                }
                // Which field, for a request the runtime refused.
                for issue in details.as_array().into_iter().flatten() {
                    eprintln!("  {}: {}", show::text(&issue["path"]), show::text(&issue["message"]));
                }
            }
            ExitCode::FAILURE
        }
    }
}
