use std::path::PathBuf;

use clap::Parser;

/// Runtime configuration for the niuterm service.
#[derive(Debug, Clone, Parser)]
#[command(name = "niuterm", version, about = "Native SSH terminal for fnOS")]
pub struct Config {
    /// Path to the Unix Socket shared with the fnOS gateway.
    #[arg(long, default_value = "app.sock")]
    pub socket_path: PathBuf,

    /// Directory containing the static Vue frontend (ui/ inside TRIM_APPDEST).
    #[arg(long, default_value = "ui")]
    pub ui_dir: PathBuf,

    /// Persistent runtime data directory (`TRIM_PKGVAR`): logs, PID and
    /// per-user stores under `users/{username}/`.
    #[arg(long, default_value = "app/var")]
    pub data_dir: PathBuf,

    /// Persistent config directory (reserved).
    #[arg(long, default_value = "app/etc")]
    pub config_dir: PathBuf,

    /// URL path prefix exposed by the fnOS gateway. It is stripped from
    /// incoming requests when present, and requests without it also work
    /// (some gateway versions strip the prefix before forwarding).
    #[arg(long, default_value = "/app/niuterm")]
    pub base_path: String,

    /// Trusted gateway UID. 0 (root) by default; verify the real UID on fnOS.
    #[arg(long, default_value_t = 0)]
    pub trusted_gateway_uid: u32,

    /// Optional trusted gateway GID; when set, socket uses 0660.
    #[arg(long)]
    pub trusted_gateway_gid: Option<u32>,

    /// Login lease duration in seconds.
    #[arg(long, default_value_t = 60)]
    pub lease_seconds: u64,

    /// Idle timeout in minutes (refreshed only by real terminal I/O).
    #[arg(long, default_value_t = 60)]
    pub idle_timeout_minutes: u64,

    /// Maximum session lifetime in hours.
    #[arg(long, default_value_t = 8)]
    pub max_session_hours: u64,

    /// Extra trusted Origin values for reverse proxies (comma-separated).
    /// Also read from NIUTERM_ALLOWED_ORIGINS.
    #[arg(long, default_value = "")]
    pub allowed_origins: String,
}

impl Config {
    pub fn socket_mode(&self) -> u32 {
        match self.trusted_gateway_gid {
            Some(_) => 0o660,
            None => 0o600,
        }
    }

    /// Comma-separated origins from --allowed-origins and NIUTERM_ALLOWED_ORIGINS.
    pub fn allowed_origins(&self) -> Vec<String> {
        let from_env = std::env::var("NIUTERM_ALLOWED_ORIGINS").unwrap_or_default();
        self.allowed_origins
            .split(',')
            .chain(from_env.split(','))
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect()
    }
}
