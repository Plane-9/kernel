#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
TARGET="x86_64-unknown-none"
PROFILE="${PROFILE:-release}"
OUT="$ROOT/target/userbin"

export CARGO_TARGET_DIR="$ROOT/target/user"
flag=""; [ "$PROFILE" = "release" ] && flag="--release"

cd "$ROOT/usr"
cargo build $flag --locked --target "$TARGET" --workspace

# Not emptied: the programs of the userland repository are there too.
mkdir -p "$OUT"
for dir in programs/*/; do
    name="$(basename "$dir")"
    cp "$CARGO_TARGET_DIR/$TARGET/$PROFILE/$name" "$OUT/$name"
done