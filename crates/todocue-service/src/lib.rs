//! The background runtime as a Windows service for one user: a scheduled task that starts it at
//! logon, the `todocue` command, and what the installer needs. Shared by the desktop app, the
//! command line and the runtime itself, so it stays small (no database, no async).
//!
//! Names and files are the ones earlier versions used, so installs upgrade in place: the task
//! `TodoCue-Runtime-<id>`, `windows-runtime.json` in the data directory, and one registration per
//! data directory under `%LOCALAPPDATA%\TodoCue\homes`.

mod paths;
pub use paths::{home_id, normalize, same_path};

#[cfg(windows)]
mod signal;
#[cfg(windows)]
mod windows;
#[cfg(windows)]
pub use signal::{running, RunGuard, StopSignal};
#[cfg(windows)]
pub use windows::*;

pub type Result<T> = std::result::Result<T, String>;
