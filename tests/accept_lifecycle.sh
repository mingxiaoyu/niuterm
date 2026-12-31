#!/usr/bin/env bash
# Isolated Linux lifecycle acceptance for a Niuterm FPK.
#
# Simulates how fnOS unpacks and drives an app package inside a temp directory:
#   - outer FPK entries (cmd/, manifest, config/, icons) -> $TRIM_APPDEST
#   - app.tgz (bin/, ui/)                                -> $TRIM_APPDEST
#   - writable app data                                  -> $TRIM_PKGVAR
#   - writable app config                                -> $TRIM_PKGETC
# Runs install / upgrade / uninstall scripts, verifies socket permissions,
# HTTP health, static index over the Unix Socket, single process, data
# preservation and WebSocket session-slot cleanup on failure/close. Requires
# bash, curl (with --unix-socket support) and python3 for WebSocket checks.
#
# Usage: tests/accept_lifecycle.sh <path/to/Niuterm-*.fpk> [x86|arm]
set -euo pipefail

FPK="${1:?usage: $0 <fpk> [x86|arm]}"
ARCH="${2:-x86}"
FPK="$(cd "$(dirname "$FPK")" && pwd)/$(basename "$FPK")"
ROOT_TMP="$(mktemp -d /tmp/niuterm-accept.XXXXXX)"
WORK="$ROOT_TMP/run"
TARGET="$WORK/var/apps/niuterm/target"
VAR="$WORK/var/apps/niuterm/var"
CONF="$WORK/var/apps/niuterm/etc"
USERS="$VAR/users"
SOCK="$TARGET/app.sock"
PID_FILE="$VAR/niuterm.pid"
LOG_FILE="$VAR/niuterm.log"
UID_NOW="$(id -u)"
USER_NAME="niutermtest"
pass_count=0

export TRIM_APPNAME=niuterm
export TRIM_APPDEST="$TARGET"
export TRIM_PKGVAR="$VAR"
export TRIM_PKGETC="$CONF"
export NIUTERM_TRUSTED_GATEWAY_UID="$UID_NOW"

pass() { pass_count=$((pass_count + 1)); echo "[PASS] $*"; }
fail() { echo "[FAIL] $*" >&2; exit 1; }

cleanup() {
  if [ -r "$PID_FILE" ]; then
    local pid
    pid="$(head -n 1 "$PID_FILE" | tr -d '[:space:]')"
    if [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null; then
      kill -TERM "$pid" 2>/dev/null || true
      sleep 1
      kill -KILL "$pid" 2>/dev/null || true
    fi
  fi
  rm -rf "$ROOT_TMP"
}
trap cleanup EXIT

unpack_install() {
  local stage="$ROOT_TMP/stage"
  rm -rf "$stage"
  mkdir -p "$stage" "$TARGET" "$TARGET/config"
  tar -xzf "$FPK" -C "$stage"
  [ -f "$stage/app.tgz" ] || fail "FPK missing app.tgz"
  tar -xzf "$stage/app.tgz" -C "$TARGET"
  rm -rf "$TARGET/cmd" "$TARGET/config"
  cp -r "$stage/cmd" "$TARGET/cmd"
  rm -rf "$TARGET/wizard"
  cp -r "$stage/wizard" "$TARGET/wizard"
  mkdir -p "$TARGET/config"
  cp "$stage"/config/* "$TARGET/config/" 2>/dev/null || true
  cp "$stage/manifest" "$TARGET/manifest"
  cp "$stage"/LICENSE "$stage"/NOTICE "$TARGET/" 2>/dev/null || true
  chmod +x "$TARGET/cmd/"* 2>/dev/null || true
  chmod +x "$TARGET/bin/niuterm" 2>/dev/null || true
  rm -rf "$stage"
}

expect_stopped() {
  local rc=0
  "$TARGET/cmd/main" status >/dev/null 2>&1 || rc=$?
  [ "$rc" -eq 3 ] || fail "$1: expected status exit 3, got $rc"
}

expect_running() {
  "$TARGET/cmd/main" status >/dev/null 2>&1 || fail "$1: status is not running"
  [ -S "$SOCK" ] || fail "$1: socket missing"
  local pid
  pid="$(head -n 1 "$PID_FILE" | tr -d '[:space:]')"
  [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null || fail "$1: pid not alive"
  local mode
  mode="$(stat -c '%a' "$SOCK")"
  [ "$mode" = "600" ] || fail "$1: socket mode is $mode, expected 600"
  local body
  body="$(curl -fsS --max-time 5 --unix-socket "$SOCK" \
    -H "X-Trim-Userid: $UID_NOW" -H "X-Trim-Isadmin: true" -H "X-Trim-Username: $USER_NAME" \
    http://localhost/api/health)"
  [ "$body" = "ok" ] || fail "$1: /api/health returned '$body'"
  body="$(curl -fsS --max-time 5 --unix-socket "$SOCK" \
    -H "X-Trim-Userid: $UID_NOW" -H "X-Trim-Isadmin: true" -H "X-Trim-Username: $USER_NAME" \
    http://localhost/app/niuterm/api/health)"
  [ "$body" = "ok" ] || fail "$1: prefixed /app/niuterm/api/health returned '$body'"
  local session
  session="$(curl -fsS --max-time 5 --unix-socket "$SOCK" -X POST \
    -H "X-Trim-Userid: $UID_NOW" -H "X-Trim-Isadmin: true" -H "X-Trim-Username: $USER_NAME" \
    -H "Origin: http://rewritten.invalid" \
    http://localhost/api/session)"
  printf '%s' "$session" | grep -q '"token":"[0-9a-f]\{64\}"' \
    || fail "$1: POST /api/session without page header failed: $session"
  session="$(curl -fsS --max-time 5 --unix-socket "$SOCK" \
    -H "X-Trim-Userid: $UID_NOW" -H "X-Trim-Isadmin: true" -H "X-Trim-Username: $USER_NAME" \
    -H "Origin: http://rewritten.invalid" \
    http://localhost/api/session)"
  printf '%s' "$session" | grep -q '"token":"[0-9a-f]\{64\}"' \
    || fail "$1: GET /api/session failed: $session"
  session="$(curl -fsS --max-time 5 --unix-socket "$SOCK" -X POST \
    -H "X-Trim-Userid: $UID_NOW" -H "X-Trim-Isadmin: true" -H "X-Trim-Username: $USER_NAME" \
    -H "Origin: http://rewritten.invalid" \
    http://localhost/app/niuterm/api/session)"
  printf '%s' "$session" | grep -q '"token":"[0-9a-f]\{64\}"' \
    || fail "$1: prefixed /app/niuterm/api/session failed: $session"
  local index
  index="$(curl -fsS --max-time 5 --unix-socket "$SOCK" \
    -H "X-Trim-Userid: $UID_NOW" -H "X-Trim-Isadmin: true" -H "X-Trim-Username: $USER_NAME" \
    http://localhost/app/niuterm/)"
  printf '%s' "$index" | grep -q '<div id="app">' || fail "$1: index.html not served"
  if command -v ss >/dev/null 2>&1; then
    if ss -ltnp 2>/dev/null | grep -q "pid=$pid,"; then
      fail "$1: service is listening on a TCP port"
    fi
  fi
  pass "$1: running (pid=$pid, socket 0600, health ok, UI served, no TCP port)"
}

echo "==> FPK: $FPK (arch=$ARCH)"
[ -f "$FPK" ] || fail "FPK not found"
unpack_install
"$TARGET/cmd/main" --help >/dev/null 2>&1 || true

echo "==> Install"
expect_stopped "before install"
"$TARGET/cmd/install_init" || fail "install_init failed"
"$TARGET/cmd/install_callback" || fail "install_callback failed"
expect_running "after install"
[ -s "$LOG_FILE" ] || fail "log file missing or empty: $LOG_FILE"
[ ! -e "$CONF/credentials.key" ] || fail "credential key should not be stored in config dir"
[ ! -e "$VAR/credentials.key" ] || fail "credential key should not be stored in data dir"
pass "install_init / install_callback"

echo "==> Prefixed API save/load and WebSocket upgrade"
payload='{"connections":[{"id":"probe-1","name":"probe","host":"127.0.0.1","port":22,"username":"tester","locked":false,"createdAt":1,"updatedAt":1}]}'
saved="$(curl -fsS --max-time 5 --unix-socket "$SOCK" -X PUT \
  -H "X-Trim-Userid: $UID_NOW" -H "X-Trim-Isadmin: true" -H "X-Trim-Username: $USER_NAME" \
  -H "X-Niuterm-Page: 1" -H "Content-Type: application/json" \
  --data-binary "$payload" \
  http://localhost/app/niuterm/api/connections)"
printf '%s' "$saved" | grep -q '"name":"probe"' \
  || fail "prefixed PUT /api/connections failed: $saved"
loaded="$(curl -fsS --max-time 5 --unix-socket "$SOCK" \
  -H "X-Trim-Userid: $UID_NOW" -H "X-Trim-Isadmin: true" -H "X-Trim-Username: $USER_NAME" \
  -H "X-Niuterm-Page: 1" \
  http://localhost/app/niuterm/api/connections)"
printf '%s' "$loaded" | grep -q '"name":"probe"' \
  || fail "prefixed GET /api/connections failed: $loaded"
[ -f "$USERS/$USER_NAME/connections.json" ] || fail "per-user connections.json missing"
[ -f "$USERS/$USER_NAME/credentials.json" ] || fail "per-user credentials.json missing"
[ -f "$USERS/$USER_NAME/credentials.key" ] || fail "per-user credentials.key missing"
[ ! -e "$USERS/connections.json" ] || fail "connections.json must not be shared at users root"
other="$(curl -fsS --max-time 5 --unix-socket "$SOCK" \
  -H "X-Trim-Userid: 4242" -H "X-Trim-Isadmin: false" -H "X-Trim-Username: otheruser" \
  http://localhost/api/connections)"
printf '%s' "$other" | grep -q '"connections":\[\]' \
  || fail "other user should not see shared connections: $other"
bad_status="$(curl -sS -o /dev/null -w '%{http_code}' --max-time 5 --unix-socket "$SOCK" \
  -H "X-Trim-Userid: 4243" -H "X-Trim-Isadmin: false" -H "X-Trim-Username: ../admin" \
  http://localhost/api/connections)"
[ "$bad_status" = "403" ] || fail "traversal username should be rejected with 403, got $bad_status"
pass "per-user directory isolation under {TRIM_PKGVAR}/users/{username}"
session="$(curl -fsS --max-time 5 --unix-socket "$SOCK" -X POST \
  -H "X-Trim-Userid: $UID_NOW" -H "X-Trim-Isadmin: true" -H "X-Trim-Username: $USER_NAME" \
  -H "Origin: http://rewritten.invalid" \
  http://localhost/app/niuterm/api/session)"
token="$(printf '%s' "$session" | sed -n 's/.*"token":"\([0-9a-f]*\)".*/\1/p')"
[ -n "$token" ] || fail "prefixed session token missing: $session"
if command -v python3 >/dev/null 2>&1; then
  python3 - "$SOCK" "$UID_NOW" "$USER_NAME" "$token" <<'PY' \
    || fail "prefixed WebSocket upgrade failed"
import socket, sys
sock_path, uid, user_name, token = sys.argv[1:5]
s = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
s.settimeout(5)
s.connect(sock_path)
req = (
    f"GET /app/niuterm/ws?token={token} HTTP/1.1\r\n"
    "Host: localhost\r\n"
    "Connection: Upgrade\r\n"
    "Upgrade: websocket\r\n"
    "Sec-WebSocket-Version: 13\r\n"
    "Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n"
    "Origin: http://fnos.lan:5666\r\n"
    f"X-Trim-Userid: {uid}\r\n"
    "X-Trim-Isadmin: true\r\n"
    f"X-Trim-Username: {user_name}\r\n"
    "\r\n"
)
s.sendall(req.encode())
data = s.recv(1024)
s.close()
if not data.startswith(b"HTTP/1.1 101"):
    print(data.decode(errors="replace"), file=sys.stderr)
    sys.exit(1)
PY
fi
pass "prefixed API save/load and WebSocket upgrade"

echo "==> WebSocket session slot lifecycle"
command -v python3 >/dev/null 2>&1 || fail "python3 is required for WebSocket lifecycle checks"
python3 - "$SOCK" "$UID_NOW" "$USER_NAME" <<'PY' || fail "WebSocket session lifecycle check failed"
import base64
import json
import os
import queue
import re
import socket
import struct
import sys
import threading
import time

sock_path, uid, user_name = sys.argv[1], sys.argv[2], sys.argv[3]


def issue_token():
    with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as s:
        s.settimeout(5)
        s.connect(sock_path)
        req = (
            "POST /app/niuterm/api/session HTTP/1.1\r\n"
            "Host: localhost\r\n"
            f"X-Trim-Userid: {uid}\r\n"
            "X-Trim-Isadmin: true\r\n"
            f"X-Trim-Username: {user_name}\r\n"
            "Origin: http://rewritten.invalid\r\n"
            "Content-Length: 0\r\n"
            "Connection: close\r\n\r\n"
        )
        s.sendall(req.encode())
        chunks = []
        while True:
            chunk = s.recv(4096)
            if not chunk:
                break
            chunks.append(chunk)
    raw = b"".join(chunks)
    match = re.search(rb'"token":"([0-9a-f]{64})"', raw)
    if not match:
        raise AssertionError(f"session token missing: {raw!r}")
    return match.group(1).decode()


class WS:
    def __init__(self, token):
        self.sock = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.sock.settimeout(5)
        self.sock.connect(sock_path)
        key = base64.b64encode(os.urandom(16)).decode()
        req = (
            f"GET /app/niuterm/ws?token={token} HTTP/1.1\r\n"
            "Host: localhost\r\n"
            "Connection: Upgrade\r\n"
            "Upgrade: websocket\r\n"
            "Sec-WebSocket-Version: 13\r\n"
            f"Sec-WebSocket-Key: {key}\r\n"
            "Origin: http://fnos.lan:5666\r\n"
            f"X-Trim-Userid: {uid}\r\n"
            "X-Trim-Isadmin: true\r\n"
            f"X-Trim-Username: {user_name}\r\n"
            "\r\n"
        )
        self.sock.sendall(req.encode())
        buf = b""
        while b"\r\n\r\n" not in buf:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise AssertionError("websocket closed during handshake")
            buf += chunk
        head, self.buf = buf.split(b"\r\n\r\n", 1)
        if not head.startswith(b"HTTP/1.1 101"):
            raise AssertionError(f"websocket upgrade failed: {head!r}")

    def _read(self, n):
        while len(self.buf) < n:
            chunk = self.sock.recv(4096)
            if not chunk:
                raise EOFError("websocket closed")
            self.buf += chunk
        data, self.buf = self.buf[:n], self.buf[n:]
        return data

    def send_frame(self, opcode, payload=b""):
        mask = os.urandom(4)
        n = len(payload)
        head = bytes([0x80 | opcode])
        if n < 126:
            head += bytes([0x80 | n])
        elif n < 65536:
            head += bytes([0x80 | 126]) + struct.pack("!H", n)
        else:
            head += bytes([0x80 | 127]) + struct.pack("!Q", n)
        masked = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
        self.sock.sendall(head + mask + masked)

    def send_text(self, obj):
        self.send_frame(1, json.dumps(obj).encode())

    def send_close(self):
        try:
            self.send_frame(8, struct.pack("!H", 1000))
        except OSError:
            pass

    def close(self):
        try:
            self.sock.close()
        except OSError:
            pass

    def recv_json(self, timeout=3):
        deadline = time.monotonic() + timeout
        self.sock.settimeout(max(0.05, deadline - time.monotonic()))
        while True:
            try:
                hdr = self._read(2)
                b1, b2 = hdr[0], hdr[1]
                opcode = b1 & 0x0F
                n = b2 & 0x7F
                if n == 126:
                    n = struct.unpack("!H", self._read(2))[0]
                elif n == 127:
                    n = struct.unpack("!Q", self._read(8))[0]
                mask = self._read(4) if b2 & 0x80 else b""
                payload = self._read(n) if n else b""
                if mask:
                    payload = bytes(b ^ mask[i % 4] for i, b in enumerate(payload))
                if opcode == 9:
                    self.send_frame(10, payload)
                    continue
                if opcode in (10, 0):
                    continue
                if opcode == 8:
                    reason = payload[2:].decode(errors="replace") if len(payload) > 2 else ""
                    return {"type": "ws_close", "reason": reason}
                if opcode == 1:
                    return json.loads(payload.decode())
            except socket.timeout as exc:
                raise AssertionError("timed out waiting for websocket frame") from exc
            except EOFError:
                raise AssertionError("websocket closed before expected message")
            remaining = deadline - time.monotonic()
            if remaining <= 0:
                raise AssertionError("timed out waiting for websocket message")
            self.sock.settimeout(max(0.05, remaining))


def hello(port):
    return {
        "type": "hello",
        "host": "127.0.0.1",
        "port": port,
        "username": "probe",
        "cols": 80,
        "rows": 24,
        "px_w": 0,
        "px_h": 0,
        "auth_method": "password",
        "password": "probe",
    }


def run():
    # 1. Failed SSH connects must release the registered session slot.
    for _ in range(8):  # > MAX_SESSIONS_PER_USER (6)
        ws = WS(issue_token())
        ws.send_text(hello(1))  # 127.0.0.1:1 is closed -> connect error
        msg = ws.recv_json(5)
        if msg.get("type") != "close":
            raise AssertionError(f"expected close after failed SSH connect, got {msg!r}")
        if "会话数已达上限" in msg.get("reason", ""):
            raise AssertionError("session slot leaked after failed SSH connect")
        ws.close()
        time.sleep(0.1)

    # Blackhole SSH server: accepts TCP but never speaks SSH, keeping auth pending.
    listener = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    listener.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    listener.bind(("127.0.0.1", 0))
    listener.listen(64)
    listener.settimeout(0.1)
    port = listener.getsockname()[1]
    accepted = queue.Queue()
    stop = False

    def acceptor():
        while not stop:
            try:
                conn, _ = listener.accept()
                accepted.put(conn)
            except socket.timeout:
                continue
            except OSError:
                break

    threading.Thread(target=acceptor, daemon=True).start()

    def open_pending():
        ws = WS(issue_token())
        ws.send_text(hello(port))
        try:
            conn = accepted.get(timeout=3)
        except queue.Empty:
            try:
                msg = ws.recv_json(1)
            except Exception:
                msg = "no websocket message"
            ws.close()
            raise AssertionError(f"server did not start SSH connect: {msg!r}")
        return ws, conn

    def close_pending(ws, conn):
        ws.send_close()
        ws.close()
        conn.settimeout(0.2)
        deadline = time.monotonic() + 3
        try:
            while True:
                try:
                    data = conn.recv(4096)
                except socket.timeout:
                    if time.monotonic() >= deadline:
                        raise AssertionError("outbound SSH connect was not cancelled after WS close")
                    continue
                if not data:
                    break
        except (ConnectionResetError, BrokenPipeError):
            pass
        finally:
            conn.close()

    # 2. Closing the WS during SSH auth must cancel the connect task and free the slot.
    for _ in range(8):
        ws, conn = open_pending()
        close_pending(ws, conn)
        time.sleep(0.05)

    # 3. Per-user limit holds at 6 active sessions and releases when one closes.
    active = [open_pending() for _ in range(6)]
    ws = WS(issue_token())
    ws.send_text(hello(port))
    msg = ws.recv_json(3)
    if msg.get("type") != "close" or "会话数已达上限" not in msg.get("reason", ""):
        raise AssertionError(f"7th session should hit limit, got {msg!r}")
    ws.close()

    ws0, conn0 = active.pop(0)
    close_pending(ws0, conn0)
    time.sleep(0.1)
    active.append(open_pending())

    for ws, conn in active:
        close_pending(ws, conn)
    stop = True
    listener.close()


try:
    run()
except Exception as exc:
    print(str(exc), file=sys.stderr)
    sys.exit(1)
PY
pass "WebSocket session slots released on connect failure, auth close and session limit"

echo "==> Reinstall over running service"
PID_BEFORE="$(head -n 1 "$PID_FILE" | tr -d '[:space:]')"
[ -n "$PID_BEFORE" ] || fail "missing pid before reinstall"
"$TARGET/cmd/install_init" || fail "install_init (reinstall) failed"
expect_stopped "after reinstall install_init"
"$TARGET/cmd/install_callback" || fail "install_callback (reinstall) failed"
expect_running "after reinstall"
PID_AFTER="$(head -n 1 "$PID_FILE" | tr -d '[:space:]')"
[ "$PID_BEFORE" != "$PID_AFTER" ] || fail "reinstall did not restart the service"
pass "reinstall stops old process and starts new binary"

echo "==> Upgrade (data preservation)"
KNOWN_HOSTS="$USERS/$USER_NAME/known_hosts"
mkdir -p "$USERS/$USER_NAME"
printf 'marker-known-host\n' > "$KNOWN_HOSTS"
MARKER_BEFORE="$(sha256sum "$KNOWN_HOSTS" | awk '{print $1}')"
"$TARGET/cmd/upgrade_init" || fail "upgrade_init failed"
expect_stopped "after upgrade_init"
[ ! -S "$SOCK" ] || fail "socket still present after stop"
pass "upgrade_init stops old service"

unpack_install
[ -f "$KNOWN_HOSTS" ] || fail "per-user known_hosts removed during upgrade"
MARKER_AFTER="$(sha256sum "$KNOWN_HOSTS" | awk '{print $1}')"
[ "$MARKER_BEFORE" = "$MARKER_AFTER" ] || fail "known_hosts changed during upgrade"
"$TARGET/cmd/upgrade_callback" || fail "upgrade_callback failed"
expect_running "after upgrade"
[ "$(cat "$KNOWN_HOSTS")" = "marker-known-host" ] || fail "data lost after upgrade"
pass "upgrade_callback restarts service and preserves data"

echo "==> Upgrade legacy data migration"
LEGACY_UID=5151
LEGACY_USER="legacyuser"
printf '{"version":1,"users":{"5151":[{"id":"legacy-1","name":"legacy","host":"legacy.lan","port":22,"username":"root"}]}}\n' > "$VAR/connections.json"
printf '{"version":1,"users":{}}\n' > "$VAR/credentials.json"
printf 'legacy.example:22 SHA256:LEGACY\n' > "$VAR/known_hosts"
legacy_list="$(curl -fsS --max-time 5 --unix-socket "$SOCK" \
  -H "X-Trim-Userid: $LEGACY_UID" -H "X-Trim-Isadmin: true" -H "X-Trim-Username: $LEGACY_USER" \
  -H "X-Niuterm-Page: 1" \
  http://localhost/api/connections)"
printf '%s' "$legacy_list" | grep -q '"name":"legacy"' \
  || fail "legacy connections were not migrated: $legacy_list"
[ -f "$USERS/$LEGACY_USER/connections.json" ] || fail "migrated connections.json missing"
[ -f "$USERS/$LEGACY_USER/credentials.json" ] || fail "migrated credentials.json missing"
legacy_forget="$(curl -fsS --max-time 5 --unix-socket "$SOCK" -X POST \
  -H "X-Trim-Userid: $LEGACY_UID" -H "X-Trim-Isadmin: true" -H "X-Trim-Username: $LEGACY_USER" \
  -H "X-Niuterm-Page: 1" -H "Content-Type: application/json" \
  --data-binary '{"host":"legacy.example","port":22}' \
  http://localhost/api/host-keys/forget)"
printf '%s' "$legacy_forget" | grep -q '"cleared":true' \
  || fail "legacy known_hosts was not migrated: $legacy_forget"
[ -f "$USERS/$LEGACY_USER/known_hosts" ] || fail "migrated known_hosts missing"
[ ! -e "$VAR/connections.json" ] || fail "legacy connections.json should be deleted after migration"
[ ! -e "$VAR/credentials.json" ] || fail "legacy credentials.json should be deleted after migration"
[ ! -e "$VAR/known_hosts" ] || fail "legacy known_hosts should be deleted after migration"
pass "legacy per-UID data and admin known_hosts migrate lazily and clean up"

echo "==> Uninstall wizard"
[ -f "$TARGET/wizard/uninstall" ] || fail "wizard/uninstall missing"
grep -q '"field": "wizard_data_action"' "$TARGET/wizard/uninstall" \
  || fail "wizard/uninstall missing wizard_data_action field"
grep -q '"value": "keep"' "$TARGET/wizard/uninstall" \
  || fail "wizard/uninstall missing keep option"
grep -q '"value": "delete"' "$TARGET/wizard/uninstall" \
  || fail "wizard/uninstall missing delete option"
pass "wizard/uninstall offers keep and delete"

echo "==> Uninstall (keep data)"
mkdir -p "$USERS/$USER_NAME"
printf '{"version":1,"connections":[]}\n' > "$USERS/$USER_NAME/connections.json"
printf '{"version":1,"secrets":{}}\n' > "$USERS/$USER_NAME/credentials.json"
printf 'key-marker\n' > "$USERS/$USER_NAME/credentials.key"
printf 'dot-marker\n' > "$USERS/$USER_NAME/.marker"
printf 'var-marker\n' > "$VAR/.marker"
"$TARGET/cmd/uninstall_init" || fail "uninstall_init failed"
expect_stopped "after uninstall_init"
[ ! -S "$SOCK" ] || fail "socket still present after uninstall_init"
wizard_data_action=keep "$TARGET/cmd/uninstall_callback" || fail "uninstall_callback (keep) failed"
[ -f "$KNOWN_HOSTS" ] || fail "known_hosts should be preserved when wizard_data_action=keep"
[ -f "$USERS/$USER_NAME/connections.json" ] || fail "connections.json should be preserved when wizard_data_action=keep"
[ -f "$USERS/$USER_NAME/credentials.json" ] || fail "credentials.json should be preserved when wizard_data_action=keep"
[ -f "$USERS/$USER_NAME/credentials.key" ] || fail "credentials.key should be preserved when wizard_data_action=keep"
[ -f "$USERS/$USER_NAME/.marker" ] || fail "hidden user data should be preserved when wizard_data_action=keep"
[ -f "$VAR/.marker" ] || fail "hidden data should be preserved when wizard_data_action=keep"
pass "uninstall_init / uninstall_callback preserve data on keep"

echo "==> Uninstall (delete data)"
"$TARGET/cmd/uninstall_init" || fail "uninstall_init (delete) failed"
wizard_data_action=delete "$TARGET/cmd/uninstall_callback" || fail "uninstall_callback (delete) failed"
[ ! -e "$KNOWN_HOSTS" ] || fail "known_hosts should be deleted when wizard_data_action=delete"
[ ! -e "$USERS/$USER_NAME/connections.json" ] || fail "connections.json should be deleted when wizard_data_action=delete"
[ ! -e "$USERS/$USER_NAME/credentials.json" ] || fail "credentials.json should be deleted when wizard_data_action=delete"
[ ! -e "$USERS/$USER_NAME/credentials.key" ] || fail "credentials.key should be deleted when wizard_data_action=delete"
[ ! -e "$USERS/$USER_NAME/.marker" ] || fail "hidden user data should be deleted when wizard_data_action=delete"
[ ! -e "$VAR/.marker" ] || fail "hidden data should be deleted when wizard_data_action=delete"
if [ -d "$USERS" ] && [ -n "$(ls -A "$USERS")" ]; then
  fail "per-user data dir should be empty when wizard_data_action=delete"
fi
if [ -d "$VAR" ] && [ -n "$(ls -A "$VAR")" ]; then
  fail "data dir should be empty when wizard_data_action=delete"
fi
if [ -d "$CONF" ] && [ -n "$(ls -A "$CONF")" ]; then
  fail "config dir should be empty when wizard_data_action=delete"
fi
pass "uninstall_callback clears data on delete"

echo "ALL LIFECYCLE CHECKS PASSED ($pass_count checks, arch=$ARCH)"
