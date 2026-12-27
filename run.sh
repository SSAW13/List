#!/bin/sh
set -eu
dir=$(dirname "$(realpath "$0")")
(
    cd "$dir"
    cargo xtask prepare
    cargo build --locked --release --target-dir target
)
cp "$dir/runtime/libpdfium.so" "$dir/target/release/"
exec "$dir/target/release/list-viewer" "$@"
