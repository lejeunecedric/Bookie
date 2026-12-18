#!/usr/bin/env bash
# scripts/build-static.sh — reproducible static musl builds for Bookie.
#
# Produces single static ELF binaries with embedded SQLite (bundled via
# sqlx) that self-migrate at startup. No runtime dependencies: no glibc,
# no OpenSSL, no external database.
#
# Targets:
#   x86_64-unknown-linux-musl   — VPS / bare metal x86_64
#   aarch64-unknown-linux-musl  — Raspberry Pi 2-5 (64-bit OS), ARM VPS
#
# Prerequisites:
#   - rustup with the musl targets installed (the script installs them)
#   - a C toolchain for the bundled SQLite (musl-gcc on Debian/Ubuntu:
#     `apt install musl-tools`; on Fedora: `dnf install musl-gcc`)
#   - for aarch64 cross-builds on x86_64: an aarch64 musl cross toolchain
#     (e.g. `apt install gcc-aarch64-linux-musl` on Debian/Ubuntu, or use
#     cargo-zigbuild as an alternative)
#
# Usage:
#   ./scripts/build-static.sh              # build both targets
#   ./scripts/build-static.sh x86_64       # build only x86_64
#   ./scripts/build-static.sh aarch64      # build only aarch64
#
# Output:
#   target/x86_64-unknown-linux-musl/release/bookie
#   target/aarch64-unknown-linux-musl/release/bookie
#
# Verification (run after build):
#   file target/*/release/bookie     # must say "statically linked"
#   ldd  target/*/release/bookie     # must say "not a dynamic executable"

set -euo pipefail

cd "$(dirname "$0")/.."

TARGETS=("$@")
if [ ${#TARGETS[@]} -eq 0 ]; then
    TARGETS=("x86_64-unknown-linux-musl" "aarch64-unknown-linux-musl")
else
    # Allow shorthand: "x86_64" -> "x86_64-unknown-linux-musl"
    for i in "${!TARGETS[@]}"; do
        case "${TARGETS[$i]}" in
            x86_64)  TARGETS[$i]="x86_64-unknown-linux-musl" ;;
            aarch64) TARGETS[$i]="aarch64-unknown-linux-musl" ;;
        esac
    done
fi

echo "==> Installing musl targets via rustup"
for target in "${TARGETS[@]}"; do
    echo "    rustup target add ${target}"
    rustup target add "${target}"
done

for target in "${TARGETS[@]}"; do
    echo ""
    echo "==> Building ${target} (release)"
    cargo build --release --target "${target}"
    bin="target/${target}/release/bookie"
    echo ""
    echo "==> Verifying ${bin}"
    if command -v file &>/dev/null; then
        file "${bin}"
    fi
    if command -v ldd &>/dev/null; then
        ldd "${bin}" 2>&1 || true
    fi
    # Static assertion: the binary must not be a dynamic executable.
    if ldd "${bin}" 2>&1 | grep -q "not a dynamic executable\|statically linked"; then
        echo "    OK: statically linked"
    else
        echo "    WARNING: could not confirm static linking — verify manually"
    fi
done

echo ""
echo "==> Done. Binaries:"
for target in "${TARGETS[@]}"; do
    bin="target/${target}/release/bookie"
    if [ -f "${bin}" ]; then
        size=$(stat -c%s "${bin}" 2>/dev/null || stat -f%z "${bin}" 2>/dev/null || echo "?")
        echo "    ${bin}  (${size} bytes)"
    else
        echo "    ${bin}  MISSING"
    fi
done
