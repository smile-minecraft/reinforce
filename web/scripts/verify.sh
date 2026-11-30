#!/usr/bin/env bash
set -euo pipefail

cd "$(dirname "$0")/.."

pnpm run typecheck
pnpm run lint
pnpm run test
pnpm run build
