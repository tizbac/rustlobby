# RustLobby

A from-scratch Rust lobby client for Spring RTS, inspired by SpringLobby and
SkyLobby, with an egui (storytold apps) front-end, an isolated UnitSync worker
process, a direct in-process downloader (no `pr-downloader` subprocess) and a
self-contained, swappable protocol crate.

**License:** GPL-3.0-or-later — Copyright (C) 2026 Tiziano Bacocco (see `LICENSE`).

## Screenshots

![Login](docs/screenshots/login.png)

Login with server presets and STLS connection.

![Chat](docs/screenshots/chat.png)

Chat with channels, IRC colors and unread markers.

![Battle room](docs/screenshots/battle-room.png)

Battle room: map preview, player table, battle chat, script tags.

![Battles](docs/screenshots/battles.png)

Battle list with map previews and download buttons.

![Maps](docs/screenshots/maps.png)

Local map browser: minimaps, start positions, metal, wind.

![Games](docs/screenshots/games.png)

Local game browser: units grouped by faction with icons, health, DPS and builders.

![Unit model](docs/screenshots/unit-model.png)

Unit detail pane with a textured 3D model (3DO/S3O/DAE): drag to rotate, wheel to zoom.

![Tech tree](docs/screenshots/tech-tree.png)

Tech tree tabbed per faction, with left-to-right or top-down layout, full unit names, pan/zoom, "Fit all" and hover tooltips (build + morph links).

![Replays](docs/screenshots/replays.png)

Replay browser: engine/map/game per replay, watch with engine auto-download.

![Downloads](docs/screenshots/downloads.png)

Downloads: SpringFiles/Rapid search, progress, direct URL.

![UnitSync](docs/screenshots/unitsync.png)

Console: lobby protocol traffic and the isolated UnitSync worker (maps, games, units).

## Features

- **Login / accounts**
  - TCP lobby connection with Spring `STLS` StartTLS (needed by current uberserver to host battles)
  - Login (`LOGIN` with `base64(md5(password))`), registration, agreement confirmation, MOTD, server list/compflags
  - Login error/status feedback, automatic ping/RTT measurement, clean logout/disconnect
- **Chat**
  - Channels: join/leave, channel directory, topic display, user list with filter
  - Channel chat (`SAY`/`SAYEX`), battle chat, private messages (`SAYPRIVATE`/`SAYPRIVATEEX`)
  - `/me`, `/join`, `/leave`, `/msg`, `/topic`, `/away`, `/back`, `/ignore`, `/unignore`, `/friend`, `/unfriend`, `/ring`, `/whois`, `/changepassword`, `/ping`, `/quit`, `/raw`
  - **IRC coloring/formatting**: mIRC color codes (`\x03fg[,bg]`, 16-color palette, 99 reset), bold (`\x02`), italic (`\x1d`), underline (`\x1f`), strikethrough (`\x1e`), reverse (`\x16`), reset (`\x0f`), with input toolbar buttons
  - Monospace font for all chat messages, inputs and battle chat
  - Timestamps, per-user deterministic name colors (team colors in battle), unread markers, auto-open PM tabs, user context menu (PM/info/ignore/friend)
  - Autoscroll in all chats (channels/PMs/server messages/battle chat) via egui `stick_to_bottom(true)`: follows new messages while at the bottom and stays put if you scroll up
  - Literal `\n`/`\r\n` escapes in channel topics are decoded and displayed as real newlines
  - Optional "Save credentials" checkbox stores the password in the **system keyring** (Secret Service/Keychain/Credential Manager via the `keyring` crate), never in the JSON settings file
- **Battles**
  - Live battle list with filter, password field, battle details, host form
  - Hosting and joining battles, script password generation, `REQUESTBATTLESTATUS` auto-response
  - Battle list uses consistent fixed-width rows with per-battle map preview thumbnails and a detail panel with a larger map preview
  - Battle room: 4-tab map preview (Map with start-box overlay, Heightmap, Metalmap, 3D heightfield rendered from heightmap geometry + minimap texture with rotate/zoom), host can drag on the Map tab to draw start boxes; player table (team, ally, color palette, ready, play/spectate, handicap), bot add/remove/update, script tags/mod settings, start rectangles, host lock/map change, map-picking from UnitSync
  - Host controls: kick, ring, force team/ally/color, force spectator, handicap
  - Game launch from the Battle Room: writes `<spring-root>/script.txt` (players, teams, bots, start rects, restrictions, map/mod options, side names from UnitSync) and spawns the engine **detached** from the lobby (`setsid()` on Unix, `DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP` on Windows, stdio redirected to `rustlobby-spring.log`) so closing or crashing the lobby does not kill the running game. The lobby reports `MYSTATUS` ingame/back automatically. The host can launch immediately; non-host players wait until the host is in-game (the Launch button stays disabled until then).
  - Resource status in battle room (map/game/engine installed or missing) with direct download buttons
  - Missing map previews show a clickable download icon in the battle list, battle detail, host dialog and battle room (preview is shown when installed)
  - Missing games show a clickable "Download game" button in the battle list Game column and battle detail panel
  - Joining a battle automatically downloads a missing map and game/mod (SpringFiles map search; Rapid with SpringFiles fallback for games)
- **Single Player (local launch)**
  - Launch installed maps/games directly without a lobby, with optional skirmish bots
  - Bot setup: add/remove bots, choose AI from UnitSync (`AI/Skirmish` engine AIs and game Lua AIs with description tooltips), edit name, team, ally, side/faction, team color and handicap
  - Generated Spring script uses contiguous 0-based team/ally IDs (avoids `invalid Team.Allyteam in GameSetup script`) with `[TEAMn]`, `[ALLYTEAMn]` and `[AIn]` sections matching the player/bot setup
- **Isolated UnitSync**
  - `libunitsync.so` is **never loaded into the lobby process**
  - The lobby spawns a separate worker process (`rustlobby --unitsync-worker`, or `RUSTLOBBY_UNITSYNC_WORKER`) and talks JSON-lines over stdin/stdout
  - Worker crash is reported to the UI; the lobby stays alive and the worker is automatically restarted and the last library reloaded (with crash-loop protection)
  - Map list, game/mod list, map/game info and checksums (computed lazily on selection; initial load skips expensive checksums of every archive)
  - **Multiple installed engines** (`<spring-root>/engine/<name>` and `<spring-root>/engine/<platform>/<name>`), detected like SkyLobby via `spring-headless --sync-version` / `spring --version`; engines are listed in the UnitSync tab and host dialog and each can load its own `libunitsync.so`
  - Archive scan/cache problems (corrupt/unreadable/duplicate archives, failed cache reads/writes) reported by UnitSync are collected from its log and shown in Maps & Games plus a warning banner with a Show shortcut
  - Low free-space warning in the temp scratch directory (below 1 GiB on Unix) warns before UnitSync initialization or archive extraction fails
- **Direct downloads (no pr-downloader process)**
  - SpringFiles JSON search + mirror download with resume (HTTP Range), `.part` files, MD5 verification and progress/cancel
  - Rapid protocol implemented directly: `repos.gz`, per-repo `versions.gz`, `.sdp` package parsing/validation, `pool/<xx>/<md5>.gz`, gzipped bit-array POST to `streamer.cgi`, per-file gzip/MD5/CRC32/size validation, dependency resolution by package name
  - Engine downloads search BAR/RecoilEngine GitHub releases (`beyond-all-reason/RecoilEngine`) first (matching SkyLobby), selecting the archive for the binary's OS/architecture (`recoil_<tag>_amd64-linux.7z`, `recoil_<tag>_arm64-linux.7z`, `recoil_<tag>_amd64-windows.7z`), then fall back to architecture-matching SpringFiles archives; archives extract to `<spring-root>/engine/<archive-name>` (7z extraction is pure Rust; `.zip` uses `unzip`)
  - Direct URL download, progress bars, cancellation, download queue, automatic UnitSync refresh / engine rescan after completion
- **Protocol**
  - Wire format isolated in `crates/protocol`, behind the `LobbyProtocol` trait
  - Core/UI exchange typed, protocol-neutral `ClientCommand` / `ServerMessage` values; a future protocol can replace `SpringProtocol` without touching the UI

## Workspace layout

| Crate | Purpose |
|---|---|
| `crates/protocol` | Self-contained Spring lobby protocol codec (`SpringProtocol`, `LobbyProtocol` trait, messages/commands, battle/client status bitfields, password hashing). No UI/network/unitsync dependencies. |
| `crates/core` | Network client (threaded TCP + STLS/rustls StartTLS), lobby state machine, chat/PM/battle reducers, IRC color parser, automatic replies. |
| `crates/unitsync` | UnitSync IPC client + worker, dynamic loading via `libloading`, engine discovery (`engines.rs`). Worker runs as `rustlobby --unitsync-worker`. |
| `crates/downloader` | Native SpringFiles HTTP and Rapid/SDP/streamer downloader, MD5/CRC validation, archive extraction helper. |
| `crates/gui` | eframe/egui application (`rustlobby` binary): login, chat, battles, battle room, downloads, UnitSync/engines, protocol console. |

### Protocol swappability

`lobby_protocol::LobbyProtocol` defines:

- `hash_password`
- `encode(&ClientCommand) -> wire line`
- `decode(wire line) -> ServerMessage`
- `default_compat_flags`
- `name`

`LobbyClient` takes an `Arc<dyn LobbyProtocol>`, and all core state logic and UI
code only use typed commands/messages. To add another lobby protocol, implement
`LobbyProtocol` and pass it to `LobbyClient::new`; StartTLS is transport-level
and can be disabled/replaced via `LobbyClient::set_starttls(None)`.

## Build and run

```bash
cargo run --release
```

Linux backends:
- Normally winit auto-selects **Wayland** when `WAYLAND_DISPLAY` is set (Wayland is the default in a Wayland session) and X11 otherwise.
- For Xvfb/offscreen testing, force X11 explicitly:

```bash
RUSTLOBBY_BACKEND=x11 xvfb-run -a target/release/rustlobby
# or: RUSTLOBBY_BACKEND=x11 cargo run --release
```

Other environment variables:
- `RUSTLOBBY_BACKEND=wayland|x11` — force a winit backend.
- `RUSTLOBBY_UNITSYNC_PATH=/path/to/libunitsync.so` — preload this UnitSync library at startup.
- `RUSTLOBBY_UNITSYNC_WORKER=/path/to/worker` — override the UnitSync worker command (default: this same executable with `--unitsync-worker`, or a sibling `unitsync-worker` binary if present).

First UnitSync load note: the engine may scan all map archives once and build
`cache/ArchiveCache*.lua` next to that engine (can take ~1 minute with large map
collections). Because this happens in the worker process, the lobby stays
responsive; subsequent loads are fast.

## Tests

```bash
cargo test --workspace
```

Manual/integration tools included:

- **Protocol/core/download/unitsync unit tests**: `cargo test --workspace`
- **Downloader CLI**:

```bash
# SpringFiles search + download
cargo run -p lobby-downloader --example downloader_cli -- springfiles map DeltaSiegeDry /tmp/spring
# Rapid search (supports repo:query)
cargo run -p lobby-downloader --example downloader_cli -- rapid bar:test /tmp/spring
# Rapid package download by md5/repo/url
cargo run -p lobby-downloader --example downloader_cli -- rapid-download <md5> i18n https://repos.springrts.com/i18n /tmp/spring
```

- **End-to-end against a Python uberserver** (login over STLS, chat, PM, host
  battle, lock/map update, script tags, start rect, bot, ready, leave):

```bash
UBERSERVER_ADDR=127.0.0.1:18200 UBERSERVER_USER=admin UBERSERVER_PASS=adminpass \
  cargo run -p lobby-core --example e2e
```

Start a disposable copy of `uberserver` (from `/home/tiziano/uberserver` or a
container) on port 18200 with a fresh sqlite DB and a test admin account (the
example uses `admin`/`adminpass`; the stock server prompts interactively to
create the first admin, or you can pre-create one in the DB).

- **UnitSync worker client test** (use a wrapper script that runs
  `rustlobby --unitsync-worker` if testing the example binary; the GUI binary
  handles `--unitsync-worker` itself):

```bash
printf '#!/bin/sh\nexec /abs/path/to/target/debug/rustlobby --unitsync-worker "$@"\n' > /tmp/us-worker.sh
chmod +x /tmp/us-worker.sh
RUSTLOBBY_UNITSYNC_WORKER=/tmp/us-worker.sh \
  cargo run -p lobby-unitsync --example unitsync_cli -- /path/to/libunitsync.so
```

Killing the worker process during that run prints `Crashed (lobby alive)` and
then `Loaded` again, proving automatic worker restart/reload.

## Packaging & releases

- **Arch Linux**: `packaging/arch/PKGBUILD` builds and installs RustLobby with the
  desktop launcher and hicolor icons:
  ```bash
  cd packaging/arch
  makepkg -si
  ```
- **Debian 13 / Ubuntu**: build a release binary and package it locally:
  ```bash
  cargo build --release --locked --bin rustlobby
  DEB_VARIANT=debian13 ./packaging/build-deb.sh
  DEB_VARIANT=ubuntu24.04 ./packaging/build-deb.sh
  # On arm64 (or pass ARCH=arm64):
  ARCH=arm64 DEB_VARIANT=ubuntu24.04 ./packaging/build-deb.sh
  ```
  Packages are written to `dist/`. `ARCH` defaults to the host
  `dpkg --print-architecture` (`amd64` or `arm64`). The `.deb` installs
  `/usr/bin/rustlobby`, `/usr/share/applications/rustlobby.desktop` and
  `/usr/share/icons/hicolor/*/apps/rustlobby.png` (plus the scalable SVG icon).
- **Desktop launcher & icon**: `packaging/rustlobby.desktop` and
  `packaging/icons/rustlobby*.png` / `.svg`.
- **GitHub Actions**: `.github/workflows/release.yml` builds Debian 13 and
  Ubuntu 24.04 packages for `amd64` and `arm64` (on native `ubuntu-24.04-arm`
  runners), plus Arch Linux, Windows and WASM builds, and attaches them to the
  GitHub Release when a `v*` tag is pushed.

## Browser / WASM build

The same egui UI can be compiled to WebAssembly:

```bash
./packaging/build-web.sh
```

Outputs:

- `dist/web/` — deployable static site (`index.html`, `rustlobby-web.js`,
  `rustlobby-web_bg.wasm`, extension zips and native-host archive)
- `dist/rustlobby-web-<version>.zip` — zip of `dist/web/` ready to upload to a
  webserver

Browsers cannot open Spring's raw TCP/STLS lobby sockets, load native
`libunitsync.so`, access local Spring files, or spawn the Spring executable.
The web build therefore ships a cross-browser extension (`extension/chromium`
manifest and `extension/firefox` manifest) and a small native-messaging host
(`rustlobby-native-host`). The extension bridges `window.postMessage` to the
native host, which replaces the desktop UnitSync worker and provides TCP/STLS
lobby connections, UnitSync, downloads and detached game launch. The web UI
asks users to download the extension for their browser and the native host
helper; settings and saved credentials use `localStorage`.

## Multiple engines

- Engine discovery scans `<spring-root>/engine/*` and `<spring-root>/engine/*/*`
  for directories containing `spring`/`spring-headless`, and detects versions
  with `spring-headless --sync-version` (fallback `spring --version`), mirroring
  SkyLobby.
- Each engine entry records its own `libunitsync.so`, `spring` and
  `spring-headless`.
- The UnitSync tab lists every engine and can switch the worker to that
  engine's `libunitsync.so` (one UnitSync loaded per worker at a time because
  UnitSync has global state/cache per engine).
- The Host Battle dialog lists installed engines; `Use` fills the engine
  version, `Use + Load UnitSync` also loads that engine's UnitSync for correct
  map/mod checksums. The Battle Room checks engine/map/game availability against
  the detected engines and loaded maps/games.
- Spring root defaults to `~/.spring` on Linux (or snap path if present) and is
  configurable in the Downloads tab; engine rescan uses that root.

## Windows status

Linux is implemented and tested first. The code already isolates platform
differences in a few places (`cfg(windows)` for executable names, `unitsync.dll`
names, default Spring data directory under `Documents\My Games\Spring`, and
worker spawning), so a Windows port mainly needs:
- verification against a Windows `unitsync.dll` (same IPC protocol)
- archive extraction (`7z.exe` availability or a bundled extractor; currently
  Linux uses `7z`/`unzip` for engine archive extraction only)
- packaging and runtime testing

## Notes / limitations

- StartTLS certificate verification intentionally accepts self-signed
  certificates (same behaviour as SkyLobby) because Spring lobby servers
  commonly use self-signed certs; this encrypts login/session traffic but does
  not authenticate the server against a CA.
- Map/mod/engine downloads are direct Rust code. Engine archive extraction is
  delegated to the system `7z`/`unzip` because no 7z decoder crate was available
  in the offline crate cache; map/mod/rapid download mechanisms do not invoke
  any external downloader.
- Game launching writes a standard Spring start script and starts the engine as
  a detached process; it relies on the engine being installed and detected.
  Replays/spectating and in-game sync status automation are future work.

## UI control socket (testing, opt-in)

The GUI can expose a local line-delimited JSON control socket for automated UI
tests. It is **disabled by default**; enable it explicitly:

```bash
RUSTLOBBY_CONTROL_PORT=18250 rustlobby
```

It listens on `127.0.0.1:<port>` only (no authentication — use only on a trusted
local machine/test environment). Commands are newline-delimited JSON, one
response line per command:

```bash
echo '{"cmd":"ping"}' | nc 127.0.0.1 18250
echo '{"cmd":"login","host":"127.0.0.1","port":"18200","username":"admin","password":"secret"}' | nc 127.0.0.1 18250
echo '{"cmd":"state"}' | nc 127.0.0.1 18250
```

Supported commands: `ping`, `state` (full semantic UI state snapshot),
`tab` (`chat|battles|battle_room|downloads|unitsync|console`), `login`,
`logout`, `chat_tab`, `chat`, `open_host_form`, `close_host_form`,
`host_battle`, `join_battle`, `leave_battle`, `select_battle`,
`download_map`, `download_game`, `set_ui`, `quit`.

