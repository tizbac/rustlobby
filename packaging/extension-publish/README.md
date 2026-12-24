# Distributing the RustLobby browser extension

The extension lets the hosted RustLobby web app talk to the native host
(lobby TCP, UnitSync, downloads, game launch). Users should not have to
enable browser *developer mode* to install it. There are two supported
distribution paths per browser:

## Firefox (release channel)

Firefox only accepts **signed** add-ons in release builds.

1. Build the unsigned package:
   `./packaging/build-extensions.sh` → `dist/extensions/rustlobby-firefox-store.zip`.
2. Sign it with an AMO (addons.mozilla.org) API key:
   ```sh
   AMO_API_KEY=... AMO_API_SECRET=... ./packaging/build-extensions.sh
   ```
   (`web-ext sign` is used under the hood; channel `unlisted` or `listed`).
   The signed `.xpi` lands in `dist/extensions/`.
3. Ship the signed `.xpi` (release assets / your download page) or list it on
   AMO. Users install it via `about:addons` → ⚙ → *Install Add-on From File…*
   (signed files install fine in release Firefox) or directly from the AMO
   listing. No developer mode required.

The add-on id is fixed (`rustlobby@tizbac.github.io`) so the native host's
`allowed_extensions` keeps matching.

## Chromium

Chromium stable refuses off-store CRX/unpacked installs outside developer
mode. Options, in order of preference:

1. **Chrome Web Store**: upload `dist/extensions/rustlobby-chromium-store.zip`
   (listed or unlisted). Users install from the store link — no dev mode.
2. **Enterprise policy** (self-hosted, for managed machines): publish
   `rustlobby-chromium-store.zip` plus `packaging/extension-publish/updates.xml`
   to your host, then deploy `packaging/extension-publish/chrome-policy.json`
   (e.g. via `/etc/opt/chrome/policies/managed/` or Windows GPO). This force-
   installs the extension with the fixed id
   `longcafgffpddodagnfibhbklgmmkpbe`, which the native host allows.
3. Developer mode / `--load-extension` remains possible for tinkering but is
   not required for any of the above.

## Notes

- The store zips deliberately contain **no native host binaries**; the native
  messaging host is installed separately (see `dist/native/` or the extension
  self-install bundle produced by `packaging/build-web.sh`).
- If the extension is present but the native host is not, the web app still
  connects to the lobby over the extension's socket relay (plaintext servers);
  UnitSync, downloads and game launch stay disabled until the native host is
  installed.