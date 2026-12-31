# Niuterm

Native SSH terminal for fnOS · Vue 3 + Rust/russh/tokio · WebSocket + PTY · Dual-arch FPK

> 飞牛 fnOS 原生 SSH 终端 · Vue 3 + Rust/russh/tokio · WebSocket + PTY · 双架构 FPK

[简体中文](README.md) | English

![Niuterm interface](docs/images/main.png)

## Documentation

> Detailed documentation is currently available in Chinese.

| Document                              | Contents                                                                     |
| ------------------------------------- | ---------------------------------------------------------------------------- |
| [Documentation index](docs/README.md) | Entry point for all docs and project overview                                |
| [User guide](docs/user-guide.md)      | Installation, connections, auth, terminal usage, shortcuts, import/export    |
| [Architecture](docs/architecture.md)  | Data flow, modules, HTTP / WebSocket APIs, protocol messages, persisted data |
| [Security model](docs/security.md)    | Auth chain, host keys, credential encryption, session governance, cleanup    |
| [Build & release](docs/build.md)      | Local dev, checks, Linux / Windows packaging, versioning, CI and acceptance  |
| [Contributing](CONTRIBUTING.md)       | Development conventions, commit style, PR process                            |
| [Security policy](SECURITY.md)        | Private vulnerability reporting                                              |
| [Changelog](CHANGELOG.md)             | Version history                                                              |

## Features

- **Pure Rust SSH client**: SSH protocol implemented directly with `russh`, with no dependency on the system `ssh` binary; supports host key verification (TOFU), password and keyboard-interactive auth, SSH private key auth (OpenSSH / PEM / PPK, including passphrase-protected keys), window size sync, keepalive and backpressure.
- **fnOS gateway integration**: Listens only on a Unix Socket, validates login state via `SO_PEERCRED` and user identity headers (`X-Trim-Userid` / `X-Trim-Username` / `X-Trim-Isadmin`), available to all fnOS users, opens no extra TCP port, and runs as a dedicated non-root application account.
- **Offline frontend**: Vue 3 + Vite + `@xterm/xterm` + Pinia UI; build output is fully static, bundled into `niuterm/app/ui/`, served through the gateway, with no external CDN.
- **Multi-tab terminal**: Up to 6 concurrent tabs; connection search/sort/edit/rename/lock/delete and per-host saved fingerprint clearing; JSON config import/export (no passwords or keys, merged and deduplicated, ≤64 KiB / ≤30 entries); terminal content export, search, copy/paste, CJK input, mobile shortcut bar, light/dark themes, narrow-screen layout.
- **Multilingual UI**: Simplified Chinese, Traditional Chinese and English; language and theme preferences are stored locally in the browser; backend error messages are localized.
- **Server-side connection persistence**: Saved per fnOS username under the app-private data directory `${TRIM_PKGVAR}/users/{username}/` (directory `0700`); `connections.json` stores metadata only (host/port/username/auth method); optional saved passwords or SSH private keys and passphrases live in `credentials.json`, encrypted with AES-256-GCM (random nonce, AAD bound to user UID and connection ID), with an independent random 32-byte key per user in `credentials.key` and host keys in `known_hosts`, all files `0600`. Saved credentials are never echoed back; log in from another browser or computer to restore them.
- **Session governance**: Concurrency limits, input/output rate limiting, idle and lifetime timeouts, login lease, graceful reclamation; credentials are never logged, SSH is never enabled automatically, and privilege escalation is off by default.
- **Dual-arch FPK**: Manual installation from the fnOS App Center with x86_64 and ARM64 packages.
- **Automatic upgrade migration**: Legacy global per-UID connections and encrypted credentials under `${TRIM_PKGVAR}` migrate lazily into `${TRIM_PKGVAR}/users/{username}/` on each user's first access, with credentials re-encrypted under a fresh per-user key and legacy files/key removed after migration; the legacy global `known_hosts` is migrated only for administrator users and deleted afterwards.
- **Optional data deletion on uninstall**: The uninstall wizard offers keeping data (default; connection config and host keys restored after reinstall) or deleting all app data (irreversible).

## Status

Current version: **1.3.0** (adds per-fnOS-user isolated storage, automatic legacy data migration, fnOS system language following, no credential saving in the no-password-save build, and token-only WebSocket upgrades): gateway auth, TOFU host keys, password / SSH key / keyboard-interactive auth, encrypted credential storage, russh PTY + Shell channel, bidirectional WebSocket bridge, token-bucket rate limiting with lease/timeout governance, Vue 3 multi-tab terminal and connection management, multilingual UI with light/dark themes, static assets served over Unix Socket, x86_64 / aarch64 static musl binaries and dual-arch FPKs, plus Linux / Windows build scripts. Verified end-to-end on real fnOS hardware, including gateway auth, SSH password and public key auth, static hosting, and install/upgrade/reinstall/uninstall script flows (uninstall supports keeping or deleting data); the local WSL sshd flow and lifecycle acceptance tests also pass. Packages are built in `fnpack` 1.3.4 format; sign with a developer certificate before public distribution. See [docs/README.md](docs/README.md) for full docs and [CHANGELOG.md](CHANGELOG.md) for version history.

## Project layout

```text
.
├── src/                 Rust backend (auth / gateway / protocol / session / store / ssh / diag)
├── frontend/            Vue 3 + Vite + @xterm/xterm + Pinia frontend source
├── niuterm/             fnOS app package directory (manifest / app / cmd / config / wizard / icons)
├── scripts/             Frontend build, fnpack download, dual-arch Linux packaging and ELF checks
├── scripts-win/         Native Windows FPK build script (PowerShell)
├── tests/               Lifecycle acceptance script
├── docs/                User, architecture, security and build docs, plus UI screenshot
└── .github/             CI / FPK workflows, issue and PR templates
```

## Quick start

### Requirements

- Rust stable (recommended via `rustup`)
- Node.js 20.19+ / 22.12+ and npm
- For FPK builds: official fnOS `fnpack` 1.3.4, Linux / WSL, and `zig` (as the musl cross C compiler; `rustup target add x86_64-unknown-linux-musl aarch64-unknown-linux-musl`)

### Local build

```bash
# Frontend: builds to frontend/dist/ (copied into niuterm/app/ui/ when packaging)
cd frontend
npm ci
npm run build
cd ..

# Backend: check and build
cargo check
cargo build --release
```

### Package FPK

```bash
./scripts/check.sh
ZIG=/path/to/zig ./scripts/build-linux-musl.sh all   # x86 + arm static musl binaries
FNPACK=/path/to/fnpack ./scripts/build-fpk.sh x86
FNPACK=/path/to/fnpack ./scripts/build-fpk.sh arm
```

On Windows, use `scripts-win\build-fpk.ps1` to build the x86 package natively. See [docs/build.md](docs/build.md) for details.

Outputs are `dist/Niuterm-<version>-x86.fpk` and `dist/Niuterm-<version>-arm.fpk` (unsigned debug packages), with checksums written to `dist/SHA256SUMS`. The version is controlled by `VERSION` (`x.y.z` or `x.y.z-r`). For public distribution, import a developer certificate and drop `--nosign`; CI signs automatically when `FNPACK_KEY_B64` / `FNPACK_CERT_B64` Secrets are configured (see [docs/build.md](docs/build.md)).

## Architecture overview

### End-to-end data flow

```text
Browser (Vue 3 + @xterm/xterm + Pinia)
  │  HTTPS + WebSocket  /app/niuterm
  ▼
fnOS unified gateway ── SO_PEERCRED (UID/GID) + X-Trim-Userid + X-Trim-Username + X-Trim-Isadmin
  │  Unix Socket  ${TRIM_APPDEST}/app.sock (0600 / 0660 with trusted GID)
  ▼
niuterm service (dedicated niuterm account, refuses root)
  ├─ auth       peer credentials, user identity headers, same-origin, 60s lease
  ├─ gateway    axum serving ui/ static assets, API and WebSocket
  ├─ protocol   WS messages, seq/ACK window, rate limiting
  ├─ session    session registry, concurrency and rate limits, idle/lifetime timeouts, task cleanup
  ├─ store      server-side connection metadata and encrypted credentials (per fnOS username in app data dir)
  ├─ ssh        russh::client host keys, auth, pty-req + shell, window-change
  └─ diag       structured logs and bounded diagnostic event ring
                        │
                        ▼
                 NAS sshd ──► target user shell
```

### Module responsibilities

| Module         | Responsibility                                                                                                                                                                                                                                                                                                                                                                    |
| -------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `src/auth`     | `PeerCred` extraction and fail-closed verification middleware (including same-origin); never relax socket permissions or run as root to bypass it                                                                                                                                                                                                                                 |
| `src/gateway`  | HTTP/1.1 over Unix Socket (`.with_upgrades()` for WS); strips the gateway prefix (`--base-path`, default `/app/niuterm`), serves installed `ui/` static assets and SPA fallback, `/ws` bidirectional bridge with lease/timeout governance, `GET/PUT /api/connections`                                                                                                             |
| `src/protocol` | WS messages mirroring `frontend/src/types/protocol.ts`, target validation and token-bucket rate limits                                                                                                                                                                                                                                                                            |
| `src/session`  | `SessionManager` tracks global/per-user session limits and cancellation tokens                                                                                                                                                                                                                                                                                                    |
| `src/store`    | Stores connection metadata per fnOS username in `${TRIM_PKGVAR}/users/{username}/connections.json` (atomic writes, 0600, ≤30 entries, field whitelist); optional saved password / SSH private key and passphrase encrypted with AES-256-GCM in `credentials.json`, independent 32-byte key per user in `credentials.key` (all 0600; directory 0700); credential input fields are write-only and never returned |
| `src/ssh`      | `russh` client Handler (TOFU `known_hosts` with host key change rejection, password / SSH key / keyboard-interactive auth), PTY/Shell channel, window changes and backpressure (15s × 3 keepalive)                                                                                                                                                                                |
| `src/diag`     | Logging setup and bounded diagnostic event ring; keystrokes, passwords, private keys, passphrases and terminal output are never logged                                                                                                                                                                                                                                            |

### Frontend and static hosting

The frontend is built with Vue 3 + Vite + `@xterm/xterm` + Pinia. Build output goes to `frontend/dist/` and is copied into the standard app package `niuterm/app/ui/` when packaging (shipped inside the FPK, no external CDN). The backend serves these files over the same Unix Socket:

- The gateway prefix (`--base-path`, default `/app/niuterm`) is stripped before axum router matching; API/WS/static paths work with or without the prefix; prefixed API requests never fall through to the SPA fallback
- `GET /app/niuterm/` → `ui/index.html` from the installed app package (`GET /` works directly if the gateway already stripped the prefix)
- Unknown non-API/WS paths → SPA fallback to `index.html`
- Hashed `assets/*` are cached long-term; `index.html` is not cached
- Auth middleware runs before static assets, API and WS
- The frontend is a fully static single-page app: multi-tab (≤6), connection management (search/sort/edit/rename/lock/delete), auth methods (password / SSH key) with credential input, JSON import/export (≤64 KiB, ≤30 entries, merged and deduplicated, no passwords or keys), terminal search/export, copy/paste, CJK input, mobile shortcuts and light/dark themes
- UI supports Simplified Chinese / Traditional Chinese / English and light / dark themes; language and theme are stored in browser `localStorage`; copy and backend error localization live in `frontend/src/i18n/`
- Connections persist through `/api/connections` with the server as the single source of truth (isolated per fnOS user) and are restored across browsers/computers; saved credentials are returned only as `hasPassword` / `hasPrivateKey` flags, input fields never echo plaintext; connection configs and credentials are no longer stored in browser `localStorage`; legacy keys are cleared on load, and deleted data cannot be resurrected from browser cache after uninstall
- WS `Hello` may carry one-time password / private key / passphrase; saved connections resolve credentials server-side by `connectionId` for the current user and verify that host, port and username match; imported connections default to password auth

### Security model

- Listens only on a Unix Socket, no TCP terminal port; the service account is non-root.
- Every request verifies `SO_PEERCRED` peer UID (default: trust UID 0 only; GID configurable after verifying on real devices), a numeric `X-Trim-Userid`, a whitelisted `X-Trim-Username` (path traversal rejected), and `X-Trim-Isadmin: true/false`; WS and renewals verify same-origin `Origin`; each user's data is isolated in `${TRIM_PKGVAR}/users/{username}/`.
- Page API requests carry a custom `X-Niuterm-Page: 1` header (cross-site requests trigger a CORS preflight and are rejected), proving same-origin when the gateway rewrites `Host`/`Origin`. Before opening a WebSocket, the page calls `POST`/`GET /api/session` to obtain a 5-minute, single-use, UID-bound random token and submits it as `?token=` during the handshake, avoiding false rejections when the gateway rewrites `Origin`. The token endpoint itself does not depend on custom headers or rewritten `Host`/`Origin` (no CORS on the response, unreadable cross-site, and still gated by `SO_PEERCRED` and `X-Trim-*`), compatible with gateways that strip custom request headers; if the frontend cannot obtain a token it reports an explicit error and does not open a tokenless WebSocket.
- Login lease is 60s; the frontend is prompted to renew every 20s with 5s retries; sessions are reclaimed when the lease expires.
- Host keys are confirmed on first use (TOFU); known host key changes are rejected.
- Credentials are not saved by default; when the user explicitly opts in, the password or SSH private key (including passphrase) is encrypted to disk with AES-256-GCM, random nonce, AAD bound to fnOS UID and connection ID, with key and ciphertext files both `0600` and isolated per user and connection; plaintext is used only to establish the SSH session, never logged or returned to the frontend, and the import/export whitelist excludes all passwords and keys.
- Idle timeout is 60 minutes (refreshed only by real terminal I/O), maximum session lifetime is 8 hours; global/per-user PTY limits are 12 / 6.

### Uninstall and data retention

- `wizard/uninstall` collects `wizard_data_action`: `keep` (default) or `delete`.
- `cmd/uninstall_init` only stops the service; `cmd/uninstall_callback` clears `${TRIM_PKGVAR}` and `${TRIM_PKGETC}` contents (per-user `connections.json`, `credentials.json`, `credentials.key`, `known_hosts`, logs, etc.) only when `delete` is selected; with `keep`, all data is preserved and restored after reinstall.
- Cleanup removes only contents under `${TRIM_PKGVAR}` and `${TRIM_PKGETC}`, never the system-managed directory itself; empty paths, the root directory, or paths containing `..` are refused.

## License

Licensed under [Apache-2.0](LICENSE). See [NOTICE](NOTICE) for third-party dependencies.
