#!/usr/bin/env bash
# Build the WebAssembly module of crates/browser into target/browser-module.
set -euo pipefail

name=xila_tools_browser
output=target/browser-module
archive=target/xila-tools-browser.tar.gz

# The small form of SHA-256: the serial port is slower than it.
# The module must not depend on the directories of the computer that builds it.
export RUSTFLAGS="${RUSTFLAGS:-} --cfg sha2_backend_soft=\"compact\" --remap-path-prefix=$PWD=tools --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo --remap-path-prefix=$(rustc --print sysroot)=rust"
cargo build --locked --package xila-tools-browser --target wasm32-unknown-unknown --profile browser
wasm-bindgen --target web --remove-name-section --remove-producers-section \
  --out-dir "$output" --out-name "$name" \
  "target/wasm32-unknown-unknown/browser/$name.wasm"
wasm-opt -Oz "$output/${name}_bg.wasm" -o "$output/${name}_bg.wasm"
cp LICENSE "$output/"

# The same sources give the same archive.
tar --create --sort=name --mtime=@0 --owner=0 --group=0 --numeric-owner --mode=u=rwX,go=rX \
  --directory "$output" . | gzip --best --no-name > "$archive"
(cd target && sha256sum xila-tools-browser.tar.gz > xila-tools-browser.tar.gz.sha256)

echo "$archive: $(wc -c < "$archive") bytes"
echo "module: $(wc -c < "$output/${name}_bg.wasm") bytes, $(gzip --best --stdout "$output/${name}_bg.wasm" | wc -c) bytes with gzip"
