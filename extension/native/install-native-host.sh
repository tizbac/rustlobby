#!/usr/bin/env bash
# Install the RustLobby native messaging host for Chromium and Firefox.
set -euo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
HOST="$DIR/rustlobby-native-host"
if [[ ! -x "$HOST" ]]; then
    echo "Missing executable: $HOST" >&2
    echo "Put rustlobby-native-host next to this script." >&2
    exit 1
fi
chmod +x "$HOST"
install_manifest() {
    local template="$1" target="$2"
    mkdir -p "$(dirname "$target")"
    sed "s|__NATIVE_HOST_PATH__|$HOST|g" "$template" > "$target"
    echo "Installed $target"
}
install_manifest "$DIR/com.rustlobby.bridge.chromium.json" \
    "$HOME/.config/google-chrome/NativeMessagingHosts/com.rustlobby.bridge.json"
install_manifest "$DIR/com.rustlobby.bridge.chromium.json" \
    "$HOME/.config/chromium/NativeMessagingHosts/com.rustlobby.bridge.json"
install_manifest "$DIR/com.rustlobby.bridge.firefox.json" \
    "$HOME/.mozilla/native-messaging-hosts/com.rustlobby.bridge.json"
echo "RustLobby native host installed. Reload the browser extension and refresh the RustLobby web app."
