//! TodoCue's runtime without Node: the same rules, database and API as `packages/engine` and
//! `packages/server`, checked by the same test suites (see `README.md`).

pub mod api;
pub mod attachments;
pub mod checklists;
pub mod db;
pub mod engine;
pub mod error;
pub mod files;
pub mod focus;
pub mod ids;
pub mod inbox;
pub mod input;
pub mod model;
pub mod periodic;
pub mod phone;
pub mod planner;
pub mod policy;
pub mod protection;
mod recurrence;
pub mod reminders;
mod restore;
mod review;
pub mod scheduler;
pub mod series;
pub mod sync;
pub mod time;
pub mod toast;
pub mod views;
pub mod workflow;

pub use engine::Engine;
pub use error::{Code, Error, Result};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");
