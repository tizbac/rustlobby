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
# Cross-compile the Windows native host when the mingw toolchain is available.
WIN_HOST_BIN=""
if [[ "$(uname -s)" == "Linux" ]] && command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then
    rustup target add x86_64-pc-windows-gnu >/dev/null 2>&1 || true
    if CARGO_TARGET_X86_64_PC_WINDOWS_GNU_LINKER=x86_64-w64-mingw32-gcc \
        cargo build --release --locked --target x86_64-pc-windows-gnu \
            -p rustlobby-native-host --bin rustlobby-native-host; then
        WIN_HOST_BIN="$ROOT_DIR/target/x86_64-pc-windows-gnu/release/rustlobby-native-host.exe"
    fi
fi

rm -rf "$DIST_WEB" "$BUILD_DIR"
mkdir -p "$DIST_WEB/extensions" "$DIST_WEB/native" "$BUILD_DIR/extensions/chromium" "$BUILD_DIR/extensions/firefox"

"$WB_BIN" --target web \
    --out-dir "$DIST_WEB" \
    --out-name rustlobby-web \
    "$ROOT_DIR/target/wasm32-unknown-unknown/release/rustlobby-web.wasm"

cp crates/gui/web/index.html "$DIST_WEB/index.html"
cp packaging/icons/rustlobby-128.png "$DIST_WEB/icon.png"

# Extension source files.
cp extension/chromium/manifest.json extension/chromium/background.js extension/chromium/content.js extension/chromium/icon*.png "$BUILD_DIR/extensions/chromium/"
cp extension/firefox/manifest.json extension/firefox/background.js extension/firefox/content.js extension/firefox/icon*.png "$BUILD_DIR/extensions/firefox/"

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
    tar -C "$NATIVE_DIR" -czf "$DIST_WEB/native/rustlobby-native-host-linux-x86_64.tar.gz" \
        rustlobby-native-host install-native-host.sh com.rustlobby.bridge.chromium.json com.rustlobby.bridge.firefox.json README.txt
    for extdir in "$BUILD_DIR/extensions/chromium" "$BUILD_DIR/extensions/firefox"; do
        mkdir -p "$extdir/native-host"
        cp "$NATIVE_DIR/rustlobby-native-host" "$NATIVE_DIR/install-native-host.sh" \
           "$NATIVE_DIR"/com.rustlobby.bridge.*.json "$NATIVE_DIR/README.txt" "$extdir/native-host/"
    done
fi

# Native host package (Windows x86_64, cross-compiled when available).
if [[ -n "$WIN_HOST_BIN" && -f "$WIN_HOST_BIN" ]]; then
    WIN_DIR="$BUILD_DIR/native-win"
    mkdir -p "$WIN_DIR"
    cp "$WIN_HOST_BIN" "$WIN_DIR/rustlobby-native-host.exe"
    cp extension/native/install-native-host.ps1 extension/native/install-native-host.bat extension/native/README-windows.txt "$WIN_DIR/"
    cp extension/native/com.rustlobby.bridge.chromium.json "$WIN_DIR/com.rustlobby.bridge.chromium.template.json"
    cp extension/native/com.rustlobby.bridge.firefox.json "$WIN_DIR/com.rustlobby.bridge.firefox.template.json"
    mkdir -p "$DIST_WEB/native"
    cp "$WIN_DIR/install-native-host.ps1" "$WIN_DIR/install-native-host.bat" "$WIN_DIR/README-windows.txt" "$DIST_WEB/native/"
    (cd "$WIN_DIR" && zip -q -r "$DIST_WEB/native/rustlobby-native-host-windows-x86_64.zip" .)
    for extdir in "$BUILD_DIR/extensions/chromium" "$BUILD_DIR/extensions/firefox"; do
        mkdir -p "$extdir/native-host"
        cp "$WIN_DIR/install-native-host.ps1" "$WIN_DIR/install-native-host.bat" "$WIN_DIR/README-windows.txt" \
           "$WIN_DIR/rustlobby-native-host.exe" "$WIN_DIR"/com.rustlobby.bridge.*.template.json "$extdir/native-host/"
    done
fi

# Extension zips (include bundled native-host folder).
(cd "$BUILD_DIR/extensions/chromium" && zip -q -r "$DIST_WEB/extensions/rustlobby-chromium-extension.zip" .)
(cd "$BUILD_DIR/extensions/firefox" && zip -q -r "$DIST_WEB/extensions/rustlobby-firefox-extension.zip" .)

# Deployable zip (index.html at zip root).
rm -f "$ROOT_DIR/dist/rustlobby-web-${VERSION}.zip"
(cd "$DIST_WEB" && zip -q -r "$ROOT_DIR/dist/rustlobby-web-${VERSION}.zip" .)
echo "$ROOT_DIR/dist/rustlobby-web-${VERSION}.zip"
