#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

echo "==> Rust fmt"
(cd "$ROOT" && cargo fmt --all -- --check)

echo "==> Prettier"
(cd "$ROOT" && npm ci && npx prettier . --check)

echo "==> Rust clippy"
(cd "$ROOT" && cargo clippy --all-targets -- -D warnings)

echo "==> Rust tests"
(cd "$ROOT" && cargo test --all-targets)

echo "==> Frontend type-check & build"
(cd "$ROOT/frontend" && npm ci && npm run build)

test -f "$ROOT/frontend/dist/index.html"
echo "==> All checks passed"
