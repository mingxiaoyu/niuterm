//! russh SSH client: host-key TOFU, authentication and PTY/shell channel.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use russh::client::{self, Handle, KeyboardInteractiveAuthResponse, Msg};
use russh::keys::{HashAlg, PrivateKeyWithHashAlg, PublicKeyOrCertificate, decode_secret_key};
use russh::{Channel, ChannelMsg, Disconnect, Pty};
use std::io::Write;
use thiserror::Error;
use tokio::sync::{Mutex, mpsc};

use crate::protocol::{AuthMethod, limits};

/// SSH keepalive aligned with OpenSSH ServerAliveInterval=15 / ServerAliveCountMax=3.
pub const KEEPALIVE_INTERVAL_SECS: u64 = 15;
pub const KEEPALIVE_MAX: usize = 3;

pub fn client_config() -> client::Config {
    let mut cfg = client::Config::default();
    cfg.keepalive_interval = Some(Duration::from_secs(KEEPALIVE_INTERVAL_SECS));
    cfg.keepalive_max = KEEPALIVE_MAX;
    cfg.window_size = 2 * 1024 * 1024;
    cfg.maximum_packet_size = 32768;
    cfg.nodelay = true;
    cfg
}

#[derive(Debug, Error)]
pub enum SshError {
    #[error("ssh protocol error: {0}")]
    Protocol(#[from] russh::Error),
    #[error("host key changed for {target}: expected {expected}, got {actual}")]
    HostKeyChanged {
        target: String,
        expected: String,
        actual: String,
    },
    #[error("host key rejected for {target}")]
    HostKeyRejected { target: String },
    #[error("authentication failed")]
    AuthFailed,
    #[error("connection cancelled")]
    Cancelled,
    #[error("未提供 SSH 私钥")]
    MissingPrivateKey,
    #[error("SSH 私钥无效或口令错误")]
    InvalidPrivateKey,
    #[error("prompt channel closed")]
    PromptClosed,
    #[error("authentication response too long")]
    AuthResponseTooLong,
    #[error("known_hosts storage error: {0}")]
    Storage(#[from] std::io::Error),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostKeyStatus {
    Known,
    Unknown,
    Changed { expected_fingerprint: String },
}

/// Persistent `host:port -> SHA256:...` trust store (TOFU).
#[derive(Debug, Clone)]
pub struct KnownHosts {
    path: PathBuf,
    entries: Arc<std::sync::RwLock<HashMap<String, String>>>,
}

impl KnownHosts {
    pub fn empty(path: PathBuf) -> Self {
        Self {
            path,
            entries: Arc::new(std::sync::RwLock::new(HashMap::new())),
        }
    }

    pub fn load(path: impl AsRef<Path>) -> std::io::Result<Self> {
        let path = path.as_ref().to_path_buf();
        let mut entries = HashMap::new();
        if path.is_file() {
            let content = std::fs::read_to_string(&path)?;
            for line in content.lines() {
                let line = line.trim();
                if line.is_empty() || line.starts_with('#') {
                    continue;
                }
                if let Some((target, fingerprint)) = line.split_once(char::is_whitespace) {
                    entries.insert(target.to_owned(), fingerprint.trim().to_owned());
                }
            }
        }
        Ok(Self {
            path,
            entries: Arc::new(std::sync::RwLock::new(entries)),
        })
    }

    pub fn status(&self, target: &str, fingerprint: &str) -> HostKeyStatus {
        let entries = self.entries.read().unwrap_or_else(|e| e.into_inner());
        match entries.get(target) {
            None => HostKeyStatus::Unknown,
            Some(expected) if expected == fingerprint => HostKeyStatus::Known,
            Some(expected) => HostKeyStatus::Changed {
                expected_fingerprint: expected.clone(),
            },
        }
    }

    fn persist(&self, entries: &HashMap<String, String>) -> std::io::Result<()> {
        if let Some(parent) = self.path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut lines: Vec<_> = entries.iter().collect();
        lines.sort();
        let mut content = String::new();
        for (target, fingerprint) in lines {
            content.push_str(&format!("{target} {fingerprint}\n"));
        }
        let tmp = self.path.with_extension("tmp");
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(content.as_bytes())?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, &self.path)?;
        Ok(())
    }

    pub fn trust(&self, target: &str, fingerprint: &str) -> std::io::Result<()> {
        let mut entries = self.entries.write().unwrap_or_else(|e| e.into_inner());
        let mut next = entries.clone();
        next.insert(target.to_owned(), fingerprint.to_owned());
        self.persist(&next)?;
        *entries = next;
        Ok(())
    }

    /// Remove the stored fingerprint for a single `host:port` target.
    /// Returns whether an entry existed.
    pub fn forget(&self, target: &str) -> std::io::Result<bool> {
        let mut entries = self.entries.write().unwrap_or_else(|e| e.into_inner());
        if !entries.contains_key(target) {
            return Ok(false);
        }
        let mut next = entries.clone();
        next.remove(target);
        self.persist(&next)?;
        *entries = next;
        Ok(true)
    }
}
/// Per-user known_hosts stores rooted at `{users_dir}/{username}/known_hosts`.
#[derive(Debug)]
pub struct UserKnownHosts {
    users_dir: PathBuf,
    legacy_path: Option<PathBuf>,
    users: std::sync::Mutex<HashMap<String, KnownHosts>>,
}

impl UserKnownHosts {
    pub fn new(users_dir: impl Into<PathBuf>) -> Self {
        Self {
            users_dir: users_dir.into(),
            legacy_path: None,
            users: std::sync::Mutex::new(HashMap::new()),
        }
    }

    /// Also accept the pre-upgrade global `known_hosts` path for lazy migration.
    pub fn with_legacy(users_dir: impl Into<PathBuf>, legacy_path: impl Into<PathBuf>) -> Self {
        Self {
            users_dir: users_dir.into(),
            legacy_path: Some(legacy_path.into()),
            users: std::sync::Mutex::new(HashMap::new()),
        }
    }

    pub fn for_user(&self, username: &str) -> Result<KnownHosts, String> {
        self.for_user_inner(username, false)
    }

    /// Load a user's trust store; when `allow_legacy` is true (fnOS admin),
    /// import the old global `known_hosts` once if the user has none yet.
    pub fn for_user_migrating(
        &self,
        username: &str,
        allow_legacy: bool,
    ) -> Result<KnownHosts, String> {
        self.for_user_inner(username, allow_legacy)
    }

    fn for_user_inner(&self, username: &str, allow_legacy: bool) -> Result<KnownHosts, String> {
        let dir = crate::store::ensure_user_dir(&self.users_dir, username)?;
        let mut users = self.users.lock().unwrap_or_else(|e| e.into_inner());
        if !users.contains_key(username) {
            let path = dir.join("known_hosts");
            let store = KnownHosts::load(&path).unwrap_or_else(|err| {
                tracing::warn!(%err, path = %path.display(), "failed to load known_hosts, starting with empty trust store");
                KnownHosts::empty(path.clone())
            });
            if allow_legacy
                && let Some(legacy_path) = self.legacy_path.as_ref()
                && legacy_path.is_file()
            {
                if path.exists() {
                    // Already migrated by an earlier build; drop the stale
                    // global copy without overwriting this user's store.
                    if let Err(err) = std::fs::remove_file(legacy_path)
                        && err.kind() != std::io::ErrorKind::NotFound
                    {
                        tracing::warn!(
                            %err,
                            path = %legacy_path.display(),
                            username,
                            "failed to delete stale legacy known_hosts"
                        );
                    }
                } else {
                    match KnownHosts::load(legacy_path) {
                        Ok(legacy) => {
                            let entries = legacy
                                .entries
                                .read()
                                .unwrap_or_else(|e| e.into_inner())
                                .clone();
                            match store.persist(&entries) {
                                Ok(()) => {
                                    *store.entries.write().unwrap_or_else(|e| e.into_inner()) =
                                        entries;
                                    match std::fs::remove_file(legacy_path) {
                                        Ok(()) => {
                                            tracing::info!(username, "migrated legacy known_hosts")
                                        }
                                        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                                            tracing::info!(username, "migrated legacy known_hosts")
                                        }
                                        Err(err) => tracing::warn!(
                                            %err,
                                            path = %legacy_path.display(),
                                            username,
                                            "failed to delete legacy known_hosts after migration"
                                        ),
                                    }
                                }
                                Err(err) => {
                                    tracing::warn!(%err, username, "failed to migrate legacy known_hosts")
                                }
                            }
                        }
                        Err(err) => {
                            tracing::warn!(%err, path = %legacy_path.display(), "failed to read legacy known_hosts")
                        }
                    }
                }
            }
            users.insert(username.to_owned(), store);
        }
        Ok(users
            .get(username)
            .expect("known_hosts inserted above")
            .clone())
    }
}

#[derive(Debug, Clone)]
pub struct AuthPrompt {
    pub prompt: String,
    pub echo: bool,
}

/// Bridge between russh's `Handler` callbacks and the WebSocket auth loop.
pub struct PromptBridge {
    prompt_tx: mpsc::UnboundedSender<AuthPrompt>,
    reply_tx: mpsc::UnboundedSender<String>,
    reply_rx: Mutex<mpsc::UnboundedReceiver<String>>,
}

impl PromptBridge {
    pub fn new() -> (Arc<Self>, mpsc::UnboundedReceiver<AuthPrompt>) {
        let (prompt_tx, prompt_rx) = mpsc::unbounded_channel();
        let (reply_tx, reply_rx) = mpsc::unbounded_channel();
        (
            Arc::new(Self {
                prompt_tx,
                reply_tx,
                reply_rx: Mutex::new(reply_rx),
            }),
            prompt_rx,
        )
    }

    /// Emit an authentication prompt to the gateway for the WS client.
    pub fn emit(&self, prompt: String, echo: bool) -> Result<(), SshError> {
        self.prompt_tx
            .send(AuthPrompt { prompt, echo })
            .map_err(|_| SshError::PromptClosed)
    }

    /// Called by the gateway when a WS `auth_response` arrives.
    pub fn reply(&self, value: String) -> bool {
        self.reply_tx.send(value).is_ok()
    }

    /// Wait for the reply pushed by the WS gateway after an AuthPrompt.
    pub async fn ask(&self) -> Result<String, SshError> {
        self.reply_rx
            .lock()
            .await
            .recv()
            .await
            .ok_or(SshError::PromptClosed)
    }
}

pub struct SshHandler {
    pub target: String,
    pub known_hosts: KnownHosts,
    pub bridge: Arc<PromptBridge>,
    pub reject_reason: Arc<Mutex<Option<String>>>,
}

impl client::Handler for SshHandler {
    type Error = russh::Error;

    async fn check_server_key(
        &mut self,
        server_public_key: &PublicKeyOrCertificate,
    ) -> Result<bool, Self::Error> {
        let fingerprint = server_public_key
            .public_key()
            .fingerprint(HashAlg::Sha256)
            .to_string();
        match self.known_hosts.status(&self.target, &fingerprint) {
            HostKeyStatus::Known => Ok(true),
            HostKeyStatus::Changed {
                expected_fingerprint,
            } => {
                let reason = format!(
                    "主机密钥已变更（{expected_fingerprint} -> {fingerprint}），已拒绝连接以防中间人攻击"
                );
                *self.reject_reason.lock().await = Some(reason);
                Ok(false)
            }
            HostKeyStatus::Unknown => {
                let prompt = format!(
                    "首次连接 {}: 主机指纹 {fingerprint}。输入 yes 信任并继续，其他输入将断开：",
                    self.target
                );
                if self.bridge.emit(prompt, true).is_err() {
                    return Ok(false);
                }
                match self.bridge.ask().await {
                    Ok(answer) if answer.trim().eq_ignore_ascii_case("yes") => {
                        if let Err(err) = self.known_hosts.trust(&self.target, &fingerprint) {
                            *self.reject_reason.lock().await = Some(err.to_string());
                            return Ok(false);
                        }
                        Ok(true)
                    }
                    _ => {
                        *self.reject_reason.lock().await = Some(
                            SshError::HostKeyRejected {
                                target: self.target.clone(),
                            }
                            .to_string(),
                        );
                        Ok(false)
                    }
                }
            }
        }
    }
}

/// An established SSH session with an interactive PTY shell channel.
pub struct AttachedSession {
    pub handle: Handle<SshHandler>,
    pub channel: Channel<Msg>,
}

impl AttachedSession {
    pub async fn wait(&mut self) -> Option<ChannelMsg> {
        self.channel.wait().await
    }

    pub async fn data(&self, bytes: &[u8]) -> Result<(), russh::Error> {
        let mut remaining = bytes;
        while !remaining.is_empty() {
            let chunk = remaining
                .len()
                .min(self.channel.writable_packet_size().await.max(1));
            let (head, tail) = remaining.split_at(chunk);
            self.channel.data_bytes(head.to_vec()).await?;
            remaining = tail;
        }
        Ok(())
    }

    pub async fn resize(
        &self,
        cols: u16,
        rows: u16,
        px_w: u16,
        px_h: u16,
    ) -> Result<(), russh::Error> {
        self.channel
            .window_change(cols as u32, rows as u32, px_w as u32, px_h as u32)
            .await
    }

    pub async fn shutdown(&self) {
        let _ = self.channel.close().await;
        let _ = self
            .handle
            .disconnect(Disconnect::ByApplication, "session closed", "")
            .await;
    }
}

/// Validated SSH target, authentication input and initial terminal size.
pub struct SessionRequest {
    pub host: String,
    pub port: u16,
    pub username: String,
    pub cols: u16,
    pub rows: u16,
    pub px_w: u16,
    pub px_h: u16,
    pub auth_method: AuthMethod,
    pub password: Option<String>,
    pub private_key: Option<String>,
    pub key_passphrase: Option<String>,
}

fn key_may_be_encrypted(raw: &str, err: &russh::keys::Error) -> bool {
    matches!(err, russh::keys::Error::KeyIsEncrypted)
        || raw.contains("ENCRYPTED")
        || raw
            .lines()
            .any(|line| line.trim_start().starts_with("Encryption:"))
}

async fn authenticate_keyboard_interactive(
    handle: &mut Handle<SshHandler>,
    username: &str,
    bridge: &Arc<PromptBridge>,
) -> Result<(), SshError> {
    let mut resp = handle
        .authenticate_keyboard_interactive_start(username.to_owned(), None)
        .await?;
    loop {
        match resp {
            KeyboardInteractiveAuthResponse::Success => return Ok(()),
            KeyboardInteractiveAuthResponse::InfoRequest { prompts, .. } => {
                let mut answers = Vec::with_capacity(prompts.len());
                for prompt in prompts {
                    bridge.emit(prompt.prompt, prompt.echo)?;
                    let answer = bridge.ask().await?;
                    if answer.len() > limits::MAX_AUTH_RESPONSE_LEN {
                        return Err(SshError::AuthResponseTooLong);
                    }
                    answers.push(answer);
                }
                resp = handle
                    .authenticate_keyboard_interactive_respond(answers)
                    .await?;
            }
            KeyboardInteractiveAuthResponse::Failure { .. } => {
                return Err(SshError::AuthFailed);
            }
        }
    }
}

/// Connect, authenticate and open a PTY shell.
pub async fn open_session(
    known_hosts: KnownHosts,
    bridge: Arc<PromptBridge>,
    reject_reason: Arc<Mutex<Option<String>>>,
    req: SessionRequest,
) -> Result<AttachedSession, SshError> {
    let SessionRequest {
        host,
        port,
        username,
        cols,
        rows,
        px_w,
        px_h,
        auth_method,
        password,
        private_key,
        key_passphrase,
    } = req;
    let target = format!("{host}:{port}");
    let handler = SshHandler {
        target: target.clone(),
        known_hosts,
        bridge: bridge.clone(),
        reject_reason: reject_reason.clone(),
    };
    let mut handle =
        client::connect(Arc::new(client_config()), (host.as_str(), port), handler).await?;

    // Try "none" first (some servers allow it, otherwise it reveals methods).
    if !handle.authenticate_none(username.clone()).await?.success() {
        match auth_method {
            AuthMethod::Password => {
                let password = match password {
                    Some(password) if !password.is_empty() => password,
                    _ => {
                        bridge.emit(format!("{username}@{target} 的 SSH 密码："), false)?;
                        bridge.ask().await?
                    }
                };
                if password.len() > limits::MAX_AUTH_RESPONSE_LEN {
                    return Err(SshError::AuthResponseTooLong);
                }
                let auth = handle
                    .authenticate_password(username.clone(), password)
                    .await?;
                if !auth.success() {
                    // Fall back to keyboard-interactive (2FA / PAM / OTP).
                    authenticate_keyboard_interactive(&mut handle, &username, &bridge).await?;
                }
            }
            AuthMethod::Key => {
                let raw_key = private_key.ok_or(SshError::MissingPrivateKey)?;
                if raw_key.len() > limits::MAX_PRIVATE_KEY_LEN {
                    return Err(SshError::AuthResponseTooLong);
                }
                let mut passphrase = key_passphrase.filter(|value| !value.is_empty());
                let decoded = match decode_secret_key(&raw_key, passphrase.as_deref()) {
                    Ok(key) => key,
                    Err(err) if passphrase.is_none() && key_may_be_encrypted(&raw_key, &err) => {
                        bridge.emit(format!("{username}@{target} 的 SSH 私钥口令："), false)?;
                        let answer = bridge.ask().await?;
                        if answer.len() > limits::MAX_AUTH_RESPONSE_LEN {
                            return Err(SshError::AuthResponseTooLong);
                        }
                        if answer.is_empty() {
                            return Err(SshError::InvalidPrivateKey);
                        }
                        passphrase = Some(answer);
                        decode_secret_key(&raw_key, passphrase.as_deref())
                            .map_err(|_| SshError::InvalidPrivateKey)?
                    }
                    Err(_) => return Err(SshError::InvalidPrivateKey),
                };
                let hash_alg = if decoded.algorithm().is_rsa() {
                    match handle.best_supported_rsa_hash().await? {
                        Some(alg) => alg,
                        // No server-sig-algs extension: prefer rsa-sha2-256 over
                        // legacy ssh-rsa (SHA-1) for modern OpenSSH servers.
                        None => Some(HashAlg::Sha256),
                    }
                } else {
                    None
                };
                let key = PrivateKeyWithHashAlg::new(Arc::new(decoded), hash_alg);
                let auth = handle.authenticate_publickey(username.clone(), key).await?;
                if !auth.success() {
                    return Err(SshError::AuthFailed);
                }
            }
        }
    }

    let channel = handle.channel_open_session().await?;
    channel
        .request_pty(
            true,
            "xterm-256color",
            cols as u32,
            rows as u32,
            px_w as u32,
            px_h as u32,
            &[(Pty::TTY_OP_END, 0)],
        )
        .await?;
    channel.request_shell(true).await?;

    Ok(AttachedSession { handle, channel })
}

#[cfg(test)]
mod tests {
    use super::{HostKeyStatus, KnownHosts, UserKnownHosts};

    #[test]
    fn forget_removes_only_selected_host() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("known_hosts");
        let store = KnownHosts::load(&path).unwrap();
        store.trust("a.example:22", "SHA256:AAA").unwrap();
        store.trust("b.example:2222", "SHA256:BBB").unwrap();

        assert!(store.forget("a.example:22").unwrap());
        assert!(!store.forget("a.example:22").unwrap());
        assert_eq!(
            store.status("a.example:22", "SHA256:AAA"),
            HostKeyStatus::Unknown
        );

        let reloaded = KnownHosts::load(&path).unwrap();
        assert_eq!(
            reloaded.status("a.example:22", "SHA256:AAA"),
            HostKeyStatus::Unknown
        );
        assert_eq!(
            reloaded.status("b.example:2222", "SHA256:BBB"),
            HostKeyStatus::Known
        );
    }

    #[test]
    fn migrates_legacy_known_hosts_only_for_admin() {
        let root = tempfile::tempdir().unwrap();
        let share = root.path().join("share");
        let legacy = root.path().join("legacy-known_hosts");
        std::fs::write(&legacy, "legacy.example:22 SHA256:LEGACY\n").unwrap();
        let hosts = UserKnownHosts::with_legacy(&share, &legacy);

        let bob = hosts.for_user_migrating("bob", false).unwrap();
        assert_eq!(
            bob.status("legacy.example:22", "SHA256:LEGACY"),
            HostKeyStatus::Unknown
        );
        assert!(!share.join("bob").join("known_hosts").exists());

        let alice = hosts.for_user_migrating("alice", true).unwrap();
        assert_eq!(
            alice.status("legacy.example:22", "SHA256:LEGACY"),
            HostKeyStatus::Known
        );
        assert!(share.join("alice").join("known_hosts").is_file());
        assert!(!legacy.exists());
    }
}
