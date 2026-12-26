# AGENTS.md

Repository-specific instructions for agents working on RustLobby.

## Testing credentials

- **Never use the user's saved accounts or saved credentials for testing.**
  Always create a disposable test account (for example in a throwaway local
  uberserver database) or use explicit environment variables such as
  `UBERSERVER_USER` / `UBERSERVER_PASS` that point at that test account.
- Do not read, print, or reuse passwords stored in the system keyring or in
  `~/.config/rustlobby/settings.json` for automated or manual tests.
- Credentials saved by the app ("Save credentials") go to the system keyring
  via the `keyring` crate; passwords must never be written into the settings
  JSON file or committed to the repository.

## Local testing routines

### Disposable uberserver

Use the throwaway local uberserver copy in `/tmp/opencode/uberserver-test`
(patched to auto-create the test admin from `TEST_ADMIN_USER` /
`TEST_ADMIN_PASS`). Never point tests at a real account or the user's saved
settings/keyring.

```bash
cd /tmp/opencode/uberserver-test
rm -f test.log
(TEST_ADMIN_USER=admin TEST_ADMIN_PASS=adminpass \
  /home/tiziano/uberserver/venv/bin/python server.py \
  -p 18200 -n 18201 -s sqlite:////tmp/opencode/uberserver-test/test.db \
  --cert pippo.crt --key pippo.key -c > server.out 2>&1 & echo $! > server.pid)
sleep 2
```

Core protocol e2e (TLS/STLS, channels, battle, tags, bots, start rects,
private messages):

```bash
cd /home/tiziano/rustlobby
UBERSERVER_ADDR=127.0.0.1:18200 UBERSERVER_USER=admin UBERSERVER_PASS=adminpass \
  cargo run --offline -q -p lobby-core --example e2e
# expected tail: E2E phase=6 success=true
```

### Driving the GUI with the control socket

Prefer the opt-in control socket over xdotool for GUI checks. It is disabled
by default and listens on loopback only when `RUSTLOBBY_CONTROL_PORT` is set.
Run the GUI with a fresh `XDG_CONFIG_HOME` and a disposable settings JSON that
points at the local server:

```bash
RUSTLOBBY_BACKEND=x11 RUSTLOBBY_CONTROL_PORT=18254 LIBGL_ALWAYS_SOFTWARE=1 \
  XDG_CONFIG_HOME=/tmp/opencode/rl-test target/debug/rustlobby &
```

Minimal socket driver (newline-delimited JSON):

```python
import socket, json
def cmd(d):
    s = socket.create_connection(("127.0.0.1", 18254), timeout=5)
    s.sendall((json.dumps(d) + "\n").encode())
    buf = b""
    while not buf.endswith(b"\n"):
        buf += s.recv(65536)
    s.close()
    return json.loads(buf)

cmd({"cmd": "ping"})
cmd({"cmd": "login", "host": "127.0.0.1", "port": "18200",
     "username": "admin", "password": "adminpass"})
cmd({"cmd": "host_battle", "title": "Test", "map": "Epic_Black_Dragon_Island_x40_V3.1",
     "map_hash": "12345", "mod": "Balanced Annihilation V15.6.8",
     "mod_hash": "7654321", "engine": "spring", "engine_version": "2026.11.10"})
cmd({"cmd": "chat", "target": "battle", "text": "hello :)"})
cmd({"cmd": "tab", "tab": "battle_room"})
state = cmd({"cmd": "state"})["state"]
```

Other commands: `logout`, `chat_tab`, `open_host_form`, `close_host_form`,
`join_battle`, `leave_battle`, `select_battle`, `download_map`,
`download_game`, `set_ui`, `quit`. `state` returns the semantic UI state
(tab, session, battles, current battle members/bots/chat/start rects,
downloads, UnitSync sides and side-picture keys, console tail).

Visual checks under Xvfb: use a fixed screen (`Xvfb :95 -screen 0 1600x1000x24`)
and capture with `DISPLAY=:95 import -window root /tmp/opencode/shot.png`.
Use xdotool only for clicks that the socket does not expose (e.g. opening a
dialog from a specific button); capture coordinates from a fresh screenshot.

### UnitSync worker

Use the real engine library for worker tests:

```
/home/tiziano/.spring/engine/recoil_2026.11.10_amd64-linux.7z/libunitsync.so
```

Verify: load, maps/games counts, `map_preview`, `map_layer height/metal`,
`list_sides`, `list_side_pictures` (sidepics from the game archive via
`OpenFileVFS`/`ReadFileVFS`; `.png` then `.bmp`), and worker crash recovery.
The GUI decodes side pictures with the `image` crate (`png` + `bmp` features).

**Never set `RUSTLOBBY_UNITSYNC_WORKER` directly to `target/debug/rustlobby`
(or the GUI binary).** `worker_command()` executes that path as-is without
appending `--unitsync-worker`, so every load/spawn launches another full
RustLobby GUI window ("opening tons of lobby"). For manual worker runs either
leave the variable unset (the binary re-execs itself with
`--unitsync-worker`), point it at the companion `unitsync-worker` binary, or
point it at a tiny wrapper script that runs
`exec /path/to/rustlobby --unitsync-worker "$@"`. Prefer driving the worker
through a test or `UnitsyncClient` without overriding the worker command.

### Validation checklist

After changes:

```bash
cargo check --offline
cargo test --offline --workspace
cargo build --release --locked --bin rustlobby
```

Then run the local uberserver e2e and a socket-driven GUI smoke test. For
release/packaging changes also build the `.deb` artifacts with
`packaging/build-deb.sh`, inspect them with `dpkg-deb -I` / `dpkg-deb -c`, and
verify install/run in `debian:trixie-slim` and `ubuntu:24.04` containers.

## UI work must be visually checked

Any change that touches the egui UI (new views/tabs, layout, dialogs, tables,
previews) must be verified **visually** before it is considered done:

1. Build the binary: `cargo build --offline -q -p rustlobby --bin rustlobby`.
2. Run it headless under Xvfb with the control socket and a throwaway config:
   ```bash
   (Xvfb :95 -screen 0 1600x1000x24 -nolisten tcp &) ; sleep 2
   DISPLAY=:95 RUSTLOBBY_BACKEND=x11 RUSTLOBBY_CONTROL_PORT=18254 \
     LIBGL_ALWAYS_SOFTWARE=1 XDG_CONFIG_HOME=/tmp/opencode/<testcfg> \
     target/debug/rustlobby &
   ```
3. Drive it with the control socket (`tab`, `login`, `host_battle`, `chat`, …)
   and with `xdotool` clicks where the socket has no command.
4. Capture with `DISPLAY=:95 import -window root /tmp/opencode/<name>.png`
   and **read the screenshot back** (look at it) before declaring the work done.
   Screenshots catch overlap, clipping, empty lists and wrong colors that
   `cargo check` cannot.
5. Check narrow windows too (e.g. `xdotool windowsize <id> 900 600`), then kill
   the test GUI and Xvfb.

Do not skip this for "small" UI tweaks; regressions like a panel covering the
map were only caught by looking at screenshots.
