#!/bin/sh
set -ex
MODE=${1:---release}
BABEL="npx babel --config-file ./.babelrc"

rm -rf dist
wasm-pack build . --no-typescript --no-pack --out-dir dist/modern $MODE --target web
$BABEL src/bridge.js --out-file dist/bridge.js

if [ "$MODE" = --release ]; then
    # Build without newer wasm features for older browsers (Chromium 63+).
    # Rust's std is rebuilt because the precompiled one uses them, RUSTC_BOOTSTRAP allows that on stable.
    RUSTC_BOOTSTRAP=1 RUSTFLAGS="-Ctarget-cpu=mvp" CARGO_TARGET_DIR=../target/legacy \
        wasm-pack build . --no-typescript --no-pack --out-dir dist/legacy --release --target web -Zbuild-std=std,panic_abort
    if grep -q externref dist/legacy/stremio_core_web.js; then exit 1; fi

    # Older browsers don't reliably report that a buffer was detached, so detect memory growth by comparing the buffers instead
    sed -i.bak \
        -e 's/cachedDataViewMemory0\.buffer\.detached === true || (cachedDataViewMemory0\.buffer\.detached === undefined && \(.*\)))/\1)/' \
        -e 's/cachedUint8ArrayMemory0\.byteLength === 0/cachedUint8ArrayMemory0.buffer !== wasm.memory.buffer/' \
        dist/legacy/stremio_core_web.js
    rm -f dist/legacy/stremio_core_web.js.bak

    if grep -qE '\.detached|byteLength === 0' dist/legacy/stremio_core_web.js; then exit 1; fi
fi

for build in dist/*/; do
    $BABEL "${build}stremio_core_web.js" --out-file "${build}stremio_core_web.js"
    $BABEL src/downloads.js --out-file "${build}downloads.js"
    $BABEL src/worker.js --out-file "${build}worker.js"
    # wasm-pack ignores everything in its output, which would leave it out of the npm package
    rm -f "$build.gitignore"
done
