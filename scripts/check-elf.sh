#!/usr/bin/env bash
# Verify a Linux ELF binary matches an architecture and is statically linked.
# Requires binutils (readelf) on the Linux build host.
# Usage: scripts/check-elf.sh <x86|arm> <binary>
set -euo pipefail

ARCH="${1:-}"
FILE="${2:-}"
if [ -z "$ARCH" ] || [ -z "$FILE" ] || { [ "$ARCH" != "x86" ] && [ "$ARCH" != "arm" ]; }; then
  echo "usage: check-elf.sh <x86|arm> <binary>" >&2
  exit 2
fi
if [ ! -f "$FILE" ]; then
  echo "ERROR: $FILE: not found" >&2
  exit 1
fi
if ! command -v readelf >/dev/null 2>&1; then
  echo "ERROR: readelf (binutils) is required to verify Linux binaries" >&2
  exit 2
fi

case "$ARCH" in
  x86) EXPECTED_MACHINE=62 ;;   # EM_X86_64
  arm) EXPECTED_MACHINE=183 ;;  # EM_AARCH64
esac

fail() {
  echo "ERROR: $FILE: $*" >&2
  exit 1
}

# ELF magic, 64-bit class and little-endian data.
MAGIC="$(od -An -N1 -tu1 -j0 "$FILE" | tr -d '[:space:]')"
CLASS="$(od -An -N1 -tu1 -j4 "$FILE" | tr -d '[:space:]')"
ENDIAN="$(od -An -N1 -tu1 -j5 "$FILE" | tr -d '[:space:]')"
[ "$MAGIC" = "127" ] || fail "not an ELF file"
[ "$CLASS" = "2" ] || fail "expected 64-bit ELF"
[ "$ENDIAN" = "1" ] || fail "expected little-endian ELF"

# e_machine at offset 18 (little-endian u16).
read -r M0 M1 < <(od -An -N2 -tu1 -j18 "$FILE")
MACHINE=$((M0 + M1 * 256))
[ "$MACHINE" = "$EXPECTED_MACHINE" ] || fail "ELF machine is $MACHINE, expected $EXPECTED_MACHINE ($ARCH)"

# PT_INTERP means the binary is dynamically linked.
if ! PROGRAM_HEADERS="$(LC_ALL=C readelf -l "$FILE" 2>&1)"; then
  fail "not a valid ELF executable"
fi
if printf '%s\n' "$PROGRAM_HEADERS" | grep -q 'INTERP'; then
  fail "dynamically linked (PT_INTERP present); expected static musl"
fi

echo "OK: $FILE ($ARCH, static)"
