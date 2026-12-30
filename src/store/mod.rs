//! Server-side persistence for saved connection metadata and encrypted
//! authentication credentials, isolated per fnOS user.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use aes_gcm::aead::consts::U12;
use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use serde::{Deserialize, Serialize};
use tokio::sync::Mutex;
use tracing::warn;

use crate::protocol::{AuthMethod, TargetError, limits, validate_target};

pub const MAX_CONNECTIONS: usize = 30;
const MAX_ID_LEN: usize = 64;
const MAX_NAME_LEN: usize = 64;

/// Build-time switch for persisting SSH credentials to disk. When disabled,
/// passwords, private keys and passphrases remain usable and can be saved, but
/// only in memory for the lifetime of the service process.
pub const PASSWORD_SAVE_ENABLED: bool = cfg!(feature = "password-save");

static NEXT_ID: AtomicU64 = AtomicU64::new(1);

/// Saved connection metadata and authentication selection. Mirrors
/// `ConnectionConfig` in the frontend. Secret input fields are write-only and
/// are never serialized back to clients or to `connections.json`.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SavedConnection {
    pub id: String,
    pub name: String,
    pub host: String,
    pub port: u16,
    pub username: String,
    #[serde(default)]
    pub auth_method: AuthMethod,
    #[serde(default)]
    pub has_password: bool,
    #[serde(default)]
    pub has_private_key: bool,
    #[serde(default)]
    pub locked: bool,
    #[serde(default)]
    pub created_at: u64,
    #[serde(default)]
    pub updated_at: u64,
    /// Write-only password update for `PUT /api/connections`.
    #[serde(default, skip_serializing)]
    pub password: Option<String>,
    /// Write-only private key update for `PUT /api/connections`.
    #[serde(default, skip_serializing)]
    pub private_key: Option<String>,
    /// Write-only private key passphrase update for `PUT /api/connections`.
    #[serde(default, skip_serializing)]
    pub key_passphrase: Option<String>,
    /// Write-only request to remove any saved credential for this connection.
    #[serde(default, skip_serializing)]
    pub clear_credential: bool,
}

impl fmt::Debug for SavedConnection {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SavedConnection")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("host", &self.host)
            .field("port", &self.port)
            .field("username", &self.username)
            .field("auth_method", &self.auth_method)
            .field("has_password", &self.has_password)
            .field("has_private_key", &self.has_private_key)
            .field("locked", &self.locked)
            .field("created_at", &self.created_at)
            .field("updated_at", &self.updated_at)
            .field("password", &self.password.as_ref().map(|_| "<redacted>"))
            .field(
                "private_key",
                &self.private_key.as_ref().map(|_| "<redacted>"),
            )
            .field(
                "key_passphrase",
                &self.key_passphrase.as_ref().map(|_| "<redacted>"),
            )
            .field("clear_credential", &self.clear_credential)
            .finish()
    }
}

/// Decrypted credential used only while opening an SSH session.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Credential {
    Password {
        password: String,
    },
    PrivateKey {
        private_key: String,
        #[serde(default)]
        passphrase: Option<String>,
    },
}

impl Credential {
    fn kind(&self) -> SecretKind {
        match self {
            Self::Password { .. } => SecretKind::Password,
            Self::PrivateKey { .. } => SecretKind::PrivateKey,
        }
    }
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Password { .. } => f.write_str("Credential::Password(<redacted>)"),
            Self::PrivateKey { .. } => f.write_str("Credential::PrivateKey(<redacted>)"),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum SecretKind {
    Password,
    PrivateKey,
}

fn secret_kind(auth_method: AuthMethod) -> SecretKind {
    match auth_method {
        AuthMethod::Password => SecretKind::Password,
        AuthMethod::Key => SecretKind::PrivateKey,
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct StoredSecret {
    kind: SecretKind,
    nonce: String,
    ciphertext: String,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct StoreFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    connections: Vec<SavedConnection>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SecretsFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    secrets: HashMap<String, StoredSecret>,
}

/// Legacy (pre-per-user-directory) global files keyed by fnOS UID string.
#[derive(Debug, Default, Serialize, Deserialize)]
struct LegacyStoreFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    users: HashMap<String, Vec<SavedConnection>>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct LegacySecretsFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    users: HashMap<String, HashMap<String, StoredSecret>>,
}

struct UserStore {
    connections: Vec<SavedConnection>,
    secrets: HashMap<String, StoredSecret>,
    key: Option<[u8; 32]>,
    /// Plaintext credentials cached in memory when `PASSWORD_SAVE_ENABLED`
    /// is false; never written to disk.
    memory_secrets: HashMap<String, Credential>,
}

enum CredentialAction {
    Keep,
    Clear,
    Set(Credential),
}

struct SanitizedConnection {
    connection: SavedConnection,
    credential: CredentialAction,
}

fn default_version() -> u32 {
    1
}

fn now_millis() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|duration| duration.as_millis() as u64)
        .unwrap_or(0)
}

fn fresh_id() -> String {
    let seq = NEXT_ID.fetch_add(1, Ordering::Relaxed);
    format!("conn-{}-{seq}", now_millis())
}

fn sanitize_name(raw: &str, fallback: &str) -> String {
    let trimmed = raw.trim();
    let value = if trimmed.is_empty() {
        fallback
    } else {
        trimmed
    };
    value.chars().take(MAX_NAME_LEN).collect()
}

fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

/// Validate and normalize a client-supplied connection list.
///
/// Mirrors the frontend rules: at most 30 entries, valid target, unique
/// (host, port, username), whitelisted fields only.
fn sanitize_connections(input: Vec<SavedConnection>) -> Result<Vec<SanitizedConnection>, String> {
    if input.len() > MAX_CONNECTIONS {
        return Err(format!("最多保存 {MAX_CONNECTIONS} 条连接"));
    }
    let now = now_millis();
    let mut seen_ids = HashSet::new();
    let mut seen_targets = HashSet::new();
    let mut out = Vec::with_capacity(input.len());

    for raw in input {
        let target =
            validate_target(&raw.host, raw.port, &raw.username).map_err(|err| match err {
                TargetError::InvalidHost => "主机或端口格式无效".to_owned(),
                TargetError::InvalidPort => "端口范围无效".to_owned(),
                TargetError::InvalidUsername => "SSH 用户名无效".to_owned(),
                TargetError::InvalidSize => "终端尺寸无效".to_owned(),
            })?;
        if raw
            .password
            .as_ref()
            .is_some_and(|value| value.len() > limits::MAX_AUTH_RESPONSE_LEN)
        {
            return Err("保存的密码过长".to_owned());
        }
        if raw
            .private_key
            .as_ref()
            .is_some_and(|value| value.len() > limits::MAX_PRIVATE_KEY_LEN)
        {
            return Err("SSH 私钥内容过长".to_owned());
        }
        if raw
            .key_passphrase
            .as_ref()
            .is_some_and(|value| value.len() > limits::MAX_AUTH_RESPONSE_LEN)
        {
            return Err("私钥口令过长".to_owned());
        }

        let action = if raw.clear_credential {
            CredentialAction::Clear
        } else {
            match raw.auth_method {
                AuthMethod::Password => match raw.password.as_deref() {
                    Some(password) if !password.is_empty() => {
                        CredentialAction::Set(Credential::Password {
                            password: password.to_owned(),
                        })
                    }
                    _ => CredentialAction::Keep,
                },
                AuthMethod::Key => match raw
                    .private_key
                    .as_deref()
                    .map(str::trim)
                    .filter(|key| !key.is_empty())
                {
                    Some(private_key) => CredentialAction::Set(Credential::PrivateKey {
                        private_key: private_key.to_owned(),
                        passphrase: raw
                            .key_passphrase
                            .filter(|passphrase| !passphrase.is_empty()),
                    }),
                    None => CredentialAction::Keep,
                },
            }
        };

        let (raw_host, port, username) = target;
        let host = raw_host.to_ascii_lowercase();
        let key = format!("{host}|{port}|{username}");
        if !seen_targets.insert(key) {
            return Err("存在重复的主机、端口与用户名".to_owned());
        }
        let mut id = raw.id.trim().to_owned();
        if !valid_id(&id) || seen_ids.contains(&id) {
            id = fresh_id();
        }
        seen_ids.insert(id.clone());
        let created_at = if raw.created_at > 0 {
            raw.created_at
        } else {
            now
        };
        let updated_at = if raw.updated_at > 0 {
            raw.updated_at
        } else {
            created_at
        };
        out.push(SanitizedConnection {
            connection: SavedConnection {
                id,
                name: sanitize_name(&raw.name, &host),
                host,
                port,
                username,
                auth_method: raw.auth_method,
                has_password: false,
                has_private_key: false,
                locked: raw.locked,
                created_at,
                updated_at,
                password: None,
                private_key: None,
                key_passphrase: None,
                clear_credential: false,
            },
            credential: action,
        });
    }
    Ok(out)
}

/// Resolve `{users_dir}/{username}` and enforce that it is a real directory
/// directly under the users root (no traversal, no symlink escape).
pub fn ensure_user_dir(users_dir: &Path, username: &str) -> Result<PathBuf, String> {
    if !crate::auth::validate_username(username) {
        return Err("无效的用户名".to_owned());
    }
    std::fs::create_dir_all(users_dir).map_err(|e| format!("创建用户数据根目录失败: {e}"))?;
    let base =
        std::fs::canonicalize(users_dir).map_err(|e| format!("解析用户数据根目录失败: {e}"))?;
    let dir = base.join(username);
    if dir.parent() != Some(base.as_path()) {
        return Err("无效的用户目录".to_owned());
    }
    std::fs::create_dir_all(&dir).map_err(|e| format!("创建用户目录失败: {e}"))?;
    let meta = std::fs::symlink_metadata(&dir).map_err(|e| format!("读取用户目录失败: {e}"))?;
    if meta.file_type().is_symlink() || !meta.file_type().is_dir() {
        return Err("用户目录类型无效".to_owned());
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700))
            .map_err(|e| format!("设置用户目录权限失败: {e}"))?;
    }
    Ok(dir)
}

struct LegacyPaths {
    data_dir: PathBuf,
    config_dir: PathBuf,
}

pub struct ConnectionStore {
    users_dir: PathBuf,
    legacy: Option<LegacyPaths>,
    users: Mutex<HashMap<String, UserStore>>,
}

impl ConnectionStore {
    pub fn new(users_dir: &Path) -> Self {
        Self {
            users_dir: users_dir.to_path_buf(),
            legacy: None,
            users: Mutex::new(HashMap::new()),
        }
    }

    /// Construct a store that lazily migrates pre-upgrade global files from
    /// `data_dir` / `config_dir` into each user's `users/{username}` directory
    /// on first use.
    pub fn with_legacy(users_dir: &Path, data_dir: &Path, config_dir: &Path) -> Self {
        Self {
            users_dir: users_dir.to_path_buf(),
            legacy: Some(LegacyPaths {
                data_dir: data_dir.to_path_buf(),
                config_dir: config_dir.to_path_buf(),
            }),
            users: Mutex::new(HashMap::new()),
        }
    }

    fn user_dir(&self, username: &str) -> Result<PathBuf, String> {
        ensure_user_dir(&self.users_dir, username)
    }

    /// Import one legacy UID's connections and credentials into the new
    /// per-user directory. Credentials are decrypted with the old global key
    /// and re-encrypted with the user's fresh key. `connections.json` is
    /// written last and doubles as the per-user migration marker.
    fn migrate_legacy_user(uid: u32, dir: &Path, legacy: &LegacyPaths) -> Result<(), String> {
        let legacy_connections_path = legacy.data_dir.join("connections.json");
        let legacy_file = match Self::load_json::<LegacyStoreFile>(&legacy_connections_path) {
            Ok(Some(file)) => file,
            Ok(None) => return Ok(()),
            Err(err) => {
                warn!(%err, path = %legacy_connections_path.display(), "failed to load legacy connections");
                return Ok(());
            }
        };
        let uid_key = uid.to_string();
        let Some(raw_connections) = legacy_file.users.get(&uid_key).cloned() else {
            return Ok(());
        };
        let sanitized = sanitize_connections(raw_connections)?;
        let mut connections: Vec<SavedConnection> =
            sanitized.into_iter().map(|item| item.connection).collect();
        let connection_ids: HashSet<String> =
            connections.iter().map(|item| item.id.clone()).collect();

        let connections_path = dir.join("connections.json");
        let secrets_path = dir.join("credentials.json");
        let key_path = dir.join("credentials.key");
        let new_key = if PASSWORD_SAVE_ENABLED {
            Some(
                Self::load_or_create_key(&key_path)
                    .ok_or_else(|| "无法准备用户凭据密钥".to_owned())?,
            )
        } else {
            None
        };

        let mut secrets = HashMap::new();
        if let Some(new_key) = new_key.as_ref() {
            let legacy_secrets_path = legacy.data_dir.join("credentials.json");
            let legacy_secrets = match Self::load_json::<LegacySecretsFile>(&legacy_secrets_path) {
                Ok(Some(file)) => file.users.get(&uid_key).cloned().unwrap_or_default(),
                Ok(None) => HashMap::new(),
                Err(err) => {
                    warn!(%err, path = %legacy_secrets_path.display(), "failed to load legacy credentials");
                    HashMap::new()
                }
            };
            let legacy_key = if legacy_secrets.is_empty() {
                None
            } else {
                [
                    legacy.config_dir.join("credentials.key"),
                    legacy.data_dir.join("credentials.key"),
                ]
                .into_iter()
                .filter(|path| path.is_file())
                .find_map(|path| Self::load_key(&path))
            };

            if let Some(old_key) = legacy_key {
                for (id, secret) in legacy_secrets {
                    if !connection_ids.contains(&id) {
                        continue;
                    }
                    let Some(connection) = connections.iter().find(|item| item.id == id) else {
                        continue;
                    };
                    if secret.kind != secret_kind(connection.auth_method) {
                        continue;
                    }
                    if !PASSWORD_SAVE_ENABLED && matches!(secret.kind, SecretKind::Password) {
                        continue;
                    }
                    match Self::decrypt_secret(&old_key, uid, &id, &secret) {
                        Ok(credential) => {
                            match Self::encrypt_secret(new_key, uid, &id, &credential) {
                                Ok(migrated) => {
                                    secrets.insert(id, migrated);
                                }
                                Err(err) => {
                                    warn!(connection_id = %id, %err, "failed to re-encrypt legacy credential")
                                }
                            }
                        }
                        Err(err) => {
                            warn!(connection_id = %id, %err, "failed to decrypt legacy credential")
                        }
                    }
                }
            } else if !legacy_secrets.is_empty() {
                warn!(
                    uid,
                    "legacy credential key unavailable; migrating connection metadata only"
                );
            }
        }

        for item in &mut connections {
            item.password = None;
            item.private_key = None;
            item.key_passphrase = None;
            item.clear_credential = false;
            item.has_password = secrets
                .get(&item.id)
                .is_some_and(|secret| matches!(secret.kind, SecretKind::Password));
            item.has_private_key = secrets
                .get(&item.id)
                .is_some_and(|secret| matches!(secret.kind, SecretKind::PrivateKey));
        }

        if PASSWORD_SAVE_ENABLED {
            let secrets_file = SecretsFile {
                version: 1,
                secrets: secrets.clone(),
            };
            Self::write_json_sync(&secrets_path, &secrets_file)
                .map_err(|err| format!("写入迁移凭据失败: {err}"))?;
        }
        let file = StoreFile {
            version: 1,
            connections: connections.clone(),
        };
        Self::write_json_sync(&connections_path, &file)
            .map_err(|err| format!("写入迁移连接失败: {err}"))?;
        tracing::info!(
            uid,
            connections = connections.len(),
            secrets = secrets.len(),
            "migrated legacy user data"
        );
        Self::purge_legacy_user(legacy, &uid_key);
        Ok(())
    }

    /// Remove the migrated UID from the legacy global files so no stale
    /// metadata or ciphertext remains in `TRIM_PKGVAR`. Other UIDs are kept
    /// for their own lazy migration; files and the legacy key are deleted once
    /// no legacy entries remain and every file was processed cleanly.
    fn purge_legacy_user(legacy: &LegacyPaths, uid_key: &str) {
        fn remove_file_if_exists(path: &Path, what: &str) -> bool {
            match std::fs::remove_file(path) {
                Ok(()) => true,
                Err(err) if err.kind() == std::io::ErrorKind::NotFound => true,
                Err(err) => {
                    warn!(%err, path = %path.display(), "failed to delete legacy {what}");
                    false
                }
            }
        }

        let connections_path = legacy.data_dir.join("connections.json");
        let secrets_path = legacy.data_dir.join("credentials.json");
        if !connections_path.exists() && !secrets_path.exists() {
            return;
        }
        let mut clean = true;
        let mut legacy_users_left = 0usize;

        match Self::load_json::<LegacyStoreFile>(&connections_path) {
            Ok(Some(mut file)) => {
                let had_uid = file.users.remove(uid_key).is_some();
                if file.users.is_empty() {
                    clean &= remove_file_if_exists(&connections_path, "connections");
                } else {
                    legacy_users_left += file.users.len();
                    if had_uid {
                        let version = if file.version == 0 { 1 } else { file.version };
                        file.version = version;
                        if let Err(err) = Self::write_json_sync(&connections_path, &file) {
                            warn!(%err, path = %connections_path.display(), "failed to prune legacy connections");
                            clean = false;
                        }
                    }
                }
            }
            Ok(None) => {}
            Err(err) => {
                warn!(%err, path = %connections_path.display(), "failed to reload legacy connections for cleanup");
                clean = false;
            }
        }

        match Self::load_json::<LegacySecretsFile>(&secrets_path) {
            Ok(Some(mut file)) => {
                let had_uid = file.users.remove(uid_key).is_some();
                if file.users.is_empty() {
                    clean &= remove_file_if_exists(&secrets_path, "credentials");
                } else {
                    legacy_users_left += file.users.len();
                    if had_uid {
                        let version = if file.version == 0 { 1 } else { file.version };
                        file.version = version;
                        if let Err(err) = Self::write_json_sync(&secrets_path, &file) {
                            warn!(%err, path = %secrets_path.display(), "failed to prune legacy credentials");
                            clean = false;
                        }
                    }
                }
            }
            Ok(None) => {}
            Err(err) => {
                warn!(%err, path = %secrets_path.display(), "failed to reload legacy credentials for cleanup");
                clean = false;
            }
        }

        if clean && legacy_users_left == 0 {
            for path in [
                legacy.config_dir.join("credentials.key"),
                legacy.data_dir.join("credentials.key"),
            ] {
                clean &= remove_file_if_exists(&path, "credential key");
            }
        }
        if clean && legacy_users_left == 0 {
            tracing::info!("removed legacy global data after migration");
        }
    }

    fn load_user(&self, uid: u32, username: &str) -> Result<UserStore, String> {
        let dir = self.user_dir(username)?;
        let connections_path = dir.join("connections.json");
        let secrets_path = dir.join("credentials.json");
        let key_path = dir.join("credentials.key");
        if let Some(legacy) = self.legacy.as_ref() {
            if !connections_path.exists() {
                if let Err(err) = Self::migrate_legacy_user(uid, &dir, legacy) {
                    warn!(%err, uid, username, "failed to migrate legacy user data");
                }
            } else {
                // Clean up legacy leftovers for users already migrated by an
                // earlier build, without touching entries for other UIDs.
                Self::purge_legacy_user(legacy, &uid.to_string());
            }
        }
        let key = if PASSWORD_SAVE_ENABLED {
            Self::load_or_create_key(&key_path)
        } else {
            None
        };

        let mut connections = match Self::load_json::<StoreFile>(&connections_path) {
            Ok(Some(file)) => file.connections,
            Ok(None) => Vec::new(),
            Err(err) => {
                warn!(%err, path = %connections_path.display(), "failed to load saved connections");
                Vec::new()
            }
        };
        for item in &mut connections {
            item.password = None;
            item.private_key = None;
            item.key_passphrase = None;
            item.clear_credential = false;
            item.has_password = false;
            item.has_private_key = false;
        }
        let mut secrets = HashMap::new();
        if PASSWORD_SAVE_ENABLED {
            secrets = match Self::load_json::<SecretsFile>(&secrets_path) {
                Ok(Some(file)) => file.secrets,
                Ok(None) => HashMap::new(),
                Err(err) => {
                    warn!(%err, path = %secrets_path.display(), "failed to load saved credentials");
                    HashMap::new()
                }
            };
            for item in &mut connections {
                if let Some(secret) = secrets.get(&item.id) {
                    match secret.kind {
                        SecretKind::Password => item.has_password = true,
                        SecretKind::PrivateKey => item.has_private_key = true,
                    }
                }
            }
            secrets.retain(|_, secret| !secret.ciphertext.is_empty() && !secret.nonce.is_empty());
        } else {
            // Memory-only build: remove any credential files written by a
            // password-saving build and never load or persist credentials.
            for path in [&secrets_path, &key_path] {
                if let Err(err) = std::fs::remove_file(path)
                    && err.kind() != std::io::ErrorKind::NotFound
                {
                    warn!(%err, path = %path.display(), "failed to clear persisted credentials");
                }
            }
        }

        Ok(UserStore {
            connections,
            secrets,
            key,
            memory_secrets: HashMap::new(),
        })
    }

    fn load_json<T: for<'de> Deserialize<'de>>(path: &Path) -> std::io::Result<Option<T>> {
        if !path.exists() {
            return Ok(None);
        }
        let content = std::fs::read_to_string(path)?;
        serde_json::from_str(&content)
            .map(Some)
            .map_err(|err| std::io::Error::new(std::io::ErrorKind::InvalidData, err))
    }

    fn load_key(path: &Path) -> Option<[u8; 32]> {
        let content = match std::fs::read_to_string(path) {
            Ok(content) => content,
            Err(err) => {
                warn!(%err, path = %path.display(), "failed to read credential key");
                return None;
            }
        };
        let decoded = match hex::decode(content.trim()) {
            Ok(decoded) if decoded.len() == 32 => decoded,
            _ => {
                warn!(path = %path.display(), "credential key is invalid");
                return None;
            }
        };
        let mut key = [0u8; 32];
        key.copy_from_slice(&decoded);
        Some(key)
    }

    fn load_or_create_key(path: &Path) -> Option<[u8; 32]> {
        if path.exists() {
            return Self::load_key(path);
        }
        let mut key = [0u8; 32];
        if let Err(err) = getrandom::fill(&mut key) {
            warn!(%err, "failed to generate credential key");
            return None;
        }
        if let Err(err) = Self::write_key(path, &key) {
            warn!(%err, path = %path.display(), "failed to persist credential key");
            return None;
        }
        Some(key)
    }

    fn write_key(path: &Path, key: &[u8; 32]) -> std::io::Result<()> {
        Self::write_bytes_atomic(path, hex::encode(key).as_bytes())
    }

    fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        use std::io::Write;
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let file_name = path
            .file_name()
            .and_then(|name| name.to_str())
            .ok_or_else(|| std::io::Error::other("invalid storage file path"))?;
        let tmp = path.with_file_name(format!(".{file_name}.tmp"));
        let mut options = std::fs::OpenOptions::new();
        options.write(true).create(true).truncate(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.mode(0o600);
        }
        let mut file = options.open(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        std::fs::rename(&tmp, path)?;
        Ok(())
    }

    fn write_json_sync<T: Serialize>(path: &Path, file: &T) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(file)
            .map_err(|err| std::io::Error::other(err.to_string()))?;
        Self::write_bytes_atomic(path, &bytes)
    }

    async fn write_atomic<T: Serialize>(path: &Path, file: &T) -> std::io::Result<()> {
        let bytes = serde_json::to_vec_pretty(file)
            .map_err(|err| std::io::Error::other(err.to_string()))?;
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || Self::write_bytes_atomic(&path, &bytes))
            .await
            .map_err(|err| std::io::Error::other(err.to_string()))?
    }

    fn aad(uid: u32, connection_id: &str) -> String {
        format!("niuterm:v1:{uid}:{connection_id}")
    }

    fn encrypt_secret(
        key: &[u8; 32],
        uid: u32,
        connection_id: &str,
        credential: &Credential,
    ) -> Result<StoredSecret, String> {
        let plaintext =
            serde_json::to_vec(credential).map_err(|err| format!("序列化凭据失败: {err}"))?;
        let mut nonce_bytes = [0u8; 12];
        getrandom::fill(&mut nonce_bytes).map_err(|err| format!("生成凭据随机数失败: {err}"))?;
        let cipher_key: Key<Aes256Gcm> = (*key).into();
        let cipher = Aes256Gcm::new(&cipher_key);
        let nonce: Nonce<U12> = nonce_bytes.into();
        let aad = Self::aad(uid, connection_id);
        let ciphertext = cipher
            .encrypt(
                &nonce,
                Payload {
                    msg: &plaintext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| "加密凭据失败".to_owned())?;
        Ok(StoredSecret {
            kind: credential.kind(),
            nonce: hex::encode(nonce_bytes),
            ciphertext: hex::encode(ciphertext),
        })
    }

    fn decrypt_secret(
        key: &[u8; 32],
        uid: u32,
        connection_id: &str,
        secret: &StoredSecret,
    ) -> Result<Credential, String> {
        let nonce_bytes = hex::decode(&secret.nonce).map_err(|_| "凭据随机数无效".to_owned())?;
        let nonce_array: [u8; 12] = nonce_bytes
            .try_into()
            .map_err(|_| "凭据随机数无效".to_owned())?;
        let ciphertext = hex::decode(&secret.ciphertext).map_err(|_| "凭据密文无效".to_owned())?;
        let cipher_key: Key<Aes256Gcm> = (*key).into();
        let cipher = Aes256Gcm::new(&cipher_key);
        let nonce: Nonce<U12> = nonce_array.into();
        let aad = Self::aad(uid, connection_id);
        let plaintext = cipher
            .decrypt(
                &nonce,
                Payload {
                    msg: &ciphertext,
                    aad: aad.as_bytes(),
                },
            )
            .map_err(|_| "凭据解密失败".to_owned())?;
        serde_json::from_slice::<Credential>(&plaintext)
            .map_err(|err| format!("解析凭据失败: {err}"))
    }

    /// Load the user's store into the cache if needed.
    fn ensure_user<'a>(
        &self,
        users: &'a mut HashMap<String, UserStore>,
        uid: u32,
        username: &str,
    ) -> Result<&'a mut UserStore, String> {
        if !users.contains_key(username) {
            let store = self.load_user(uid, username)?;
            users.insert(username.to_owned(), store);
        }
        Ok(users.get_mut(username).expect("user inserted above"))
    }

    pub async fn list(&self, uid: u32, username: &str) -> Vec<SavedConnection> {
        let mut guard = self.users.lock().await;
        match self.ensure_user(&mut guard, uid, username) {
            Ok(user) => user.connections.clone(),
            Err(err) => {
                warn!(%err, username, "failed to load user connections");
                Vec::new()
            }
        }
    }

    pub async fn find(&self, uid: u32, username: &str, id: &str) -> Option<SavedConnection> {
        let mut guard = self.users.lock().await;
        let user = self.ensure_user(&mut guard, uid, username).ok()?;
        user.connections.iter().find(|item| item.id == id).cloned()
    }

    pub async fn credential(&self, uid: u32, username: &str, id: &str) -> Option<Credential> {
        let mut guard = self.users.lock().await;
        let user = self.ensure_user(&mut guard, uid, username).ok()?;
        if !PASSWORD_SAVE_ENABLED {
            return user.memory_secrets.get(id).cloned();
        }
        let stored = user.secrets.get(id)?.clone();
        let Some(key) = user.key else {
            warn!(connection_id = id, "credential storage key unavailable");
            return None;
        };
        match Self::decrypt_secret(&key, uid, id, &stored) {
            Ok(credential) => Some(credential),
            Err(err) => {
                warn!(connection_id = id, %err, "failed to decrypt stored credential");
                None
            }
        }
    }

    /// Replace the persisted list for one user. Returns the stored metadata
    /// (without secret material). Credentials are preserved by connection id
    /// when no replacement is provided.
    pub async fn replace(
        &self,
        uid: u32,
        username: &str,
        items: Vec<SavedConnection>,
    ) -> Result<Vec<SavedConnection>, String> {
        let sanitized = sanitize_connections(items)?;
        let dir = self.user_dir(username)?;
        let secrets_path = dir.join("credentials.json");
        let connections_path = dir.join("connections.json");

        let mut guard = self.users.lock().await;
        self.ensure_user(&mut guard, uid, username)?;
        let user = guard.get_mut(username).expect("user inserted above");

        if !PASSWORD_SAVE_ENABLED {
            let old_memory = user.memory_secrets.clone();
            let mut next_meta = Vec::with_capacity(sanitized.len());
            let mut next_memory = HashMap::new();
            for item in sanitized {
                let mut connection = item.connection;
                let credential = match item.credential {
                    CredentialAction::Clear => None,
                    CredentialAction::Set(credential) => Some(credential),
                    CredentialAction::Keep => old_memory
                        .get(&connection.id)
                        .filter(|credential| {
                            credential.kind() == secret_kind(connection.auth_method)
                        })
                        .cloned(),
                };
                match credential.as_ref().map(Credential::kind) {
                    Some(SecretKind::Password) => connection.has_password = true,
                    Some(SecretKind::PrivateKey) => connection.has_private_key = true,
                    None => {}
                }
                if let Some(credential) = credential {
                    next_memory.insert(connection.id.clone(), credential);
                }
                next_meta.push(connection);
            }
            let file = StoreFile {
                version: 1,
                connections: next_meta.clone(),
            };
            if let Err(err) = Self::write_atomic(&connections_path, &file).await {
                return Err(format!("保存连接失败: {err}"));
            }
            user.connections = next_meta.clone();
            user.memory_secrets = next_memory;
            user.secrets.clear();
            return Ok(next_meta);
        }

        let Some(key) = user.key else {
            return Err("凭据存储密钥不可用".to_owned());
        };
        let old_user_secrets = user.secrets.clone();
        let old_user_secrets_for_rollback = old_user_secrets.clone();
        let mut next_meta = Vec::with_capacity(sanitized.len());
        let mut next_user_secrets = HashMap::new();

        for item in sanitized {
            let mut connection = item.connection;
            let stored = match item.credential {
                CredentialAction::Clear => None,
                CredentialAction::Set(credential) => Some(Self::encrypt_secret(
                    &key,
                    uid,
                    &connection.id,
                    &credential,
                )?),
                CredentialAction::Keep => old_user_secrets
                    .get(&connection.id)
                    .filter(|secret| secret.kind == secret_kind(connection.auth_method))
                    .cloned(),
            };
            match stored.as_ref().map(|secret| secret.kind) {
                Some(SecretKind::Password) => connection.has_password = true,
                Some(SecretKind::PrivateKey) => connection.has_private_key = true,
                None => {}
            }
            if let Some(secret) = stored {
                next_user_secrets.insert(connection.id.clone(), secret);
            }
            next_meta.push(connection);
        }

        let secrets_file = SecretsFile {
            version: 1,
            secrets: next_user_secrets.clone(),
        };
        if let Err(err) = Self::write_atomic(&secrets_path, &secrets_file).await {
            return Err(format!("保存凭据失败: {err}"));
        }

        let file = StoreFile {
            version: 1,
            connections: next_meta.clone(),
        };
        if let Err(err) = Self::write_atomic(&connections_path, &file).await {
            let old_file = SecretsFile {
                version: 1,
                secrets: old_user_secrets_for_rollback,
            };
            if let Err(rollback) = Self::write_atomic(&secrets_path, &old_file).await {
                warn!(%rollback, "failed to roll back credentials file");
            }
            return Err(format!("保存连接失败: {err}"));
        }

        user.connections = next_meta.clone();
        user.secrets = next_user_secrets;
        Ok(next_meta)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample(id: &str, host: &str) -> SavedConnection {
        SavedConnection {
            id: id.to_owned(),
            name: String::new(),
            host: host.to_owned(),
            port: 22,
            username: "root".to_owned(),
            auth_method: AuthMethod::Password,
            has_password: false,
            has_private_key: false,
            locked: false,
            created_at: 0,
            updated_at: 0,
            password: None,
            private_key: None,
            key_passphrase: None,
            clear_credential: false,
        }
    }

    #[test]
    fn sanitizes_and_rejects_duplicates() {
        let items = sanitize_connections(vec![sample("a", "NAS.LAN")]).unwrap();
        assert_eq!(items[0].connection.host, "nas.lan");
        assert_eq!(items[0].connection.name, "nas.lan");
        assert!(items[0].connection.created_at > 0);

        let duplicate = sanitize_connections(vec![sample("a", "nas.lan"), sample("b", "NAS.LAN")]);
        assert!(duplicate.is_err());
    }

    #[test]
    fn rejects_invalid_target() {
        let mut bad = sample("a", "nas:22");
        bad.port = 22;
        assert!(sanitize_connections(vec![bad]).is_err());
    }

    #[test]
    fn rejects_too_many_entries() {
        let items: Vec<_> = (0..=MAX_CONNECTIONS)
            .map(|i| sample(&format!("id{i}"), &format!("host{i}")))
            .collect();
        assert!(sanitize_connections(items).is_err());
    }

    #[test]
    fn accepts_secret_fields_as_input_but_never_returns_them() {
        let json = r#"[{"id":"a","name":"n","host":"nas.lan","port":22,"username":"root","password":"secret","privateKey":"key-material"}]"#;
        let items: Vec<SavedConnection> = serde_json::from_str(json).unwrap();
        let sanitized = sanitize_connections(items).unwrap();
        let out = serde_json::to_string(&sanitized[0].connection).unwrap();
        assert!(!out.contains("secret"));
        assert!(!out.contains("key-material"));
        match &sanitized[0].credential {
            CredentialAction::Set(Credential::Password { password }) => {
                assert_eq!(password, "secret")
            }
            _ => panic!("expected password credential"),
        }
    }

    #[tokio::test]
    #[cfg(feature = "password-save")]
    async fn persists_encrypted_password_and_reloads() {
        let share = tempfile::tempdir().unwrap();
        let store = ConnectionStore::new(share.path());
        let mut item = sample("a", "nas.lan");
        item.password = Some("hunter2-secret".to_owned());
        let saved = store.replace(1000, "alice", vec![item]).await.unwrap();
        assert!(saved[0].has_password);
        assert_eq!(saved[0].password, None);

        let user_dir = share.path().join("alice");
        let connections_file = std::fs::read_to_string(user_dir.join("connections.json")).unwrap();
        let secrets_file = std::fs::read_to_string(user_dir.join("credentials.json")).unwrap();
        assert!(!connections_file.contains("hunter2-secret"));
        assert!(!secrets_file.contains("hunter2-secret"));
        assert!(!share.path().join("credentials.key").exists());
        assert!(user_dir.join("credentials.key").exists());
        assert!(store.find(1000, "alice", "a").await.is_some());
        assert!(store.find(1001, "bob", "a").await.is_none());
        assert_eq!(
            store.credential(1000, "alice", "a").await,
            Some(Credential::Password {
                password: "hunter2-secret".to_owned()
            })
        );
        assert_eq!(store.credential(1001, "bob", "a").await, None);

        let reloaded = ConnectionStore::new(share.path());
        assert_eq!(reloaded.list(1000, "alice").await, saved);
        assert_eq!(
            reloaded.credential(1000, "alice", "a").await,
            Some(Credential::Password {
                password: "hunter2-secret".to_owned()
            })
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(&user_dir).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            for file in ["connections.json", "credentials.json", "credentials.key"] {
                let mode = std::fs::metadata(user_dir.join(file))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(mode, 0o600);
            }
        }
    }

    #[tokio::test]
    async fn rejects_traversal_usernames_and_keeps_users_isolated() {
        let share = tempfile::tempdir().unwrap();
        let store = ConnectionStore::new(share.path());
        assert!(
            store
                .replace(1000, "../alice", vec![sample("a", "nas.lan")])
                .await
                .is_err()
        );
        assert!(
            store
                .replace(1000, "a/b", vec![sample("a", "nas.lan")])
                .await
                .is_err()
        );
        assert!(store.list(1000, "../alice").await.is_empty());
        assert!(!share.path().parent().unwrap().join("alice").exists());

        let alice = store
            .replace(1000, "alice", vec![sample("a", "nas.lan")])
            .await
            .unwrap();
        let bob = store
            .replace(1001, "bob", vec![sample("b", "other.lan")])
            .await
            .unwrap();
        assert_eq!(store.list(1000, "alice").await, alice);
        assert_eq!(store.list(1001, "bob").await, bob);
        assert!(store.find(1000, "alice", "b").await.is_none());
        assert!(store.find(1001, "bob", "a").await.is_none());
    }

    #[tokio::test]
    #[cfg(feature = "password-save")]
    async fn uses_independent_keys_per_user_directory() {
        let share = tempfile::tempdir().unwrap();
        let store = ConnectionStore::new(share.path());
        let mut first = sample("same-id", "nas.lan");
        first.password = Some("first-password".to_owned());
        store.replace(1000, "alice", vec![first]).await.unwrap();

        let mut second = sample("same-id", "nas.lan");
        second.password = Some("second-password".to_owned());
        store.replace(1001, "bob", vec![second]).await.unwrap();

        let alice_key =
            std::fs::read_to_string(share.path().join("alice").join("credentials.key")).unwrap();
        let bob_key =
            std::fs::read_to_string(share.path().join("bob").join("credentials.key")).unwrap();
        assert_ne!(alice_key, bob_key);
        assert_eq!(
            store.credential(1000, "alice", "same-id").await,
            Some(Credential::Password {
                password: "first-password".to_owned()
            })
        );
        assert_eq!(
            store.credential(1001, "bob", "same-id").await,
            Some(Credential::Password {
                password: "second-password".to_owned()
            })
        );
    }

    #[tokio::test]
    #[cfg(feature = "password-save")]
    async fn persists_encrypted_private_key_and_updates_metadata_without_losing_it() {
        let share = tempfile::tempdir().unwrap();
        let store = ConnectionStore::new(share.path());
        let mut item = sample("a", "nas.lan");
        item.auth_method = AuthMethod::Key;
        item.private_key =
            Some("-----BEGIN PRIVATE KEY-----\nkey-data\n-----END PRIVATE KEY-----".to_owned());
        item.key_passphrase = Some("passphrase".to_owned());
        let saved = store.replace(1000, "alice", vec![item]).await.unwrap();
        assert!(saved[0].has_private_key);
        assert!(!saved[0].has_password);

        // Rename / metadata update with no secret fields keeps the credential.
        let mut renamed = saved[0].clone();
        renamed.name = "new name".to_owned();
        let updated = store.replace(1000, "alice", vec![renamed]).await.unwrap();
        assert_eq!(updated[0].name, "new name");
        assert!(updated[0].has_private_key);
        assert_eq!(
            store.credential(1000, "alice", "a").await,
            Some(Credential::PrivateKey {
                private_key: "-----BEGIN PRIVATE KEY-----\nkey-data\n-----END PRIVATE KEY-----"
                    .to_owned(),
                passphrase: Some("passphrase".to_owned()),
            })
        );

        // Clearing removes the secret.
        let mut cleared = updated[0].clone();
        cleared.clear_credential = true;
        let cleared = store.replace(1000, "alice", vec![cleared]).await.unwrap();
        assert!(!cleared[0].has_private_key);
        assert_eq!(store.credential(1000, "alice", "a").await, None);
    }

    #[tokio::test]
    #[cfg(feature = "password-save")]
    async fn migrates_legacy_global_user_data_into_user_directory() {
        let share = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let conf = tempfile::tempdir().unwrap();
        let old_key = [7u8; 32];
        std::fs::write(conf.path().join("credentials.key"), hex::encode(old_key)).unwrap();

        let mut legacy_conn = sample("legacy-a", "old.lan");
        legacy_conn.auth_method = AuthMethod::Key;
        legacy_conn.has_private_key = true;
        let legacy_connections = serde_json::json!({
            "version": 1,
            "users": { "1000": [legacy_conn] }
        });
        std::fs::write(
            data.path().join("connections.json"),
            serde_json::to_vec(&legacy_connections).unwrap(),
        )
        .unwrap();
        let credential = Credential::PrivateKey {
            private_key: "-----BEGIN PRIVATE KEY-----\nkey-data\n-----END PRIVATE KEY-----"
                .to_owned(),
            passphrase: Some("passphrase".to_owned()),
        };
        let stored =
            ConnectionStore::encrypt_secret(&old_key, 1000, "legacy-a", &credential).unwrap();
        let legacy_secrets = serde_json::json!({
            "version": 1,
            "users": { "1000": { "legacy-a": stored } }
        });
        std::fs::write(
            data.path().join("credentials.json"),
            serde_json::to_vec(&legacy_secrets).unwrap(),
        )
        .unwrap();

        let store = ConnectionStore::with_legacy(share.path(), data.path(), conf.path());
        let list = store.list(1000, "alice").await;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].id, "legacy-a");
        assert!(list[0].has_private_key);
        assert_eq!(
            store.credential(1000, "alice", "legacy-a").await,
            Some(credential.clone())
        );
        assert!(store.list(1001, "bob").await.is_empty());

        let alice_dir = share.path().join("alice");
        let new_key_hex = std::fs::read_to_string(alice_dir.join("credentials.key")).unwrap();
        assert_ne!(new_key_hex.trim(), hex::encode(old_key));
        assert!(alice_dir.join("connections.json").is_file());
        assert!(alice_dir.join("credentials.json").is_file());
        assert!(!data.path().join("connections.json").exists());
        assert!(!data.path().join("credentials.json").exists());
        assert!(!conf.path().join("credentials.key").exists());

        // Later edits are not overwritten by a repeated migration attempt.
        let mut updated = list[0].clone();
        updated.name = "renamed".to_owned();
        let saved = store.replace(1000, "alice", vec![updated]).await.unwrap();
        assert_eq!(saved[0].name, "renamed");
        let reloaded = ConnectionStore::with_legacy(share.path(), data.path(), conf.path());
        let after = reloaded.list(1000, "alice").await;
        assert_eq!(after.len(), 1);
        assert_eq!(after[0].name, "renamed");
        assert_eq!(
            reloaded.credential(1000, "alice", "legacy-a").await,
            Some(credential)
        );
    }

    #[tokio::test]
    #[cfg(feature = "password-save")]
    async fn migrates_legacy_password_with_data_dir_key_fallback() {
        let share = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let conf = tempfile::tempdir().unwrap();
        let old_key = [9u8; 32];
        std::fs::write(data.path().join("credentials.key"), hex::encode(old_key)).unwrap();

        let mut legacy_conn = sample("legacy-pw", "old-pw.lan");
        legacy_conn.auth_method = AuthMethod::Password;
        legacy_conn.has_password = true;
        std::fs::write(
            data.path().join("connections.json"),
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "users": { "1001": [legacy_conn] }
            }))
            .unwrap(),
        )
        .unwrap();
        let credential = Credential::Password {
            password: "legacy-password".to_owned(),
        };
        let stored =
            ConnectionStore::encrypt_secret(&old_key, 1001, "legacy-pw", &credential).unwrap();
        std::fs::write(
            data.path().join("credentials.json"),
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "users": { "1001": { "legacy-pw": stored } }
            }))
            .unwrap(),
        )
        .unwrap();

        let store = ConnectionStore::with_legacy(share.path(), data.path(), conf.path());
        let list = store.list(1001, "bob").await;
        assert_eq!(list.len(), 1);
        assert!(list[0].has_password);
        assert_eq!(
            store.credential(1001, "bob", "legacy-pw").await,
            Some(credential)
        );
        assert!(!data.path().join("connections.json").exists());
        assert!(!data.path().join("credentials.json").exists());
        assert!(!data.path().join("credentials.key").exists());
    }

    #[tokio::test]
    async fn legacy_cleanup_keeps_unmigrated_users_until_their_turn() {
        let share = tempfile::tempdir().unwrap();
        let data = tempfile::tempdir().unwrap();
        let conf = tempfile::tempdir().unwrap();
        let old_key = [3u8; 32];
        std::fs::write(conf.path().join("credentials.key"), hex::encode(old_key)).unwrap();

        let alice_conn = sample("legacy-a", "alice.lan");
        let bob_conn = sample("legacy-b", "bob.lan");
        std::fs::write(
            data.path().join("connections.json"),
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "users": { "1000": [alice_conn], "1001": [bob_conn] }
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::write(
            data.path().join("credentials.json"),
            serde_json::to_vec(&serde_json::json!({
                "version": 1,
                "users": { "1000": {}, "1001": {} }
            }))
            .unwrap(),
        )
        .unwrap();

        let store = ConnectionStore::with_legacy(share.path(), data.path(), conf.path());
        assert_eq!(store.list(1000, "alice").await.len(), 1);

        let remaining: serde_json::Value =
            serde_json::from_slice(&std::fs::read(data.path().join("connections.json")).unwrap())
                .unwrap();
        assert!(remaining["users"].get("1000").is_none());
        assert!(remaining["users"].get("1001").is_some());
        let remaining_secrets: serde_json::Value =
            serde_json::from_slice(&std::fs::read(data.path().join("credentials.json")).unwrap())
                .unwrap();
        assert!(remaining_secrets["users"].get("1000").is_none());
        assert!(remaining_secrets["users"].get("1001").is_some());
        assert!(conf.path().join("credentials.key").is_file());

        assert_eq!(store.list(1001, "bob").await.len(), 1);
        assert!(!data.path().join("connections.json").exists());
        assert!(!data.path().join("credentials.json").exists());
        assert!(!conf.path().join("credentials.key").exists());
    }

    #[tokio::test]
    #[cfg(feature = "password-save")]
    async fn switching_auth_method_drops_incompatible_credential() {
        let share = tempfile::tempdir().unwrap();
        let store = ConnectionStore::new(share.path());
        let mut item = sample("a", "nas.lan");
        item.password = Some("secret".to_owned());
        let saved = store.replace(1000, "alice", vec![item]).await.unwrap();
        assert!(saved[0].has_password);

        let mut changed = saved[0].clone();
        changed.auth_method = AuthMethod::Key;
        let saved = store.replace(1000, "alice", vec![changed]).await.unwrap();
        assert!(!saved[0].has_password);
        assert!(!saved[0].has_private_key);
        assert_eq!(store.credential(1000, "alice", "a").await, None);
    }

    #[tokio::test]
    async fn persists_per_user_and_reloads() {
        let share = tempfile::tempdir().unwrap();
        let store = ConnectionStore::new(share.path());
        let saved = store
            .replace(1000, "alice", vec![sample("a", "nas.lan")])
            .await
            .unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(store.list(1000, "alice").await.len(), 1);
        assert!(store.list(1001, "bob").await.is_empty());

        let reloaded = ConnectionStore::new(share.path());
        assert_eq!(reloaded.list(1000, "alice").await, saved);
    }

    #[tokio::test]
    #[cfg(not(feature = "password-save"))]
    async fn keeps_credentials_in_memory_without_persisting_them() {
        let share = tempfile::tempdir().unwrap();
        let store = ConnectionStore::new(share.path());

        let mut password_item = sample("password", "nas.lan");
        password_item.password = Some("memory-password".to_owned());
        let saved = store
            .replace(1000, "alice", vec![password_item])
            .await
            .unwrap();
        assert!(saved[0].has_password);
        assert!(!saved[0].has_private_key);
        assert_eq!(
            store.credential(1000, "alice", "password").await,
            Some(Credential::Password {
                password: "memory-password".to_owned(),
            })
        );
        let alice_dir = share.path().join("alice");
        let connections_file = std::fs::read_to_string(alice_dir.join("connections.json")).unwrap();
        assert!(!connections_file.contains("memory-password"));
        assert!(!alice_dir.join("credentials.json").exists());
        assert!(!alice_dir.join("credentials.key").exists());

        let mut key_item = sample("key", "nas2.lan");
        key_item.auth_method = AuthMethod::Key;
        key_item.private_key =
            Some("-----BEGIN PRIVATE KEY-----\nkey-data\n-----END PRIVATE KEY-----".to_owned());
        key_item.key_passphrase = Some("passphrase".to_owned());
        let saved = store.replace(1001, "bob", vec![key_item]).await.unwrap();
        assert_eq!(saved[0].auth_method, AuthMethod::Key);
        assert!(saved[0].has_private_key);
        assert!(!saved[0].has_password);
        let expected = Credential::PrivateKey {
            private_key: "-----BEGIN PRIVATE KEY-----\nkey-data\n-----END PRIVATE KEY-----"
                .to_owned(),
            passphrase: Some("passphrase".to_owned()),
        };
        assert_eq!(
            store.credential(1001, "bob", "key").await,
            Some(expected.clone())
        );

        let bob_dir = share.path().join("bob");
        let connections_file = std::fs::read_to_string(bob_dir.join("connections.json")).unwrap();
        assert!(!connections_file.contains("key-data"));
        assert!(!connections_file.contains("passphrase"));
        assert!(!bob_dir.join("credentials.json").exists());
        assert!(!bob_dir.join("credentials.key").exists());

        // Metadata updates keep the in-memory credentials.
        let mut renamed = saved[0].clone();
        renamed.name = "new name".to_owned();
        let updated = store.replace(1001, "bob", vec![renamed]).await.unwrap();
        assert_eq!(updated[0].name, "new name");
        assert!(updated[0].has_private_key);
        assert_eq!(store.credential(1001, "bob", "key").await, Some(expected));
        let mut renamed_password = store.find(1000, "alice", "password").await.unwrap();
        renamed_password.name = "new password name".to_owned();
        let updated_password = store
            .replace(1000, "alice", vec![renamed_password])
            .await
            .unwrap();
        assert_eq!(updated_password[0].name, "new password name");
        assert!(updated_password[0].has_password);
        assert_eq!(
            store.credential(1000, "alice", "password").await,
            Some(Credential::Password {
                password: "memory-password".to_owned(),
            })
        );

        // A new process loses the in-memory credentials but keeps metadata.
        let reloaded = ConnectionStore::new(share.path());
        let list = reloaded.list(1001, "bob").await;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].auth_method, AuthMethod::Key);
        assert!(!list[0].has_private_key);
        assert_eq!(reloaded.credential(1001, "bob", "key").await, None);
        let list = reloaded.list(1000, "alice").await;
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].auth_method, AuthMethod::Password);
        assert!(!list[0].has_password);
        assert_eq!(reloaded.credential(1000, "alice", "password").await, None);

        let mut cleared = updated[0].clone();
        cleared.clear_credential = true;
        let cleared = store.replace(1001, "bob", vec![cleared]).await.unwrap();
        assert!(!cleared[0].has_private_key);
        assert_eq!(store.credential(1001, "bob", "key").await, None);
        let mut cleared_password = updated_password[0].clone();
        cleared_password.clear_credential = true;
        let cleared_password = store
            .replace(1000, "alice", vec![cleared_password])
            .await
            .unwrap();
        assert!(!cleared_password[0].has_password);
        assert_eq!(store.credential(1000, "alice", "password").await, None);
    }

    #[tokio::test]
    #[cfg(not(feature = "password-save"))]
    async fn clears_stale_credential_files_on_load() {
        let share = tempfile::tempdir().unwrap();
        let user_dir = share.path().join("alice");
        std::fs::create_dir_all(&user_dir).unwrap();
        std::fs::write(user_dir.join("credentials.json"), b"{}").unwrap();
        std::fs::write(user_dir.join("credentials.key"), b"stale").unwrap();

        let store = ConnectionStore::new(share.path());
        assert!(store.list(1000, "alice").await.is_empty());
        assert!(!user_dir.join("credentials.json").exists());
        assert!(!user_dir.join("credentials.key").exists());
    }
}
