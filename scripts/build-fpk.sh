#!/usr/bin/env bash
# Assemble the fnOS app package and invoke fnpack 1.3.4 (Linux build hosts only).
# Usage:
#   ./scripts/build-fpk.sh [x86|arm|all] [--no-password-save]
# Environment:
#   PKG_VERSION        package version x.y.z or x.y.z-r (default: VERSION file)
#   FNPACK             path to fnpack binary (default: fnpack on PATH, .tools/fnpack)
#   FNPACK_KEY / FNPACK_CERT  sign when both are set, otherwise --nosign
#   NIUTERM_BIN        path to the compiled Linux binary (default: target/<rust-target>/release/niuterm)
#   NIUTERM_DISABLE_PASSWORD_SAVE=1  no saved-password UI/backend (default name without suffix)
# Output: dist/Niuterm-<version>-<platform>[-password-save].fpk and dist/SHA256SUMS
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
ARCH="x86"
DISABLE_PASSWORD_SAVE="${NIUTERM_DISABLE_PASSWORD_SAVE:-0}"
for arg in "$@"; do
  case "$arg" in
    x86|arm|arm64|aarch64|all) ARCH="$arg" ;;
    --no-password-save) DISABLE_PASSWORD_SAVE=1 ;;
    *) echo "usage: $0 [x86|arm|all] [--no-password-save]" >&2; exit 1 ;;
  esac
done
export NIUTERM_DISABLE_PASSWORD_SAVE="$DISABLE_PASSWORD_SAVE"
BUILD="$ROOT/build"
DIST="$ROOT/dist"
PKG_DIR="$ROOT/niuterm"

if [ "$ARCH" = "all" ]; then
  "$0" x86
  "$0" arm
  exit 0
fi

case "$ARCH" in
  x86) PLATFORM="x86"; RUST_TARGET="x86_64-unknown-linux-musl" ;;
  arm|arm64|aarch64) PLATFORM="arm"; RUST_TARGET="aarch64-unknown-linux-musl" ;;
  *) echo "ERROR: unknown arch '$ARCH' (expected x86, arm or all)" >&2; exit 1 ;;
esac
STAGING="$BUILD/stage-$PLATFORM"

VERSION="${PKG_VERSION:-$(tr -d '[:space:]' < "$ROOT/VERSION")}"
[[ "$VERSION" =~ ^[0-9]+\.[0-9]+\.[0-9]+(-[0-9]+)?$ ]] || {
  echo "ERROR: invalid VERSION '$VERSION' (expected x.y.z or x.y.z-r)" >&2
  exit 1
}

BIN="${NIUTERM_BIN:-$ROOT/target/$RUST_TARGET/release/niuterm}"

if [ -z "${FNPACK:-}" ]; then
  if command -v fnpack >/dev/null 2>&1; then
    FNPACK="$(command -v fnpack)"
  elif [ -x "$ROOT/.tools/fnpack" ]; then
    FNPACK="$ROOT/.tools/fnpack"
  fi
fi
if [ -z "${FNPACK:-}" ] || [ ! -x "$FNPACK" ]; then
  echo "ERROR: fnpack not found; install Linux fnpack and set FNPACK=/path/to/fnpack" >&2
  exit 1
fi
if [ ! -d "$PKG_DIR/app" ] || [ ! -f "$PKG_DIR/manifest" ]; then
  echo "ERROR: invalid fnOS package directory: $PKG_DIR" >&2
  exit 1
fi

echo "==> Niuterm package version ${VERSION} (${PLATFORM})"

echo "==> Building frontend (frontend/dist)"
(cd "$ROOT/frontend" && npm run build)
test -f "$ROOT/frontend/dist/index.html" || {
  echo "ERROR: frontend build missing frontend/dist/index.html" >&2
  exit 1
}

[ -f "$BIN" ] || {
  echo "ERROR: Linux binary not found: $BIN" >&2
  echo "Build it with ./scripts/build-linux-musl.sh $ARCH first (or set NIUTERM_BIN)." >&2
  exit 1
}
bash "$ROOT/scripts/check-elf.sh" "$PLATFORM" "$BIN"

echo "==> Staging fnOS package: $STAGING"
rm -rf "$STAGING"
mkdir -p "$STAGING" "$BUILD" "$DIST"
cp -a "$PKG_DIR/." "$STAGING/"
rm -f "$STAGING/wizard/.gitkeep"

mkdir -p "$STAGING/app/bin" "$STAGING/app/ui"
cp "$BIN" "$STAGING/app/bin/niuterm"
cp -a "$ROOT/frontend/dist/." "$STAGING/app/ui/"
cp "$ROOT/LICENSE" "$ROOT/NOTICE" "$STAGING/"
bash "$ROOT/scripts/sync-version.sh" "$VERSION" "$STAGING/manifest" "$PLATFORM"
chmod +x "$STAGING/cmd/"* "$STAGING/app/bin/niuterm"

OUT_NAME="Niuterm-${VERSION}-${PLATFORM}-password-save.fpk"
if [ "$DISABLE_PASSWORD_SAVE" = "1" ]; then
  OUT_NAME="Niuterm-${VERSION}-${PLATFORM}.fpk"
fi

echo "==> Invoking fnpack: $FNPACK build (in $STAGING)"
SIGN_ARGS=(--nosign)
if [ -n "${FNPACK_KEY:-}" ] && [ -n "${FNPACK_CERT:-}" ]; then
  SIGN_ARGS=(--key "$FNPACK_KEY" --cert "$FNPACK_CERT")
elif [ "${NIUTERM_SIGN:-0}" = "1" ]; then
  SIGN_ARGS=()
fi
rm -f "$STAGING"/*.fpk
(cd "$STAGING" && "$FNPACK" build "${SIGN_ARGS[@]}")
GENERATED="$(find "$STAGING" -maxdepth 1 -name '*.fpk' -print -quit)"
[ -n "$GENERATED" ] || { echo "ERROR: fnpack produced no .fpk file" >&2; exit 1; }
mv -f "$GENERATED" "$DIST/$OUT_NAME"

echo "==> SHA256"
(cd "$DIST" && sha256sum Niuterm-"${VERSION}"-*.fpk > SHA256SUMS && cat SHA256SUMS)
echo "==> Done: dist/$OUT_NAME"
