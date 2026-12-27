//! WebSocket message definitions between the Vue frontend and Rust backend.

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// SSH authentication method selected for a connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum AuthMethod {
    #[default]
    Password,
    Key,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ClientMessage {
    Hello {
        host: String,
        port: u16,
        username: String,
        cols: u16,
        rows: u16,
        px_w: u16,
        px_h: u16,
        /// Saved connection id, used to resolve server-side credentials for this user.
        #[serde(default)]
        connection_id: Option<String>,
        #[serde(default)]
        auth_method: Option<AuthMethod>,
        /// One-time password typed in the connect form (never echoed).
        #[serde(default)]
        password: Option<String>,
        /// One-time private key (OpenSSH/PEM/PPK) typed in the connect form.
        #[serde(default)]
        private_key: Option<String>,
        #[serde(default)]
        key_passphrase: Option<String>,
    },
    Input {
        bytes: Vec<u8>,
    },
    Ack {
        seq: u64,
    },
    Resize {
        cols: u16,
        rows: u16,
        px_w: u16,
        px_h: u16,
    },
    AuthResponse {
        value: String,
    },
    /// Login-lease renewal signal emitted by the frontend on Keepalive.
    Renew,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum ServerMessage {
    Ready { session_id: String },
    Output { seq: u64, bytes: Vec<u8> },
    AuthPrompt { prompt: String, echo: bool },
    Keepalive { renew_hint: bool },
    Close { reason: String },
}

/// Default flow-control limits (see README architecture section).
pub mod limits {
    pub const MAX_INPUT_FRAME: usize = 16 * 1024;
    pub const INPUT_BYTES_PER_SEC: usize = 64 * 1024;
    pub const INPUT_BURST: usize = 128 * 1024;
    pub const OUTPUT_BYTES_PER_SEC: usize = 1024 * 1024;
    pub const OUTPUT_BURST: usize = 2 * 1024 * 1024;
    pub const ACK_WINDOW: usize = 128 * 1024;
    pub const WS_PING_SECS: u64 = 20;
    pub const WS_PONG_TIMEOUT_SECS: u64 = 45;
    pub const WS_WRITE_TIMEOUT_SECS: u64 = 10;
    pub const MAX_AUTH_RESPONSE_LEN: usize = 4096;
    pub const MAX_PRIVATE_KEY_LEN: usize = 32 * 1024;
    pub const MAX_HOST_LEN: usize = 255;
    pub const MAX_USERNAME_LEN: usize = 128;
}

#[derive(Debug, Error, PartialEq, Eq)]
pub enum TargetError {
    #[error("invalid host")]
    InvalidHost,
    #[error("invalid port")]
    InvalidPort,
    #[error("invalid username")]
    InvalidUsername,
    #[error("invalid terminal size")]
    InvalidSize,
}

/// Validate SSH target before opening any outbound connection.
///
/// Rejects `host:port` and `user@host` forms; IPv6 literals may be enclosed
/// in brackets for display but are normalized here for `ToSocketAddrs`.
pub fn validate_target(
    host: &str,
    port: u16,
    username: &str,
) -> Result<(String, u16, String), TargetError> {
    let host = host.trim();
    if host.is_empty() || host.len() > limits::MAX_HOST_LEN || port == 0 {
        return Err(TargetError::InvalidHost);
    }
    if username.is_empty()
        || username.len() > limits::MAX_USERNAME_LEN
        || username
            .chars()
            .any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(TargetError::InvalidUsername);
    }
    if host.chars().any(|c| c.is_control() || c.is_whitespace())
        || host.contains('@')
        || host.contains('/')
        || host.contains('\\')
    {
        return Err(TargetError::InvalidHost);
    }
    let normalized = if let Some(inner) = host.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        inner.to_owned()
    } else {
        host.to_owned()
    };
    if normalized.is_empty() {
        return Err(TargetError::InvalidHost);
    }
    if normalized.contains(':') {
        if normalized.parse::<std::net::Ipv6Addr>().is_err() {
            return Err(TargetError::InvalidHost);
        }
    } else if normalized
        .chars()
        .any(|c| !c.is_ascii_alphanumeric() && !matches!(c, '.' | '-' | '_'))
    {
        return Err(TargetError::InvalidHost);
    }
    Ok((normalized, port, username.to_owned()))
}

/// Token bucket for rate limiting bytes in one direction.
#[derive(Debug, Clone)]
pub struct TokenBucket {
    rate: f64,
    capacity: f64,
    tokens: f64,
    last: std::time::Instant,
}

impl TokenBucket {
    pub fn new(rate: usize, burst: usize) -> Self {
        let capacity = burst.max(rate) as f64;
        Self {
            rate: rate as f64,
            capacity,
            tokens: capacity,
            last: std::time::Instant::now(),
        }
    }

    fn refill(&mut self) {
        let now = std::time::Instant::now();
        let elapsed = now.saturating_duration_since(self.last).as_secs_f64();
        self.last = now;
        self.tokens = (self.tokens + elapsed * self.rate).min(self.capacity);
    }

    /// Consume exactly `n` tokens if available; otherwise consume nothing.
    pub fn try_take(&mut self, n: usize) -> bool {
        self.refill();
        if self.tokens >= n as f64 {
            self.tokens -= n as f64;
            true
        } else {
            false
        }
    }

    /// Reserve `n` tokens (clamped to capacity), going into debt if needed.
    /// Returns how long the caller must wait before using them.
    pub fn reserve(&mut self, n: usize) -> std::time::Duration {
        self.refill();
        self.tokens -= (n as f64).min(self.capacity);
        if self.tokens >= 0.0 || self.rate <= 0.0 {
            std::time::Duration::ZERO
        } else {
            std::time::Duration::from_secs_f64(-self.tokens / self.rate)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_targets() {
        assert_eq!(
            validate_target("127.0.0.1", 22, "root"),
            Ok(("127.0.0.1".into(), 22, "root".into()))
        );
        assert_eq!(
            validate_target("[::1]", 22, "ming"),
            Ok(("::1".into(), 22, "ming".into()))
        );
        assert_eq!(
            validate_target("nas.local:10022", 22, "root"),
            Err(TargetError::InvalidHost)
        );
        assert_eq!(
            validate_target("root@127.0.0.1", 22, "root"),
            Err(TargetError::InvalidHost)
        );
        assert_eq!(
            validate_target("127.0.0.1", 0, "root"),
            Err(TargetError::InvalidHost)
        );
        assert_eq!(
            validate_target("127.0.0.1", 22, ""),
            Err(TargetError::InvalidUsername)
        );
    }

    #[test]
    fn auth_method_uses_snake_case() {
        assert_eq!(
            serde_json::to_string(&AuthMethod::Password).unwrap(),
            "\"password\""
        );
        assert_eq!(serde_json::to_string(&AuthMethod::Key).unwrap(), "\"key\"");
        assert_eq!(
            serde_json::from_str::<AuthMethod>("\"key\"").unwrap(),
            AuthMethod::Key
        );
    }

    #[test]
    fn token_bucket_enforces_burst() {
        let mut b = TokenBucket::new(100, 200);
        assert!(b.try_take(200));
        assert!(!b.try_take(1));
        assert!(!b.reserve(100).is_zero());
    }
}
