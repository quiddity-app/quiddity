#!/bin/sh
# Builds the graph replica (crates/wasm) and its JavaScript bindings into
# lib/wasm, which is generated and not committed. Needs the wasm32 target and
# a wasm-bindgen CLI matching the crate's version.
#
# With QUIDDITY_WASM_PREBUILT set, builds nothing and only checks that lib/wasm
# is there: CI compiles the replica once, in its `wasm` job, and the jobs that
# use it unpack that instead.
set -eu
cd "$(dirname "$0")/../../.."
if [ -n "${QUIDDITY_WASM_PREBUILT:-}" ]; then
  test -f apps/ui/lib/wasm/quiddity_wasm.js || {
    echo "QUIDDITY_WASM_PREBUILT is set but apps/ui/lib/wasm has no build" >&2
    exit 1
  }
  exit 0
fi
cargo build --locked -p quiddity-wasm --target wasm32-unknown-unknown --release
wasm-bindgen --target web --out-dir apps/ui/lib/wasm --out-name quiddity_wasm \
  target/wasm32-unknown-unknown/release/quiddity_wasm.wasm
