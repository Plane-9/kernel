#!/usr/bin/env bash
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
PROGRAMS="$ROOT/usr/programs"
TARGET="x86_64-unknown-none"
PROFILE="${PROFILE:-release}"
OUT="$ROOT/target/userbin"

export CARGO_TARGET_DIR="$ROOT/target/user"

if [ "$PROFILE" = "release" ]; then PROFILE_FLAG="--release"; else PROFILE_FLAG=""; fi

mkdir -p "$OUT"
rm -f "$OUT"/*

for dir in "$PROGRAMS"/*/; do
    [ -f "$dir/Cargo.toml" ] || continue

    name="$(sed -n 's/^name *= *"\(.*\)"/\1/p' "$dir/Cargo.toml" | head -n1)"
    echo "==> $name"

    (cd "$dir" && cargo build $PROFILE_FLAG --target "$TARGET")
    cp "$CARGO_TARGET_DIR/$TARGET/$PROFILE/$name" "$OUT/$name"
done

echo "built: $(ls "$OUT" | tr '\n' ' ')"