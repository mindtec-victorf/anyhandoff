//! handoffd: this PC's side of Handoff. Talks to the relay, delivers into Claude Code chats, serves the tray app.
pub mod paths;
pub mod store;
pub mod gate;
pub mod ports;
pub mod api;
pub mod courier;
pub mod runtime;
