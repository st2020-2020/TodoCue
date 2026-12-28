//! Hosts `todocue-core`: owns the engine, waits for the next thing to do, talks to the notifier
//! and answers HTTP. The desktop app can use `Host::request` directly, without the network.

pub mod home;
mod host;
mod http;
mod meeting;
pub mod notifier;
mod phone;
mod sync;
mod web;

pub use host::{Host, Options, Reply};
pub use todocue_core as core;
