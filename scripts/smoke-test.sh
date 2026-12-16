#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT"

MARKER="${MARKER:-init started}"
TIMEOUT="${TIMEOUT:-120}"   # seconds; generous because CI may fall back to TCG
LOG="$(mktemp)"

[ -f disk.img ] || truncate -s 64M disk.img

./scripts/build-user.sh || exit 1
cargo build --release --locked || exit 1

PLANE9_HEADLESS=1 target/release/basic bios >"$LOG" 2>&1 &
PID=$!

cleanup() {
    kill "$PID" 2>/dev/null
    pkill -f qemu-system-x86_64 2>/dev/null   # CI only: kills any QEMU on the machine
    rm -f "$LOG"
}
trap cleanup EXIT

for ((i = 0; i < TIMEOUT; i++)); do
    if grep -qF "$MARKER" "$LOG"; then
        echo "smoke test passed after ${i}s"
        exit 0
    fi
    if grep -qi "panic" "$LOG"; then
        echo "kernel panicked:"; cat "$LOG"; exit 1
    fi
    if ! kill -0 "$PID" 2>/dev/null; then
        echo "qemu exited early:"; cat "$LOG"; exit 1
    fi
    sleep 1
done

echo "timed out waiting for '$MARKER':"; cat "$LOG"
exit 1