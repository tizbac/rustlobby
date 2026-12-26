#!/usr/bin/env bash
# Copyright (C) 2026 Tiziano Bacocco
# SPDX-License-Identifier: GPL-3.0-or-later
#
# Build a Debian/Ubuntu .deb package for RustLobby.
#
# Usage:
#   ./packaging/build-deb.sh
# Environment:
#   VERSION=0.0.1          package version (defaults to workspace version)
#   REVISION=1             Debian revision
#   DEB_VARIANT=debian13   optional suffix for the output filename
#   OUT_DIR=dist           output directory
#   RUSTLOBBY_BIN=...      prebuilt release binary
set -euo pipefail

ROOT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$ROOT_DIR"

PACKAGE="rustlobby"
ARCH="${ARCH:-$(dpkg --print-architecture 2>/dev/null || echo amd64)}"
VERSION="${VERSION:-$(awk -F'"' '/^version = / { print $2; exit }' Cargo.toml)}"
REVISION="${REVISION:-1}"
FULL_VERSION="${VERSION}-${REVISION}${DEB_VERSION_SUFFIX:-}"
OUT_DIR="${OUT_DIR:-$ROOT_DIR/dist}"
BIN="${RUSTLOBBY_BIN:-$ROOT_DIR/target/release/rustlobby}"

if [[ ! -x "$BIN" ]]; then
    echo "Release binary not found at $BIN; building..." >&2
    cargo build --release --locked --bin rustlobby
fi

mkdir -p "$OUT_DIR"
STAGE="$(mktemp -d)"
trap 'rm -rf "$STAGE"' EXIT

install -Dm755 "$BIN" "$STAGE/usr/bin/rustlobby"
install -Dm644 packaging/rustlobby.desktop "$STAGE/usr/share/applications/rustlobby.desktop"
for size in 16 24 32 48 64 128 256 512; do
    install -Dm644 "packaging/icons/rustlobby-${size}.png" \
        "$STAGE/usr/share/icons/hicolor/${size}x${size}/apps/rustlobby.png"
done
install -Dm644 packaging/icons/rustlobby.svg \
    "$STAGE/usr/share/icons/hicolor/scalable/apps/rustlobby.svg"
install -Dm644 LICENSE "$STAGE/usr/share/doc/$PACKAGE/copyright"

INSTALLED_SIZE="$(du -sk "$STAGE/usr" | awk '{print $1}')"
mkdir -p "$STAGE/DEBIAN"
cat > "$STAGE/DEBIAN/control" <<CONTROL
Package: $PACKAGE
Version: $FULL_VERSION
Section: games
Priority: optional
Architecture: $ARCH
Maintainer: Tiziano Bacocco <tizbac2@gmail.com>
Installed-Size: $INSTALLED_SIZE
Depends: ${DEB_DEPENDS:-libc6, libgcc-s1, libdbus-1-3, libsystemd0, libcap2, libgl1, libegl1, libx11-6, libxcursor1, libxi6, libxrandr2, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0, libwayland-cursor0, libwayland-egl1, libxcb1}
Homepage: https://github.com/tizbac/rustlobby
Description: Spring RTS multiplayer lobby
 RustLobby is a modern Spring RTS lobby with chat, battles, map
 previews, battle room management and built-in downloads for maps,
 games and engines.
CONTROL

(cd "$STAGE" && find usr -type f -print0 | sort -z | xargs -0 md5sum > DEBIAN/md5sums)

VARIANT_SUFFIX=""
if [[ -n "${DEB_VARIANT:-}" ]]; then
    VARIANT_SUFFIX="_${DEB_VARIANT}"
fi
OUTPUT="$OUT_DIR/${PACKAGE}_${FULL_VERSION}${VARIANT_SUFFIX}_${ARCH}.deb"
dpkg-deb --root-owner-group -Zxz --build "$STAGE" "$OUTPUT" >/dev/null
echo "$OUTPUT"
