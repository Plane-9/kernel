#!/usr/bin/env bash
# Creates a bare ext4 image (no partition table) for plane9.
#
#   scripts/make-disk.sh                       # disk.img, 64M
#   scripts/make-disk.sh -d some/dir -o x.img  # populate from your own directory
#   scripts/make-disk.sh --fixture             # small deterministic image for ext4 tests
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"

OUT="$ROOT/disk.img"
SIZE="64M"
BLOCK_SIZE=4096
LABEL="plane9"
SRC=""
FIXTURE=0

usage() {
    cat <<EOF
Usage: $0 [-o image] [-s size] [-b block_size] [-d dir] [-l label] [--fixture]

  -o  output image          (default: disk.img)
  -s  image size            (default: 64M)
  -b  ext4 block size       (1024, 2048 or 4096; default: 4096)
  -d  directory to copy into the image root
  -l  volume label          (default: plane9)
  --fixture  1M, 1K blocks, fixed contents and timestamps
EOF
    exit "${1:-0}"
}

while [ $# -gt 0 ]; do
    case "$1" in
        -o) OUT="$2"; shift 2 ;;
        -s) SIZE="$2"; shift 2 ;;
        -b) BLOCK_SIZE="$2"; shift 2 ;;
        -d) SRC="$2"; shift 2 ;;
        -l) LABEL="$2"; shift 2 ;;
        --fixture) FIXTURE=1; shift ;;
        -h|--help) usage 0 ;;
        *) echo "unknown option: $1" >&2; usage 1 ;;
    esac
done

# Debian keeps e2fsprogs out of the PATH of ordinary users.
PATH="$PATH:/usr/sbin:/sbin"
command -v mke2fs >/dev/null || { echo "mke2fs not found (install e2fsprogs)" >&2; exit 1; }

STAGING="$(mktemp -d)"
trap 'rm -rf "$STAGING"' EXIT

# ---- contents ---------------------------------------------------------------

if [ "$FIXTURE" = 1 ]; then
    SIZE="1M"
    BLOCK_SIZE=1024
    SRC="$STAGING/root"
    mkdir -p "$SRC/dir/sub" "$SRC/many"
    printf 'hello ext4\n' > "$SRC/hello.txt"
    : > "$SRC/empty"
    # Spans several blocks, and with non-repeating content so offset bugs show up.
    seq 1 20000 > "$SRC/big.txt"
    printf 'nested\n' > "$SRC/dir/sub/file.txt"
    ln -s hello.txt "$SRC/fast-link"                       # target < 60 bytes: stored in the inode
    ln -s "$(printf 'd/%.0s' $(seq 1 40))target" "$SRC/slow-link"  # >= 60 bytes: stored in a block
    # Enough entries to overflow one directory block.
    for i in $(seq 1 200); do : > "$SRC/many/file_$(printf '%03d' "$i")"; done
    # Deterministic output: same inputs give the same bytes.
    export E2FSPROGS_FAKE_TIME=1700000000
    touch -h -d @1700000000 -r /dev/null "$SRC" 2>/dev/null || true
    find "$SRC" -exec touch -h -d @1700000000 {} +
elif [ -z "$SRC" ]; then
    SRC="$STAGING/root"
    mkdir -p "$SRC/bin"
    if [ -d "$ROOT/target/userbin" ] && [ -n "$(ls -A "$ROOT/target/userbin")" ]; then
        cp "$ROOT/target/userbin/"* "$SRC/bin/"
        chmod 755 "$SRC/bin/"*
    else
        echo "warning: target/userbin is empty; run scripts/build-user.sh first" >&2
    fi
    # Staged by install.sh of the userland repository.
    if compgen -G "$ROOT/target/services/*.toml" >/dev/null; then
        mkdir -p "$SRC/lib/sys9/services"
        install -m 644 "$ROOT/target/services/"*.toml "$SRC/lib/sys9/services/"
    else
        echo "warning: no services in target/services; run install.sh of the userland" >&2
    fi
fi

[ -d "$SRC" ] || { echo "not a directory: $SRC" >&2; exit 1; }

# ---- image ------------------------------------------------------------------

rm -f "$OUT"
truncate -s "$SIZE" "$OUT"

# Features are chosen for what the read-only driver supports:
#   ^has_journal   no journal, so the image never needs recovery
#   ^metadata_csum checksums are not verified yet
#   ^resize_inode  no reserved GDT blocks to reason about
#   ^dir_index     plain linear directories (htree would also work, it is just slower)
#   ^huge_file     file sizes stay in plain 32-bit units
#   extent, filetype, flex_bg, 64bit  are on by default and are what the driver implements
MKE2FS_ARGS=(
    -t ext4
    -b "$BLOCK_SIZE"
    -L "$LABEL"
    -O ^has_journal,^metadata_csum,^resize_inode,^dir_index,^huge_file
    -m 0                      # no reserved blocks
    -E "root_owner=0:0"
    -d "$SRC"
)
if [ "$FIXTURE" = 1 ]; then
    # Fixed UUID and hash seed so the fixture is reproducible.
    MKE2FS_ARGS+=(-U 11111111-2222-3333-4444-555555555555 -E "hash_seed=11111111-2222-3333-4444-555555555555")
fi

mke2fs -q -F "${MKE2FS_ARGS[@]}" "$OUT"

if [ "$FIXTURE" = 0 ]; then
    # `-d` keeps the owners of the host, whose uid may be that of some user of the image.
    find "$SRC" -mindepth 1 -printf 'sif "/%P" uid 0\nsif "/%P" gid 0\n' |
        debugfs -w -f - "$OUT" >/dev/null 2>&1
fi

# ---- verify -----------------------------------------------------------------

if command -v e2fsck >/dev/null; then
    e2fsck -fn "$OUT" >/dev/null || { echo "e2fsck found problems in $OUT" >&2; exit 1; }
fi
if command -v dumpe2fs >/dev/null; then
    echo "features: $(dumpe2fs -h "$OUT" 2>/dev/null | sed -n 's/^Filesystem features: *//p')"
fi
echo "created $OUT ($SIZE, ${BLOCK_SIZE}-byte blocks)"