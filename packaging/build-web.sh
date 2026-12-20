#!/usr/bin/env bash
# Copyright (C) 2026 Tiziano Bacocco
# SPDX-License-Identifier: GPL-3.0-or-later
# Build the RustLobby WASM web app and all downloadable extension/native-host
# artifacts. Output: dist/web/ and dist/rustlobby-web-<version>.zip.
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"
VERSION="${VERSION:-$(awk -F'"' '/^version = / { print $2; exit }' Cargo.toml)}"
DIST_WEB="$ROOT_DIR/dist/web"
BUILD_DIR="$ROOT_DIR/target/web-build"

# Ensure wasm-bindgen CLI matching Cargo.lock is available.
WB_VER="$(awk '/^name = "wasm-bindgen"$/ { getline; gsub(/version = |"/, "", $0); print $0; exit }' Cargo.lock)"
WB_BIN="${WASM_BINDGEN:-}"
if [[ -z "$WB_BIN" || ! -x "$WB_BIN" ]]; then
    if command -v wasm-bindgen >/dev/null 2>&1; then
        WB_BIN="$(command -v wasm-bindgen)"
    else
        mkdir -p "$ROOT_DIR/target/tools"
        WB_BIN="$ROOT_DIR/target/tools/wasm-bindgen"
        if [[ ! -x "$WB_BIN" ]]; then
            TAR="$ROOT_DIR/target/tools/wasm-bindgen-${WB_VER}.tar.gz"
            URL="https://github.com/rustwasm/wasm-bindgen/releases/download/${WB_VER}/wasm-bindgen-${WB_VER}-x86_64-unknown-linux-musl.tar.gz"
            echo "Downloading wasm-bindgen ${WB_VER}..." >&2
            curl -fsSL "$URL" -o "$TAR"
            tar -xzf "$TAR" -C "$ROOT_DIR/target/tools"
            cp "$ROOT_DIR/target/tools/wasm-bindgen-${WB_VER}-x86_64-unknown-linux-musl/wasm-bindgen" "$WB_BIN"
            chmod +x "$WB_BIN"
        fi
    fi
fi

rustup target add wasm32-unknown-unknown >/dev/null 2>&1 || true
cargo build --release --locked --target wasm32-unknown-unknown --bin rustlobby-web

# Build Linux native host (used by the extension on this platform).
if [[ "$(uname -s)" == "Linux" ]]; then
    cargo build --release --locked -p rustlobby-native-host --bin rustlobby-native-host
fi

rm -rf "$DIST_WEB" "$BUILD_DIR"
mkdir -p "$DIST_WEB/extensions" "$DIST_WEB/native" "$BUILD_DIR/extensions/chromium" "$BUILD_DIR/extensions/firefox"

"$WB_BIN" --target web \
    --out-dir "$DIST_WEB" \
    --out-name rustlobby-web \
    "$ROOT_DIR/target/wasm32-unknown-unknown/release/rustlobby-web.wasm"

cp crates/gui/web/index.html "$DIST_WEB/index.html"
cp packaging/icons/rustlobby-128.png "$DIST_WEB/icon.png"

# Extension zips.
cp extension/chromium/manifest.json extension/chromium/background.js extension/chromium/content.js extension/chromium/icon*.png "$BUILD_DIR/extensions/chromium/"
cp extension/firefox/manifest.json extension/firefox/background.js extension/firefox/content.js extension/firefox/icon*.png "$BUILD_DIR/extensions/firefox/"
(cd "$BUILD_DIR/extensions/chromium" && zip -q -r "$DIST_WEB/extensions/rustlobby-chromium-extension.zip" .)
(cd "$BUILD_DIR/extensions/firefox" && zip -q -r "$DIST_WEB/extensions/rustlobby-firefox-extension.zip" .)

# Native host package (Linux x86_64).
if [[ -x "$ROOT_DIR/target/release/rustlobby-native-host" ]]; then
    NATIVE_DIR="$BUILD_DIR/native"
    mkdir -p "$NATIVE_DIR"
    cp "$ROOT_DIR/target/release/rustlobby-native-host" "$NATIVE_DIR/"
    cp extension/native/install-native-host.sh "$NATIVE_DIR/"
    cp extension/native/com.rustlobby.bridge.chromium.json extension/native/com.rustlobby.bridge.firefox.json "$NATIVE_DIR/"
    cat > "$NATIVE_DIR/README.txt" <<'TXT'
RustLobby native host (Linux x86_64)
1. Extract this archive somewhere permanent.
2. Run ./install-native-host.sh
3. Reload the RustLobby browser extension and refresh the web app.
TXT
    mkdir -p "$DIST_WEB/native"
    cp "$NATIVE_DIR/install-native-host.sh" "$DIST_WEB/native/"
    cp "$NATIVE_DIR/README.txt" "$DIST_WEB/native/"
    cp "$NATIVE_DIR"/com.rustlobby.bridge.*.json "$DIST_WEB/native/"
    tar -C "$NATIVE_DIR" -czf "$DIST_WEB/native/rustlobby-native-host-linux-x86_64.tar.gz" \
        rustlobby-native-host install-native-host.sh com.rustlobby.bridge.chromium.json com.rustlobby.bridge.firefox.json README.txt
fi

# Deployable zip (index.html at zip root).
rm -f "$ROOT_DIR/dist/rustlobby-web-${VERSION}.zip"
(cd "$DIST_WEB" && zip -q -r "$ROOT_DIR/dist/rustlobby-web-${VERSION}.zip" .)
echo "$ROOT_DIR/dist/rustlobby-web-${VERSION}.zip"
