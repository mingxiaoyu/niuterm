#!/usr/bin/env bash
# Download the official fnOS fnpack 1.3.4 tool (Linux amd64) into .tools/fnpack.
# Reference: fncodebuddy workflow (official static2.fnnas.com binary + SHA256).
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TOOLS="$ROOT/.tools"
FNPACK_VERSION="${FNPACK_VERSION:-1.3.4}"
FNPACK_SHA256="${FNPACK_SHA256:-f1c8579c161b4dea79cbe193343a32a52b238a77312c73ade7672880408a0269}"

mkdir -p "$TOOLS"

# Make `fnpack` available to subsequent CI steps (GitHub Actions appends paths from GITHUB_PATH to PATH).
if [ -n "${GITHUB_PATH:-}" ]; then
  grep -qxF "$TOOLS" "$GITHUB_PATH" 2>/dev/null || echo "$TOOLS" >> "$GITHUB_PATH"
fi

if [ -x "$TOOLS/fnpack" ]; then
  if echo "${FNPACK_SHA256}  $TOOLS/fnpack" | sha256sum -c - >/dev/null 2>&1; then
    echo "fnpack already present: $TOOLS/fnpack"
    exit 0
  fi
fi

if [ -n "${FNPACK_URL:-}" ]; then
  curl -fL --retry 3 -o "$TOOLS/fnpack" "$FNPACK_URL"
else
  URL="https://static2.fnnas.com/fnpack/fnpack-${FNPACK_VERSION}-linux-amd64"
  curl -fsSL --retry 3 -o "$TOOLS/fnpack" "$URL"
fi
echo "${FNPACK_SHA256}  $TOOLS/fnpack" | sha256sum -c -
chmod +x "$TOOLS/fnpack"
"$TOOLS/fnpack" --help >/dev/null 2>&1 || true
echo "fnpack ready: $TOOLS/fnpack"
