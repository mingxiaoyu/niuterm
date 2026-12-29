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

/// Build-time switch for saving SSH passwords. Private keys and passphrases
/// remain savable when this is disabled; one-time session passwords still work.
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
    users: HashMap<String, Vec<SavedConnection>>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
struct SecretsFile {
    #[serde(default = "default_version")]
    version: u32,
    #[serde(default)]
    users: HashMap<String, HashMap<String, StoredSecret>>,
}

#[derive(Default)]
struct StoreState {
    users: HashMap<String, Vec<SavedConnection>>,
    secrets: HashMap<String, HashMap<String, StoredSecret>>,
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
                AuthMethod::Password => {
                    if !PASSWORD_SAVE_ENABLED {
                        // Never persist (or keep) password credentials in this build.
                        CredentialAction::Clear
                    } else {
                        match raw.password.as_deref() {
                            Some(password) if !password.is_empty() => {
                                CredentialAction::Set(Credential::Password {
                                    password: password.to_owned(),
                                })
                            }
                            _ => CredentialAction::Keep,
                        }
                    }
                }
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

pub struct ConnectionStore {
    path: PathBuf,
    secrets_path: PathBuf,
    key_path: PathBuf,
    key: Option<[u8; 32]>,
    state: Mutex<StoreState>,
}

impl ConnectionStore {
    pub fn new(data_dir: &Path, config_dir: &Path) -> Self {
        let path = data_dir.join("connections.json");
        let secrets_path = data_dir.join("credentials.json");
        let key_path = config_dir.join("credentials.key");
        let legacy_key_path = data_dir.join("credentials.key");
        let key = Self::load_or_create_key(&key_path, Some(&legacy_key_path));

        let mut users = match Self::load_json::<StoreFile>(&path) {
            Ok(Some(file)) => file.users,
            Ok(None) => HashMap::new(),
            Err(err) => {
                warn!(%err, path = %path.display(), "failed to load saved connections");
                HashMap::new()
            }
        };
        for items in users.values_mut() {
            for item in items {
                item.password = None;
                item.private_key = None;
                item.key_passphrase = None;
                item.clear_credential = false;
                item.has_password = false;
                item.has_private_key = false;
            }
        }
        let mut secrets = match Self::load_json::<SecretsFile>(&secrets_path) {
            Ok(Some(file)) => file.users,
            Ok(None) => HashMap::new(),
            Err(err) => {
                warn!(%err, path = %secrets_path.display(), "failed to load saved credentials");
                HashMap::new()
            }
        };
        for (uid, items) in &mut users {
            let Some(user_secrets) = secrets.get(uid) else {
                continue;
            };
            for item in items.iter_mut() {
                if let Some(secret) = user_secrets.get(&item.id) {
                    match secret.kind {
                        SecretKind::Password => item.has_password = true,
                        SecretKind::PrivateKey => item.has_private_key = true,
                    }
                }
            }
        }
        for user_secrets in secrets.values_mut() {
            user_secrets
                .retain(|_, secret| !secret.ciphertext.is_empty() && !secret.nonce.is_empty());
            if !PASSWORD_SAVE_ENABLED {
                // Drop password credentials persisted by a password-saving build.
                user_secrets.retain(|_, secret| matches!(secret.kind, SecretKind::PrivateKey));
            }
        }
        if !PASSWORD_SAVE_ENABLED {
            for items in users.values_mut() {
                for item in items {
                    item.has_password = false;
                }
            }
        }

        Self {
            path,
            secrets_path,
            key_path,
            key,
            state: Mutex::new(StoreState { users, secrets }),
        }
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

    fn load_or_create_key(path: &Path, legacy_path: Option<&Path>) -> Option<[u8; 32]> {
        if path.exists() {
            return Self::load_key(path);
        }
        if let Some(legacy) = legacy_path.filter(|legacy| legacy.exists()) {
            if let Some(key) = Self::load_key(legacy) {
                if let Err(err) = Self::write_key(path, &key) {
                    warn!(%err, path = %path.display(), "failed to migrate credential key");
                    return Some(key);
                }
                if let Err(err) = std::fs::remove_file(legacy) {
                    warn!(%err, path = %legacy.display(), "failed to remove old credential key");
                }
                return Some(key);
            }
            warn!(path = %legacy.display(), "legacy credential key is invalid");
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
        let tmp = path.with_extension("json.tmp");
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
        &self,
        uid: u32,
        connection_id: &str,
        credential: &Credential,
    ) -> Result<StoredSecret, String> {
        let key = self
            .key
            .as_ref()
            .ok_or_else(|| "凭据存储密钥不可用".to_owned())?;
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
        &self,
        uid: u32,
        connection_id: &str,
        secret: &StoredSecret,
    ) -> Result<Credential, String> {
        let key = self
            .key
            .as_ref()
            .ok_or_else(|| "凭据存储密钥不可用".to_owned())?;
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

    pub async fn list(&self, uid: u32) -> Vec<SavedConnection> {
        let guard = self.state.lock().await;
        guard
            .users
            .get(&uid.to_string())
            .cloned()
            .unwrap_or_default()
    }

    pub async fn find(&self, uid: u32, id: &str) -> Option<SavedConnection> {
        let guard = self.state.lock().await;
        guard
            .users
            .get(&uid.to_string())
            .and_then(|items| items.iter().find(|item| item.id == id).cloned())
    }

    pub async fn credential(&self, uid: u32, id: &str) -> Option<Credential> {
        let stored = {
            let guard = self.state.lock().await;
            guard
                .secrets
                .get(&uid.to_string())
                .and_then(|items| items.get(id).cloned())
        }?;
        match self.decrypt_secret(uid, id, &stored) {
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
        items: Vec<SavedConnection>,
    ) -> Result<Vec<SavedConnection>, String> {
        let sanitized = sanitize_connections(items)?;
        let uid_key = uid.to_string();
        let mut guard = self.state.lock().await;
        let old_user_secrets = guard.secrets.get(&uid_key).cloned().unwrap_or_default();
        let mut next_meta = Vec::with_capacity(sanitized.len());
        let mut next_user_secrets = HashMap::new();

        for item in sanitized {
            let mut connection = item.connection;
            let stored = match item.credential {
                CredentialAction::Clear => None,
                CredentialAction::Set(credential) => {
                    Some(self.encrypt_secret(uid, &connection.id, &credential)?)
                }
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

        let mut next_secrets_map = guard.secrets.clone();
        if next_user_secrets.is_empty() {
            next_secrets_map.remove(&uid_key);
        } else {
            next_secrets_map.insert(uid_key.clone(), next_user_secrets);
        }
        let secrets_file = SecretsFile {
            version: 1,
            users: next_secrets_map.clone(),
        };
        if let Err(err) = Self::write_atomic(&self.secrets_path, &secrets_file).await {
            return Err(format!("保存凭据失败: {err}"));
        }

        let mut next_users = guard.users.clone();
        next_users.insert(uid_key, next_meta.clone());
        let file = StoreFile {
            version: 1,
            users: next_users.clone(),
        };
        if let Err(err) = Self::write_atomic(&self.path, &file).await {
            let old_file = SecretsFile {
                version: 1,
                users: guard.secrets.clone(),
            };
            if let Err(rollback) = Self::write_atomic(&self.secrets_path, &old_file).await {
                warn!(%rollback, "failed to roll back credentials file");
            }
            return Err(format!("保存连接失败: {err}"));
        }

        guard.users = next_users;
        guard.secrets = next_secrets_map;
        Ok(next_meta)
    }

    // Keep fields referenced on all platforms (used on Unix by tests/builds).
    #[allow(dead_code)]
    fn key_path(&self) -> &Path {
        &self.key_path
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
    #[cfg(feature = "password-save")]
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
        let dir = tempfile::tempdir().unwrap();
        let conf = tempfile::tempdir().unwrap();
        let store = ConnectionStore::new(dir.path(), conf.path());
        let mut item = sample("a", "nas.lan");
        item.password = Some("hunter2-secret".to_owned());
        let saved = store.replace(1000, vec![item]).await.unwrap();
        assert!(saved[0].has_password);
        assert_eq!(saved[0].password, None);

        let connections_file =
            std::fs::read_to_string(dir.path().join("connections.json")).unwrap();
        let secrets_file = std::fs::read_to_string(dir.path().join("credentials.json")).unwrap();
        assert!(!connections_file.contains("hunter2-secret"));
        assert!(!secrets_file.contains("hunter2-secret"));
        assert!(!dir.path().join("credentials.key").exists());
        assert!(conf.path().join("credentials.key").exists());
        assert!(store.find(1000, "a").await.is_some());
        assert!(store.find(1001, "a").await.is_none());
        assert_eq!(
            store.credential(1000, "a").await,
            Some(Credential::Password {
                password: "hunter2-secret".to_owned()
            })
        );
        assert_eq!(store.credential(1001, "a").await, None);

        let reloaded = ConnectionStore::new(dir.path(), conf.path());
        assert_eq!(reloaded.list(1000).await, saved);
        assert_eq!(
            reloaded.credential(1000, "a").await,
            Some(Credential::Password {
                password: "hunter2-secret".to_owned()
            })
        );

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            for (root, file) in [
                (dir.path(), "connections.json"),
                (dir.path(), "credentials.json"),
                (conf.path(), "credentials.key"),
            ] {
                let mode = std::fs::metadata(root.join(file))
                    .unwrap()
                    .permissions()
                    .mode()
                    & 0o777;
                assert_eq!(mode, 0o600);
            }
        }
    }

    #[tokio::test]
    #[cfg(feature = "password-save")]
    async fn migrates_legacy_data_dir_key_to_config_dir() {
        let data = tempfile::tempdir().unwrap();
        let conf = tempfile::tempdir().unwrap();
        let store = ConnectionStore::new(data.path(), conf.path());
        let mut item = sample("a", "nas.lan");
        item.password = Some("legacy-secret".to_owned());
        store.replace(1000, vec![item]).await.unwrap();
        let key_path = conf.path().join("credentials.key");
        let key_content = std::fs::read_to_string(&key_path).unwrap();
        let legacy_key_path = data.path().join("credentials.key");
        std::fs::rename(&key_path, &legacy_key_path).unwrap();

        let migrated = ConnectionStore::new(data.path(), conf.path());
        assert!(key_path.exists());
        assert!(!legacy_key_path.exists());
        assert_eq!(std::fs::read_to_string(&key_path).unwrap(), key_content);
        assert_eq!(
            migrated.credential(1000, "a").await,
            Some(Credential::Password {
                password: "legacy-secret".to_owned()
            })
        );
    }

    #[tokio::test]
    async fn persists_encrypted_private_key_and_updates_metadata_without_losing_it() {
        let dir = tempfile::tempdir().unwrap();
        let conf = tempfile::tempdir().unwrap();
        let store = ConnectionStore::new(dir.path(), conf.path());
        let mut item = sample("a", "nas.lan");
        item.auth_method = AuthMethod::Key;
        item.private_key =
            Some("-----BEGIN PRIVATE KEY-----\nkey-data\n-----END PRIVATE KEY-----".to_owned());
        item.key_passphrase = Some("passphrase".to_owned());
        let saved = store.replace(1000, vec![item]).await.unwrap();
        assert!(saved[0].has_private_key);
        assert!(!saved[0].has_password);

        // Rename / metadata update with no secret fields keeps the credential.
        let mut renamed = saved[0].clone();
        renamed.name = "new name".to_owned();
        let updated = store.replace(1000, vec![renamed]).await.unwrap();
        assert_eq!(updated[0].name, "new name");
        assert!(updated[0].has_private_key);
        assert_eq!(
            store.credential(1000, "a").await,
            Some(Credential::PrivateKey {
                private_key: "-----BEGIN PRIVATE KEY-----\nkey-data\n-----END PRIVATE KEY-----"
                    .to_owned(),
                passphrase: Some("passphrase".to_owned()),
            })
        );

        // Clearing removes the secret.
        let mut cleared = updated[0].clone();
        cleared.clear_credential = true;
        let cleared = store.replace(1000, vec![cleared]).await.unwrap();
        assert!(!cleared[0].has_private_key);
        assert_eq!(store.credential(1000, "a").await, None);
    }

    #[tokio::test]
    #[cfg(feature = "password-save")]
    async fn switching_auth_method_drops_incompatible_credential() {
        let dir = tempfile::tempdir().unwrap();
        let conf = tempfile::tempdir().unwrap();
        let store = ConnectionStore::new(dir.path(), conf.path());
        let mut item = sample("a", "nas.lan");
        item.password = Some("secret".to_owned());
        let saved = store.replace(1000, vec![item]).await.unwrap();
        assert!(saved[0].has_password);

        let mut changed = saved[0].clone();
        changed.auth_method = AuthMethod::Key;
        let saved = store.replace(1000, vec![changed]).await.unwrap();
        assert!(!saved[0].has_password);
        assert!(!saved[0].has_private_key);
        assert_eq!(store.credential(1000, "a").await, None);
    }

    #[tokio::test]
    async fn persists_per_user_and_reloads() {
        let dir = tempfile::tempdir().unwrap();
        let conf = tempfile::tempdir().unwrap();
        let store = ConnectionStore::new(dir.path(), conf.path());
        let saved = store
            .replace(1000, vec![sample("a", "nas.lan")])
            .await
            .unwrap();
        assert_eq!(saved.len(), 1);
        assert_eq!(store.list(1000).await.len(), 1);
        assert!(store.list(1001).await.is_empty());

        let reloaded = ConnectionStore::new(dir.path(), conf.path());
        assert_eq!(reloaded.list(1000).await, saved);
    }

    #[tokio::test]
    #[cfg(feature = "password-save")]
    async fn isolates_same_connection_id_between_users() {
        let dir = tempfile::tempdir().unwrap();
        let conf = tempfile::tempdir().unwrap();
        let store = ConnectionStore::new(dir.path(), conf.path());

        let mut first = sample("same-id", "nas.lan");
        first.password = Some("first-password".to_owned());
        store.replace(1000, vec![first]).await.unwrap();

        let mut second = sample("same-id", "nas.lan");
        second.password = Some("second-password".to_owned());
        store.replace(1001, vec![second]).await.unwrap();

        assert_eq!(
            store.credential(1000, "same-id").await,
            Some(Credential::Password {
                password: "first-password".to_owned()
            })
        );
        assert_eq!(
            store.credential(1001, "same-id").await,
            Some(Credential::Password {
                password: "second-password".to_owned()
            })
        );
    }

    #[tokio::test]
    #[cfg(not(feature = "password-save"))]
    async fn disables_password_saving_but_keeps_private_key_saving() {
        let dir = tempfile::tempdir().unwrap();
        let conf = tempfile::tempdir().unwrap();
        let store = ConnectionStore::new(dir.path(), conf.path());

        let mut password_item = sample("password", "nas.lan");
        password_item.password = Some("never-save-me".to_owned());
        let saved = store.replace(1000, vec![password_item]).await.unwrap();
        assert!(!saved[0].has_password);
        assert_eq!(store.credential(1000, "password").await, None);
        let secrets_file = std::fs::read_to_string(dir.path().join("credentials.json")).unwrap();
        assert!(!secrets_file.contains("never-save-me"));

        let mut key_item = sample("key", "nas2.lan");
        key_item.auth_method = AuthMethod::Key;
        key_item.private_key =
            Some("-----BEGIN PRIVATE KEY-----\nkey-data\n-----END PRIVATE KEY-----".to_owned());
        let saved = store.replace(1001, vec![key_item]).await.unwrap();
        assert!(saved[0].has_private_key);
        assert_eq!(
            store.credential(1001, "key").await,
            Some(Credential::PrivateKey {
                private_key: "-----BEGIN PRIVATE KEY-----\nkey-data\n-----END PRIVATE KEY-----"
                    .to_owned(),
                passphrase: None,
            })
        );
    }
}
