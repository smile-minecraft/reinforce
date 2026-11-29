#!/usr/bin/env bash
# Runs the same checks as the Linux CI job (see .github/workflows/ci.yml) plus
# the FFI binding checks, so a green local run means a green CI run.
set -euo pipefail

cd "$(dirname "$0")/.."

# `--locked` fails here instead of on CI when Cargo.lock is out of date. The
# GPUI desktop crate only builds on macOS with a full GUI stack, so it is
# excluded; run `scripts/check-desktop.sh` on a Mac to check it.
cargo fmt --all --check
cargo clippy --workspace --all-targets --exclude reinforce-desktop --locked -- -D warnings
cargo test --workspace --exclude reinforce-desktop --locked
cargo build -p reinforce-ffi --locked

./scripts/generate-bindings.sh bindings

test -s bindings/swift/reinforce_ffi.swift
test -s bindings/swift/reinforce_ffiFFI.h
test -s bindings/swift/reinforce_ffiFFI.modulemap
test -s bindings/kotlin/uniffi/reinforce_ffi/reinforce_ffi.kt

# Web unit tests cover the animation state machine and CSS contract. Node's
# built-in runner strips TypeScript itself, so no install is required.
if command -v pnpm >/dev/null 2>&1; then
  (cd web && pnpm test)
else
  echo "skip: pnpm not found, web unit tests not run" >&2
fi
