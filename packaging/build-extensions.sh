#!/usr/bin/env bash
# Build store-ready RustLobby extension packages.
#
# These zips are meant for distribution channels that do NOT require the user
# to enable browser developer mode:
#   * Firefox: a signed .xpi (via AMO / `web-ext sign`) installs in release
#     Firefox through about:addons -> "Install Add-on From File...".
#   * Chromium: upload to the Chrome Web Store (or push via enterprise policy
#     with the update manifest template in packaging/extension-publish/).
#
# The self-install bundles (which also carry the native host installer) are
# built separately by packaging/build-web.sh.
set -euo pipefail

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
DIST="$ROOT/dist/extensions"
BUILD="$ROOT/dist/_ext_build"

rm -rf "$BUILD"
mkdir -p "$BUILD/chromium" "$BUILD/firefox" "$DIST"

cp "$ROOT/extension/chromium/manifest.json" \
   "$ROOT/extension/chromium/background.js" \
   "$ROOT/extension/chromium/content.js" \
   "$ROOT/extension/chromium/icon16.png" \
   "$ROOT/extension/chromium/icon48.png" \
   "$ROOT/extension/chromium/icon128.png" "$BUILD/chromium/"
cp "$ROOT/extension/firefox/manifest.json" \
   "$ROOT/extension/firefox/background.js" \
   "$ROOT/extension/firefox/content.js" \
   "$ROOT/extension/firefox/icon16.png" \
   "$ROOT/extension/firefox/icon48.png" \
   "$ROOT/extension/firefox/icon128.png" "$BUILD/firefox/"

(cd "$BUILD/chromium" && zip -q -r -X "$DIST/rustlobby-chromium-store.zip" .)
(cd "$BUILD/firefox" && zip -q -r -X "$DIST/rustlobby-firefox-store.zip" .)

VERSION="$(grep -m1 '"version"' "$ROOT/extension/chromium/manifest.json" | sed -E 's/.*"version": *"([^"]+)".*/\1/')"

# Signed Firefox add-on (installable in release Firefox without dev mode).
if command -v npx >/dev/null 2>&1 && [[ -n "${AMO_API_KEY:-}" && -n "${AMO_API_SECRET:-}" ]]; then
    (cd "$BUILD/firefox" && npx --yes web-ext sign \
        --channel=unlisted \
        --api-key="$AMO_API_KEY" \
        --api-secret="$AMO_API_SECRET" \
        --artifacts-dir="$DIST" \
        --ignore-files=".*")
    echo "signed firefox xpi written to $DIST"
else
    echo "note: set AMO_API_KEY/AMO_API_SECRET (or use 'npx web-ext sign') to produce a signed firefox .xpi"
fi

# Enterprise-policy update manifest template (Chromium, self-hosted CRX/update).
mkdir -p "$ROOT/packaging/extension-publish"
cat > "$ROOT/packaging/extension-publish/updates.xml" <<XML
<?xml version='1.0' encoding='UTF-8'?>
<gupdate xmlns='http://www.google.com/update2/response' protocol='2.0'>
  <app appid='longcafgffpddodagnfibhbklgmmkpbe'>
    <updatecheck codebase='https://YOUR-HOST/rustlobby-chromium-store.zip' version='$VERSION'/>
  </app>
</gupdate>
XML

echo "built:"
ls -la "$DIST"