#!/usr/bin/env bash
# Boots the kernel without the userland repository and runs a command in it.
set -euo pipefail

cd "$(dirname "${BASH_SOURCE[0]}")/.."

TIMEOUT="${TIMEOUT:-120}"   # seconds; generous because CI may fall back to TCG

./scripts/build-user.sh
cargo run --release --locked -- bios -T headless --timeout "$TIMEOUT" -C 'echo hello'
