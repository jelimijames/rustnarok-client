#!/usr/bin/env bash
# Builds the client for a browser into target/web (page, script, wasm); rustnarok-web serves it.
# Needs the WASI SDK (Lua's C) at WASI_SDK_PATH, wasm-bindgen of Cargo.lock's version on the PATH or in WEB_TOOLS/bin,
# and `rustup target add wasm32-unknown-unknown`.
set -euo pipefail
cd "$(dirname "$0")/.."
: "${WEB_TOOLS:=../dev/web-tools}"
WEB_TOOLS=$(cd "$WEB_TOOLS" && (pwd -W 2>/dev/null || pwd))
sdk="${WASI_SDK_PATH:-$(ls -d "$WEB_TOOLS"/wasi-sdk-* | tail -1)}"
lib="$sdk/share/wasi-sysroot/lib/wasm32-wasip1"
export CC_wasm32_unknown_unknown="$sdk/bin/clang" AR_wasm32_unknown_unknown="$sdk/bin/llvm-ar"
export CFLAGS_wasm32_unknown_unknown="--target=wasm32-wasip1"
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUSTFLAGS="-Lnative=$lib/eh -Lnative=$lib -lstatic=unwind -lstatic=wasi-emulated-process-clocks -lstatic=c"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/wasm}"
[ "${1:-}" = check ] && exec cargo check --release --target wasm32-unknown-unknown --bin rustnarok-client
cargo build --release --target wasm32-unknown-unknown --bin rustnarok-client
mkdir -p target/web
"$WEB_TOOLS/bin/wasm-bindgen" --target web --no-typescript --out-dir target/web --out-name client \
    "$CARGO_TARGET_DIR/wasm32-unknown-unknown/release/rustnarok-client.wasm"
cp web/* target/web/
ls -la target/web
