//! Niuterm: a native SSH terminal application for fnOS.
//!
//! Architecture: fnOS gateway -> Unix Socket (SO_PEERCRED) -> axum HTTP/WS ->
//! SessionManager -> russh SSH client -> target shell.

pub mod auth;
pub mod config;
pub mod diag;
pub mod gateway;
pub mod protocol;
pub mod session;
pub mod ssh;
pub mod store;

pub const APP_NAME: &str = "niuterm";
