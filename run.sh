#!/bin/sh
set -eu
dir=$(dirname "$(realpath "$0")")
if [ ! -f "$dir/runtime/libpdfium.so" ]; then
    python3 "$dir/scripts/package.py"
fi
cargo build --manifest-path "$dir/Cargo.toml" --locked --release
cp "$dir/runtime/libpdfium.so" "$dir/target/release/"
exec "$dir/target/release/list-viewer" "$@"
