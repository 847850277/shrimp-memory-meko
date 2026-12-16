#!/usr/bin/env bash
# Install the collector without changing agent configuration or other binaries.
set -euo pipefail
cd "$(dirname "$0")/.."
destination="${MEKO_BIN_DIR:-$HOME/.local/bin}"
cargo build --locked --release --bin meko-bin
mkdir -p "$destination"
binary="$destination/meko-bin"
if [[ -e "$binary" || -L "$binary" ]]; then
    [[ -f "$binary" && ! -L "$binary" ]] || { echo "Refusing a symlink or non-file destination" >&2; exit 1; }
    if ! cmp -s "${CARGO_TARGET_DIR:-target}/release/meko-bin" "$binary"; then
        cp -p -- "$binary" "$binary.bak.$(date +%Y%m%d-%H%M%S).$$"
    fi
fi
tmp="$(mktemp "$destination/.meko-bin.XXXXXXXX")"
trap 'unlink "$tmp" 2>/dev/null || true' EXIT
install -m 755 "${CARGO_TARGET_DIR:-target}/release/meko-bin" "$tmp"
mv -f -- "$tmp" "$binary"
"$binary" --version
printf 'Installed %s\n' "$binary"
