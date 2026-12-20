#!/usr/bin/env bash
# Install the RustLobby native messaging host for Chromium/Chrome/Brave/Edge/Vivaldi and Firefox.
set -euo pipefail
DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
HOST="$DIR/rustlobby-native-host"
if [[ "$(uname -s)" == "MINGW"* || "$(uname -s)" == "MSYS"* || "$(uname -s)" == "CYGWIN"* ]]; then
    exec cmd //c "$(cygpath -w "$DIR/install-native-host.bat" 2>/dev/null || echo "$DIR/install-native-host.bat")"
fi
if [[ ! -x "$HOST" ]]; then
    echo "Missing executable: $HOST" >&2
    echo "Put rustlobby-native-host next to this script (or chmod +x it)." >&2
    exit 1
fi
chmod +x "$HOST"
install_manifest() {
    local template="$1" target="$2"
    mkdir -p "$(dirname "$target")"
    if command -v python3 >/dev/null 2>&1; then
        python3 -c 'import json,sys; tpl,out,host=sys.argv[1:4]; d=json.load(open(tpl)); d["path"]=host; open(out,"w").write(json.dumps(d,indent=2)+"\n")' "$template" "$target" "$HOST"
    else
        local escaped="${HOST//\\/\\\\}"
        escaped="${escaped//&/\\&}"
        sed "s|__NATIVE_HOST_PATH__|$escaped|g" "$template" > "$target"
    fi
    echo "Installed $target"
}
BROWSER_DIRS=(
    "$HOME/.config/google-chrome/NativeMessagingHosts"
    "$HOME/.config/chromium/NativeMessagingHosts"
    "$HOME/.config/BraveSoftware/Brave-Browser/NativeMessagingHosts"
    "$HOME/.config/microsoft-edge/NativeMessagingHosts"
    "$HOME/.config/vivaldi/NativeMessagingHosts"
    "$HOME/.var/app/com.google.Chrome/config/google-chrome/NativeMessagingHosts"
    "$HOME/.var/app/org.chromium.Chromium/config/chromium/NativeMessagingHosts"
    "$HOME/snap/chromium/current/.config/chromium/NativeMessagingHosts"
)
for d in "${BROWSER_DIRS[@]}"; do
    install_manifest "$DIR/com.rustlobby.bridge.chromium.json" "$d/com.rustlobby.bridge.json"
done
install_manifest "$DIR/com.rustlobby.bridge.firefox.json" \
    "$HOME/.mozilla/native-messaging-hosts/com.rustlobby.bridge.json"
if [[ "$(uname -s)" == "Darwin" ]]; then
    install_manifest "$DIR/com.rustlobby.bridge.chromium.json" \
        "$HOME/Library/Application Support/Google/Chrome/NativeMessagingHosts/com.rustlobby.bridge.json"
    install_manifest "$DIR/com.rustlobby.bridge.chromium.json" \
        "$HOME/Library/Application Support/Chromium/NativeMessagingHosts/com.rustlobby.bridge.json"
    install_manifest "$DIR/com.rustlobby.bridge.firefox.json" \
        "$HOME/Library/Application Support/Mozilla/NativeMessagingHosts/com.rustlobby.bridge.json"
fi
echo "RustLobby native host installed. Reload the browser extension and refresh the RustLobby web app."
echo "Chromium extension ID expected: longcafgffpddodagnfibhbklgmmkpbe"
