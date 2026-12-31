//! Unix Socket HTTP/1.1 gateway: static UI hosting, auth middleware and
//! WebSocket <-> russh PTY session bridge.

use std::collections::HashMap;
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

#[cfg(unix)]
use crate::auth::verify_request;
use axum::Router;
use axum::extract::{
    Extension, Json, State, WebSocketUpgrade,
    ws::{Message, WebSocket},
};
#[cfg(unix)]
use axum::http::HeaderMap;
#[cfg(unix)]
use axum::http::Request;
use axum::http::{StatusCode, Uri, header};
use axum::middleware::{self, Next};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, post};
use futures_util::stream::{SplitSink, SplitStream};
use futures_util::{SinkExt, StreamExt};
#[cfg(unix)]
use hyper::body::Incoming;
#[cfg(unix)]
use hyper::server::conn::http1;
#[cfg(unix)]
use hyper::service::service_fn;
#[cfg(unix)]
use hyper_util::rt::TokioIo;
use russh::ChannelMsg;
use serde::{Deserialize, Serialize};
use tokio::sync::{Mutex, oneshot};
use tokio::time;
#[cfg(unix)]
use tower::Service;
#[cfg(unix)]
use tracing::warn;

use crate::auth::AuthenticatedUser;
#[cfg(unix)]
use crate::auth::PeerCred;
use crate::config::Config;
use crate::diag::{DiagEvent, EventLog};
use crate::protocol::{self, AuthMethod, ClientMessage, ServerMessage, TokenBucket, limits};
use crate::session::SessionManager;
use crate::ssh::{self, AttachedSession, PromptBridge, SshError, UserKnownHosts};
use crate::store::{ConnectionStore, Credential, PASSWORD_SAVE_ENABLED, SavedConnection};

#[cfg_attr(not(unix), allow(dead_code))]
const PAGE_HEADER: &str = "x-niuterm-page";
const WS_TOKEN_TTL: Duration = Duration::from_secs(300);
const MAX_WS_TOKENS: usize = 512;

#[cfg_attr(not(unix), allow(dead_code))]
struct WsToken {
    uid: u32,
    expires: Instant,
}

pub struct AppState {
    pub cfg: Arc<Config>,
    pub sessions: Arc<SessionManager>,
    pub events: Arc<EventLog>,
    pub known_hosts: UserKnownHosts,
    pub connections: ConnectionStore,
    ws_tokens: Mutex<HashMap<String, WsToken>>,
}

impl AppState {
    pub fn new(cfg: Arc<Config>) -> Self {
        let users_dir = cfg.data_dir.join("users");
        let known_hosts = UserKnownHosts::with_legacy(&users_dir, cfg.data_dir.join("known_hosts"));
        let connections = ConnectionStore::with_legacy(&users_dir, &cfg.data_dir, &cfg.config_dir);
        Self {
            cfg,
            sessions: Arc::new(SessionManager::new()),
            events: Arc::new(EventLog::new()),
            known_hosts,
            connections,
            ws_tokens: Mutex::new(HashMap::new()),
        }
    }

    /// Mint a short-lived, single-use token that lets the page open a
    /// WebSocket even when the fnOS gateway rewrites Host/Origin headers.
    async fn issue_ws_token(&self, uid: u32) -> Option<String> {
        let mut bytes = [0u8; 32];
        getrandom::fill(&mut bytes).ok()?;
        let token = hex::encode(bytes);
        let now = Instant::now();
        let mut tokens = self.ws_tokens.lock().await;
        tokens.retain(|_, entry| entry.expires > now);
        if tokens.len() >= MAX_WS_TOKENS
            && let Some(oldest) = tokens
                .iter()
                .min_by_key(|(_, entry)| entry.expires)
                .map(|(key, _)| key.clone())
        {
            tokens.remove(&oldest);
        }
        tokens.insert(
            token.clone(),
            WsToken {
                uid,
                expires: now + WS_TOKEN_TTL,
            },
        );
        Some(token)
    }

    #[cfg_attr(not(unix), allow(dead_code))]
    async fn take_ws_token(&self, token: &str) -> Option<u32> {
        let now = Instant::now();
        let mut tokens = self.ws_tokens.lock().await;
        match tokens.remove(token) {
            Some(entry) if entry.expires > now => Some(entry.uid),
            _ => None,
        }
    }

    /// Check a token without consuming it.
    #[cfg_attr(not(unix), allow(dead_code))]
    async fn peek_ws_token(&self, token: &str) -> Option<u32> {
        let tokens = self.ws_tokens.lock().await;
        tokens
            .get(token)
            .filter(|entry| entry.expires > Instant::now())
            .map(|entry| entry.uid)
    }

    fn record(&self, uid: u32, session_id: Option<String>, reason: impl Into<String>) {
        self.events.push(DiagEvent {
            uid: Some(uid),
            session_id,
            reason: reason.into(),
        });
    }
}

/// Build the axum router. Static files come from the installed `ui/` directory
/// and are served over the Unix Socket through the fnOS gateway.
pub fn router(cfg: Arc<Config>) -> Router {
    let state = Arc::new(AppState::new(cfg));
    let app = Router::new()
        .route("/api/health", get(health))
        .route("/api/session", get(session_confirm).post(session_confirm))
        .route(
            "/api/connections",
            get(get_connections).put(put_connections),
        )
        .route("/api/host-keys/forget", post(forget_host_key))
        .route("/ws", get(ws_handler))
        .fallback(serve_ui)
        .with_state(state.clone());

    #[cfg(unix)]
    {
        app.layer(middleware::from_fn_with_state(state, auth_middleware))
    }
    #[cfg(not(unix))]
    {
        app.layer(middleware::from_fn_with_state(state, noop_auth_middleware))
    }
}

async fn health() -> impl IntoResponse {
    (StatusCode::OK, "ok")
}

fn json_no_store<T: Serialize>(value: T) -> Response {
    ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response()
}

async fn session_confirm(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<AuthenticatedUser>,
) -> Response {
    match state.issue_ws_token(user.uid).await {
        Some(token) => json_no_store(serde_json::json!({ "token": token })),
        None => (
            StatusCode::INTERNAL_SERVER_ERROR,
            [(header::CACHE_CONTROL, "no-store")],
            "failed to issue session token",
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct ConnectionsPayload {
    connections: Vec<SavedConnection>,
}

#[derive(Serialize)]
struct ConnectionsResponse {
    connections: Vec<SavedConnection>,
}

async fn get_connections(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<AuthenticatedUser>,
) -> Response {
    let connections = state.connections.list(user.uid, &user.username).await;
    json_no_store(ConnectionsResponse { connections })
}

async fn put_connections(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<AuthenticatedUser>,
    Json(payload): Json<ConnectionsPayload>,
) -> Response {
    match state
        .connections
        .replace(user.uid, &user.username, payload.connections)
        .await
    {
        Ok(connections) => json_no_store(ConnectionsResponse { connections }),
        Err(err) => (
            StatusCode::BAD_REQUEST,
            [(header::CACHE_CONTROL, "no-store")],
            err,
        )
            .into_response(),
    }
}

#[derive(Deserialize)]
struct ForgetHostKeyPayload {
    host: String,
    port: u32,
}

#[derive(Serialize)]
struct ForgetHostKeyResponse {
    target: String,
    cleared: bool,
}

fn bad_request(message: impl Into<String>) -> Response {
    (
        StatusCode::BAD_REQUEST,
        [(header::CACHE_CONTROL, "no-store")],
        message.into(),
    )
        .into_response()
}

async fn forget_host_key(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<AuthenticatedUser>,
    Json(payload): Json<ForgetHostKeyPayload>,
) -> Response {
    let Ok(port) = u16::try_from(payload.port) else {
        return bad_request("invalid port");
    };
    let (host, port, _) = match protocol::validate_target(&payload.host, port, "validate") {
        Ok(target) => target,
        Err(err) => return bad_request(err.to_string()),
    };
    let target = format!("{host}:{port}");
    let known_hosts = match state
        .known_hosts
        .for_user_migrating(&user.username, user.is_admin)
    {
        Ok(known_hosts) => known_hosts,
        Err(err) => return bad_request(err),
    };
    match known_hosts.forget(&target) {
        Ok(cleared) => {
            if cleared {
                state.record(user.uid, None, format!("host key cleared for {target}"));
            }
            json_no_store(ForgetHostKeyResponse { target, cleared })
        }
        Err(err) => (
            StatusCode::INTERNAL_SERVER_ERROR,
            [(header::CACHE_CONTROL, "no-store")],
            format!("known_hosts storage error: {err}"),
        )
            .into_response(),
    }
}

/// Strip the gateway prefix (e.g. `/app/niuterm`) from the request URI when
/// present. Requests that arrive without the prefix are left unchanged.
///
/// This MUST run before axum route matching (see `serve_connection`), otherwise
/// prefixed API/WS requests fall through to the SPA fallback as HTML.
#[cfg_attr(not(unix), allow(dead_code))]
fn strip_base_path<B>(req: &mut axum::http::Request<B>, base: &str) {
    let base = base.trim_end_matches('/');
    if base.is_empty() || !base.starts_with('/') {
        return;
    }
    let path = req.uri().path();
    let stripped = if path == base {
        Some("/".to_owned())
    } else {
        path.strip_prefix(base)
            .and_then(|rest| rest.strip_prefix('/'))
            .map(|rest| format!("/{rest}"))
    };
    if let Some(new_path) = stripped {
        let target = match req.uri().query() {
            Some(query) => format!("{new_path}?{query}"),
            None => new_path,
        };
        if let Ok(uri) = target.parse::<Uri>() {
            *req.uri_mut() = uri;
        }
    }
}

#[cfg(unix)]
async fn auth_middleware(
    State(state): State<Arc<AppState>>,
    Extension(cred): Extension<PeerCred>,
    req: axum::extract::Request,
    next: Next,
) -> Response {
    let headers = req.headers().clone();
    let is_websocket = header_str(&headers, header::UPGRADE.as_str())
        .is_some_and(|v| v.eq_ignore_ascii_case("websocket"));
    let page_request = !is_websocket && header_str(&headers, PAGE_HEADER) == Some("1");
    // Token issuance is only useful to the authenticated gateway user: the
    // response is not readable cross-origin and the WebSocket still requires
    // the single-use token. Accept it even when the gateway strips custom
    // headers and rewrites Host/Origin.
    let session_request = !is_websocket && req.uri().path() == "/api/session";
    let fetch_site = header_str(&headers, "sec-fetch-site").unwrap_or("");
    let fetch_blocked = fetch_site.eq_ignore_ascii_case("cross-site")
        || fetch_site.eq_ignore_ascii_case("same-site");
    let ws_token = if is_websocket && !fetch_blocked {
        query_param(req.uri().query(), "token").map(str::to_owned)
    } else {
        None
    };
    let ws_token_uid = match ws_token.as_deref() {
        Some(token) => state.peek_ws_token(token).await,
        None => None,
    };
    // WebSocket upgrades are authenticated solely by the single-use token minted
    // by `/api/session` (issued only after a fully authenticated same-origin
    // request). The fnOS gateway rewrites Host/Origin, so no Origin comparison
    // can prove same-origin at upgrade time; a missing/invalid token is rejected
    // here (fail-closed) rather than trusting any domain allowlist.
    if is_websocket && ws_token_uid.is_none() {
        warn!(uid = cred.uid, path = %req.uri().path(), "ws upgrade without valid token");
        state.record(cred.uid, None, "auth rejected: ws missing or invalid token");
        return (StatusCode::FORBIDDEN, "forbidden: missing session token").into_response();
    }
    let skip_origin = !fetch_blocked && (page_request || session_request || ws_token_uid.is_some());
    let result = verify_request(
        &cred,
        &state.cfg,
        header_str(&headers, "x-trim-userid"),
        header_str(&headers, "x-trim-isadmin"),
        header_str(&headers, "x-trim-username"),
        header_str(&headers, header::ORIGIN.as_str()),
        header_str(&headers, header::HOST.as_str()),
        header_str(&headers, "sec-fetch-site"),
        skip_origin,
    );
    match result {
        Ok(user) => {
            if let Some(token) = ws_token.as_deref()
                && ws_token_uid.is_some()
                && state.take_ws_token(token).await != Some(user.uid)
            {
                warn!(uid = user.uid, "ws token user mismatch or already used");
                state.record(user.uid, None, "auth rejected: ws token mismatch or reused");
                return (
                    StatusCode::FORBIDDEN,
                    "forbidden: session token user mismatch",
                )
                    .into_response();
            }
            let mut req = req;
            req.extensions_mut().insert(user);
            next.run(req).await
        }
        Err(err) => {
            warn!(
                uid = cred.uid,
                %err,
                origin = header_str(&headers, header::ORIGIN.as_str()).unwrap_or(""),
                host = header_str(&headers, header::HOST.as_str()).unwrap_or(""),
                sec_fetch_site = header_str(&headers, "sec-fetch-site").unwrap_or(""),
                is_websocket,
                path = %req.uri().path(),
                "auth rejected"
            );
            state.record(cred.uid, None, format!("auth rejected: {err}"));
            (StatusCode::FORBIDDEN, format!("forbidden: {err}")).into_response()
        }
    }
}

/// Used only to keep the router type-checking on non-Unix development hosts.
#[cfg(not(unix))]
async fn noop_auth_middleware(
    State(state): State<Arc<AppState>>,
    mut req: axum::extract::Request,
    next: Next,
) -> Response {
    state.record(0, None, "non-unix dev request");
    req.extensions_mut().insert(AuthenticatedUser {
        uid: 0,
        username: "local".to_owned(),
        is_admin: true,
    });
    next.run(req).await
}

#[cfg(unix)]
fn header_str<'a>(headers: &'a HeaderMap, name: &str) -> Option<&'a str> {
    headers.get(name).and_then(|v| v.to_str().ok())
}

/// Extract a raw query parameter value (tokens are hex, so no decoding needed).
#[cfg_attr(not(unix), allow(dead_code))]
fn query_param<'a>(query: Option<&'a str>, name: &str) -> Option<&'a str> {
    let query = query?;
    for pair in query.split('&') {
        let (key, value) = pair.split_once('=').unwrap_or((pair, ""));
        if key == name && !value.is_empty() {
            return Some(value);
        }
    }
    None
}

fn mime_for(path: &Path) -> &'static str {
    match path.extension().and_then(|ext| ext.to_str()) {
        Some("html") => "text/html; charset=utf-8",
        Some("js") | Some("mjs") => "application/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json") => "application/json; charset=utf-8",
        Some("svg") => "image/svg+xml",
        Some("png") => "image/png",
        Some("ico") => "image/x-icon",
        Some("woff2") => "font/woff2",
        Some("wasm") => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// Resolve a request path inside `ui_dir`, rejecting traversal attempts.
fn resolve_ui_path(ui_dir: &Path, uri: &Uri) -> Option<PathBuf> {
    let raw = uri.path().trim_start_matches('/');
    let mut rel = PathBuf::new();
    for component in Path::new(raw).components() {
        match component {
            Component::Normal(part) => rel.push(part),
            Component::RootDir | Component::CurDir => {}
            _ => return None,
        }
    }
    if rel.as_os_str().is_empty() {
        rel.push("index.html");
    }
    Some(ui_dir.join(rel))
}

async fn serve_ui(State(state): State<Arc<AppState>>, uri: Uri) -> Response {
    let Some(path) = resolve_ui_path(&state.cfg.ui_dir, &uri) else {
        return (StatusCode::BAD_REQUEST, "invalid path").into_response();
    };
    let is_file = tokio::fs::metadata(&path)
        .await
        .map(|meta| meta.is_file())
        .unwrap_or(false);
    let path = if is_file {
        path
    } else {
        state.cfg.ui_dir.join("index.html")
    };
    match tokio::fs::read(&path).await {
        Ok(bytes) => {
            let hashed_asset = path.starts_with(state.cfg.ui_dir.join("assets"));
            let cache = if hashed_asset {
                "public, max-age=31536000, immutable"
            } else {
                "no-cache"
            };
            (
                StatusCode::OK,
                [
                    (header::CONTENT_TYPE, mime_for(&path)),
                    (header::CACHE_CONTROL, cache),
                    (header::X_CONTENT_TYPE_OPTIONS, "nosniff"),
                    (header::CONTENT_SECURITY_POLICY, "default-src 'self'; style-src 'self' 'unsafe-inline'; img-src 'self' data:; connect-src 'self'; object-src 'none'; frame-ancestors 'self'"),
                ],
                bytes,
            )
                .into_response()
        }
        Err(_) => (StatusCode::NOT_FOUND, "not found").into_response(),
    }
}

async fn ws_handler(
    State(state): State<Arc<AppState>>,
    Extension(user): Extension<AuthenticatedUser>,
    ws: WebSocketUpgrade,
) -> Response {
    ws.max_frame_size(limits::MAX_INPUT_FRAME * 4)
        .max_message_size(limits::MAX_INPUT_FRAME * 4)
        .on_upgrade(move |socket| handle_ws(socket, state, user))
}

async fn send_ws(
    ws_tx: &mut SplitSink<WebSocket, Message>,
    msg: ServerMessage,
) -> Result<(), axum::Error> {
    let text = serde_json::to_string(&msg).unwrap_or_else(|_| "{}".to_owned());
    ws_tx.send(Message::Text(text.into())).await
}

async fn close_ws(ws_tx: &mut SplitSink<WebSocket, Message>, reason: impl Into<String>) {
    let _ = send_ws(
        ws_tx,
        ServerMessage::Close {
            reason: reason.into(),
        },
    )
    .await;
    let _ = ws_tx.close().await;
}

fn parse_client_message(text: &str) -> Option<ClientMessage> {
    serde_json::from_str(text).ok()
}

struct HelloRequest {
    host: String,
    port: u16,
    username: String,
    cols: u16,
    rows: u16,
    px_w: u16,
    px_h: u16,
    connection_id: Option<String>,
    auth_method: Option<AuthMethod>,
    password: Option<String>,
    private_key: Option<String>,
    key_passphrase: Option<String>,
}

async fn read_hello(
    ws_tx: &mut SplitSink<WebSocket, Message>,
    ws_rx: &mut SplitStream<WebSocket>,
) -> Option<HelloRequest> {
    // Phase 1: wait for Hello with target connection parameters.
    match time::timeout(Duration::from_secs(15), ws_rx.next()).await {
        Ok(Some(Ok(Message::Text(text)))) => match parse_client_message(&text) {
            Some(ClientMessage::Hello {
                host,
                port,
                username,
                cols,
                rows,
                px_w,
                px_h,
                connection_id,
                auth_method,
                password,
                private_key,
                key_passphrase,
            }) => {
                if cols == 0 || rows == 0 || cols > 255 || rows > 255 {
                    close_ws(ws_tx, "invalid terminal size").await;
                    return None;
                }
                if password
                    .as_ref()
                    .is_some_and(|v| v.len() > limits::MAX_AUTH_RESPONSE_LEN)
                {
                    close_ws(ws_tx, "密码过长").await;
                    return None;
                }
                if key_passphrase
                    .as_ref()
                    .is_some_and(|v| v.len() > limits::MAX_AUTH_RESPONSE_LEN)
                {
                    close_ws(ws_tx, "私钥口令过长").await;
                    return None;
                }
                if private_key
                    .as_ref()
                    .is_some_and(|v| v.len() > limits::MAX_PRIVATE_KEY_LEN)
                {
                    close_ws(ws_tx, "SSH 私钥内容过长").await;
                    return None;
                }
                match protocol::validate_target(&host, port, &username) {
                    Ok((host, port, username)) => Some(HelloRequest {
                        host,
                        port,
                        username,
                        cols,
                        rows,
                        px_w,
                        px_h,
                        connection_id: connection_id.filter(|id| !id.is_empty()),
                        auth_method,
                        password: password.filter(|value| !value.is_empty()),
                        private_key: private_key.filter(|value| !value.trim().is_empty()),
                        key_passphrase: key_passphrase.filter(|value| !value.is_empty()),
                    }),
                    Err(err) => {
                        close_ws(ws_tx, err.to_string()).await;
                        None
                    }
                }
            }
            _ => {
                close_ws(ws_tx, "expected hello message").await;
                None
            }
        },
        _ => {
            close_ws(ws_tx, "hello timeout").await;
            None
        }
    }
}

struct ResolvedAuth {
    auth_method: AuthMethod,
    password: Option<String>,
    private_key: Option<String>,
    key_passphrase: Option<String>,
}

async fn resolve_auth(
    state: &AppState,
    uid: u32,
    username: &str,
    hello: &mut HelloRequest,
) -> Result<ResolvedAuth, &'static str> {
    // Resolve authentication settings. A saved connection id may only be used
    // for its own saved target so credentials can never be redirected to a
    // different host, port or username.
    let mut auth_method = hello.auth_method.unwrap_or_default();
    let mut password = hello.password.take();
    let mut private_key = hello.private_key.take();
    let mut key_passphrase = hello.key_passphrase.take();
    if let Some(connection_id) = hello.connection_id.as_deref() {
        let Some(saved) = state.connections.find(uid, username, connection_id).await else {
            return Err("连接配置不存在");
        };
        if !saved.host.eq_ignore_ascii_case(&hello.host)
            || saved.port != hello.port
            || saved.username != hello.username
        {
            return Err("连接配置与目标不匹配");
        }
        if PASSWORD_SAVE_ENABLED {
            auth_method = saved.auth_method;
            match auth_method {
                AuthMethod::Password => {
                    if password.is_none()
                        && let Some(Credential::Password {
                            password: stored_password,
                        }) = state
                            .connections
                            .credential(uid, username, connection_id)
                            .await
                    {
                        password = Some(stored_password);
                    }
                }
                AuthMethod::Key => {
                    if private_key.is_none()
                        && let Some(Credential::PrivateKey {
                            private_key: stored_key,
                            passphrase: stored_passphrase,
                        }) = state
                            .connections
                            .credential(uid, username, connection_id)
                            .await
                    {
                        private_key = Some(stored_key);
                        if key_passphrase.is_none() {
                            key_passphrase = stored_passphrase;
                        }
                    }
                }
            }
        } else if hello.auth_method.is_none() {
            // No-save build: the connect dialog may choose password or key
            // independently of the stored metadata; default to metadata only
            // when the client did not specify an auth method.
            auth_method = saved.auth_method;
        }
    }
    Ok(ResolvedAuth {
        auth_method,
        password,
        private_key,
        key_passphrase,
    })
}

async fn handle_ws(ws: WebSocket, state: Arc<AppState>, user: AuthenticatedUser) {
    let uid = user.uid;
    let gateway_username = user.username;
    let gateway_is_admin = user.is_admin;
    let (mut ws_tx, mut ws_rx) = ws.split();

    let Some(mut hello) = read_hello(&mut ws_tx, &mut ws_rx).await else {
        return;
    };

    let ResolvedAuth {
        auth_method,
        password,
        private_key,
        key_passphrase,
    } = match resolve_auth(&state, uid, &gateway_username, &mut hello).await {
        Ok(auth) => auth,
        Err(reason) => {
            close_ws(&mut ws_tx, reason).await;
            return;
        }
    };

    let Some(session) = state.sessions.register(uid) else {
        state.record(uid, None, "session limit reached");
        close_ws(&mut ws_tx, "会话数已达上限").await;
        return;
    };
    let session_id = session.id.clone();
    state.record(uid, Some(session_id.clone()), "session opened");
    let mut guard = SessionGuard::new(
        state.clone(),
        uid,
        session_id.clone(),
        session.cancel.clone(),
    );

    let known_hosts = match state
        .known_hosts
        .for_user_migrating(&gateway_username, gateway_is_admin)
    {
        Ok(known_hosts) => known_hosts,
        Err(reason) => {
            close_ws(&mut ws_tx, reason).await;
            return;
        }
    };

    let (bridge, mut prompt_rx) = PromptBridge::new();
    let reject_reason: Arc<Mutex<Option<String>>> = Arc::new(Mutex::new(None));

    let (connect_tx, mut connect_rx) = oneshot::channel::<Result<AttachedSession, SshError>>();
    let connect_task = tokio::spawn({
        let known_hosts = known_hosts.clone();
        let bridge = bridge.clone();
        let cancel = session.cancel.clone();
        let reject_reason = reject_reason.clone();
        let HelloRequest {
            host,
            port,
            username,
            cols,
            rows,
            px_w,
            px_h,
            ..
        } = hello;
        async move {
            let result = tokio::select! {
                res = ssh::open_session(
                    known_hosts, bridge, reject_reason.clone(),
                    ssh::SessionRequest {
                        host, port, username, cols, rows, px_w, px_h,
                        auth_method, password, private_key, key_passphrase,
                    },
                ) => res,
                _ = cancel.cancelled() => Err(SshError::Cancelled),
            };
            let _ = connect_tx.send(result);
        }
    });

    // Phase 2: drive authentication prompts and collect WS auth responses.
    let mut attached = loop {
        tokio::select! {
            prompt = prompt_rx.recv() => {
                if let Some(p) = prompt
                    && send_ws(&mut ws_tx, ServerMessage::AuthPrompt { prompt: p.prompt, echo: p.echo }).await.is_err()
                {
                    connect_task.abort();
                    guard.set_reason("ws closed during auth");
                    return;
                }
            }
            msg = ws_rx.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => {
                        if let Some(ClientMessage::AuthResponse { value }) = parse_client_message(&text) {
                            bridge.reply(value);
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        connect_task.abort();
                        guard.set_reason("ws closed during auth");
                        return;
                    }
                    _ => {}
                }
            }
            result = &mut connect_rx => {
                match result {
                    Ok(Ok(attached)) => break attached,
                    Ok(Err(err)) => {
                        let reason = reject_reason
                            .lock()
                            .await
                            .clone()
                            .unwrap_or_else(|| err.to_string());
                        close_ws(&mut ws_tx, reason.clone()).await;
                        guard.set_reason(reason);
                        return;
                    }
                    Err(_) => {
                        close_ws(&mut ws_tx, "connection task ended").await;
                        guard.set_reason("connection task ended");
                        return;
                    }
                }
            }
        }
    };

    if send_ws(
        &mut ws_tx,
        ServerMessage::Ready {
            session_id: session_id.clone(),
        },
    )
    .await
    .is_err()
    {
        attached.shutdown().await;
        guard.set_reason("ws closed after ready");
        return;
    }

    // Phase 3: bidirectional data bridge with rate limiting and lease/timeout governance.
    let mut input_bucket = TokenBucket::new(limits::INPUT_BYTES_PER_SEC, limits::INPUT_BURST);
    let mut output_bucket = TokenBucket::new(limits::OUTPUT_BYTES_PER_SEC, limits::OUTPUT_BURST);
    let mut seq = 0u64;
    let lease_secs = Duration::from_secs(state.cfg.lease_seconds);
    let idle_timeout = Duration::from_secs(state.cfg.idle_timeout_minutes.saturating_mul(60));
    let max_lifetime = Duration::from_secs(state.cfg.max_session_hours.saturating_mul(3600));
    let mut last_activity = tokio::time::Instant::now();
    let mut lease_deadline = tokio::time::Instant::now() + lease_secs;
    let mut keepalive = time::interval(Duration::from_secs(limits::WS_PING_SECS));
    keepalive.tick().await;
    let mut housekeeping = time::interval(Duration::from_secs(1));

    let reason = loop {
        tokio::select! {
            msg = ws_rx.next() => {
                match msg {
                    Some(Ok(Message::Text(text))) => match parse_client_message(&text) {
                        Some(ClientMessage::Input { bytes }) => {
                            if bytes.len() > limits::MAX_INPUT_FRAME {
                                break "input frame too large".to_owned();
                            }
                            if !input_bucket.try_take(bytes.len()) {
                                break "input rate limit exceeded".to_owned();
                            }
                            if attached.data(&bytes).await.is_err() {
                                break "ssh channel closed".to_owned();
                            }
                            last_activity = tokio::time::Instant::now();
                            lease_deadline = tokio::time::Instant::now() + lease_secs;
                        }
                        Some(ClientMessage::Resize { cols, rows, px_w, px_h }) => {
                            if cols > 0 && rows > 0 && cols <= 255 && rows <= 255 {
                                let _ = attached.resize(cols, rows, px_w, px_h).await;
                                last_activity = tokio::time::Instant::now();
                            }
                        }
                        Some(ClientMessage::Ack { .. }) | Some(ClientMessage::Renew) => {
                            lease_deadline = tokio::time::Instant::now() + lease_secs;
                        }
                        _ => {}
                    },
                    Some(Ok(Message::Ping(data))) => {
                        if ws_tx.send(Message::Pong(data)).await.is_err() {
                            break "ws closed".to_owned();
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => break "ws closed".to_owned(),
                    Some(Err(_)) => break "ws error".to_owned(),
                    _ => {}
                }
            }
            channel_msg = attached.wait() => {
                match channel_msg {
                    Some(ChannelMsg::Data { data }) => {
                        let wait = output_bucket.reserve(data.len());
                        if !wait.is_zero() {
                            time::sleep(wait).await;
                        }
                        let msg = ServerMessage::Output { seq, bytes: data.to_vec() };
                        seq += 1;
                        if send_ws(&mut ws_tx, msg).await.is_err() {
                            break "ws closed".to_owned();
                        }
                    }
                    Some(ChannelMsg::ExtendedData { data, ext: 1 }) => {
                        let wait = output_bucket.reserve(data.len());
                        if !wait.is_zero() {
                            time::sleep(wait).await;
                        }
                        let msg = ServerMessage::Output { seq, bytes: data.to_vec() };
                        seq += 1;
                        if send_ws(&mut ws_tx, msg).await.is_err() {
                            break "ws closed".to_owned();
                        }
                    }
                    Some(ChannelMsg::Eof) | Some(ChannelMsg::Close) => {
                        break "ssh channel closed".to_owned();
                    }
                    Some(ChannelMsg::ExitStatus { exit_status }) => {
                        break format!("ssh session exited ({exit_status})");
                    }
                    Some(ChannelMsg::ExitSignal { signal_name, .. }) => {
                        break format!("ssh session terminated ({signal_name:?})");
                    }
                    None => break "ssh channel ended".to_owned(),
                    _ => {}
                }
            }
            _ = keepalive.tick() => {
                if send_ws(&mut ws_tx, ServerMessage::Keepalive { renew_hint: true }).await.is_err() {
                    break "ws closed".to_owned();
                }
            }
            _ = time::sleep_until(lease_deadline) => break "login lease expired".to_owned(),
            _ = housekeeping.tick() => {
                if last_activity.elapsed() > idle_timeout {
                    break "idle timeout".to_owned();
                }
                if session.created_at.elapsed() > max_lifetime {
                    break "max session lifetime".to_owned();
                }
                if session.cancel.is_cancelled() {
                    break "session cancelled".to_owned();
                }
            }
        }
    };

    close_ws(&mut ws_tx, reason.clone()).await;
    attached.shutdown().await;
    guard.set_reason(reason);
}

/// Cancels the session, releases its slot and logs the close reason on every
/// exit path of `handle_ws`, including early returns and task cancellation.
struct SessionGuard {
    state: Arc<AppState>,
    uid: u32,
    session_id: String,
    cancel: tokio_util::sync::CancellationToken,
    reason: String,
}

impl SessionGuard {
    fn new(
        state: Arc<AppState>,
        uid: u32,
        session_id: String,
        cancel: tokio_util::sync::CancellationToken,
    ) -> Self {
        Self {
            state,
            uid,
            session_id,
            cancel,
            reason: "ws handler dropped".to_owned(),
        }
    }

    fn set_reason(&mut self, reason: impl Into<String>) {
        self.reason = reason.into();
    }
}

impl Drop for SessionGuard {
    fn drop(&mut self) {
        self.cancel.cancel();
        self.state.sessions.remove(&self.session_id);
        self.state.record(
            self.uid,
            Some(self.session_id.clone()),
            std::mem::take(&mut self.reason),
        );
    }
}

/// Serve one accepted Unix Socket connection with the given peer credentials.
#[cfg(unix)]
pub async fn serve_connection(
    stream: tokio::net::UnixStream,
    router: Router,
    cred: PeerCred,
    cfg: Arc<Config>,
) {
    let io = TokioIo::new(stream);
    let service = service_fn(move |mut req: Request<Incoming>| {
        let mut router = router.clone();
        let cred = cred;
        let cfg = cfg.clone();
        async move {
            strip_base_path(&mut req, &cfg.base_path);
            req.extensions_mut().insert(cred);
            req.extensions_mut().insert(cfg);
            router.call(req).await
        }
    });
    // with_upgrades() keeps the connection alive after HTTP 101 WebSocket upgrade.
    if let Err(err) = http1::Builder::new()
        .serve_connection(io, service)
        .with_upgrades()
        .await
    {
        tracing::debug!(%err, "unix socket connection ended");
    }
}

#[cfg(test)]
mod tests {
    use super::{AppState, ForgetHostKeyPayload, forget_host_key, query_param, strip_base_path};
    use crate::auth::AuthenticatedUser;
    use crate::config::Config;
    use crate::ssh::HostKeyStatus;
    use axum::Json;
    use axum::extract::{Extension, State};
    use axum::http::StatusCode;
    use clap::Parser;
    use std::sync::Arc;

    #[test]
    fn parses_query_token() {
        assert_eq!(query_param(Some("token=abc123"), "token"), Some("abc123"));
        assert_eq!(
            query_param(Some("x=1&token=abc123&y=2"), "token"),
            Some("abc123")
        );
        assert_eq!(query_param(Some("token="), "token"), None);
        assert_eq!(query_param(Some("other=1"), "token"), None);
        assert_eq!(query_param(None, "token"), None);
    }

    #[tokio::test]
    async fn ws_tokens_are_single_use_and_bound_to_user() {
        let dir = tempfile::tempdir().unwrap();
        let conf = tempfile::tempdir().unwrap();
        let cfg = Config::parse_from([
            "niuterm",
            "--data-dir",
            dir.path().to_str().unwrap(),
            "--config-dir",
            conf.path().to_str().unwrap(),
        ]);
        let state = AppState::new(Arc::new(cfg));
        let token = state.issue_ws_token(1000).await.unwrap();
        assert_eq!(state.take_ws_token(&token).await, Some(1000));
        assert_eq!(state.take_ws_token(&token).await, None);
        assert_eq!(state.take_ws_token("not-a-token").await, None);
    }

    #[tokio::test]
    async fn forget_host_key_clears_only_requested_target() {
        let dir = tempfile::tempdir().unwrap();
        let conf = tempfile::tempdir().unwrap();
        let cfg = Config::parse_from([
            "niuterm",
            "--data-dir",
            dir.path().to_str().unwrap(),
            "--config-dir",
            conf.path().to_str().unwrap(),
        ]);
        let state = Arc::new(AppState::new(Arc::new(cfg)));
        let users_dir = dir.path().join("users");
        let alice_hosts = state.known_hosts.for_user("alice").unwrap();
        assert!(users_dir.join("alice").is_dir());
        alice_hosts.trust("a.example:22", "SHA256:AAA").unwrap();
        alice_hosts.trust("b.example:22", "SHA256:BBB").unwrap();
        assert!(users_dir.join("alice").join("known_hosts").is_file());
        let bob_hosts = state.known_hosts.for_user("bob").unwrap();
        assert_eq!(
            bob_hosts.status("a.example:22", "SHA256:AAA"),
            HostKeyStatus::Unknown
        );
        let alice = AuthenticatedUser {
            uid: 1000,
            username: "alice".to_owned(),
            is_admin: true,
        };

        let response = forget_host_key(
            State(state.clone()),
            Extension(alice.clone()),
            Json(ForgetHostKeyPayload {
                host: "a.example".into(),
                port: 22,
            }),
        )
        .await;
        assert_eq!(response.status(), StatusCode::OK);
        assert_eq!(
            alice_hosts.status("a.example:22", "SHA256:AAA"),
            HostKeyStatus::Unknown
        );
        assert_eq!(
            alice_hosts.status("b.example:22", "SHA256:BBB"),
            HostKeyStatus::Known
        );

        let invalid = forget_host_key(
            State(state),
            Extension(alice),
            Json(ForgetHostKeyPayload {
                host: "a.example".into(),
                port: 0,
            }),
        )
        .await;
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
    }

    fn uri_after(path: &str, base: &str) -> String {
        let mut req = axum::extract::Request::builder()
            .uri(path)
            .body(axum::body::Body::empty())
            .unwrap();
        strip_base_path(&mut req, base);
        req.uri().to_string()
    }

    #[test]
    fn strips_gateway_prefix() {
        assert_eq!(uri_after("/app/niuterm", "/app/niuterm"), "/");
        assert_eq!(uri_after("/app/niuterm/", "/app/niuterm"), "/");
        assert_eq!(
            uri_after("/app/niuterm/assets/a.js", "/app/niuterm/"),
            "/assets/a.js"
        );
        assert_eq!(uri_after("/app/niuterm/ws?x=1", "/app/niuterm"), "/ws?x=1");
        // Requests forwarded without the prefix stay untouched.
        assert_eq!(uri_after("/ws", "/app/niuterm"), "/ws");
        assert_eq!(uri_after("/assets/a.js", "/app/niuterm"), "/assets/a.js");
        assert_eq!(
            uri_after("/app/niuterm-other/x", "/app/niuterm"),
            "/app/niuterm-other/x"
        );
    }
}
