#!/usr/bin/env python3
"""E2E: every map in the list must load its preview (no failures)."""
import socket, json, time, sys

PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 18356

def cmd(d):
    s = socket.create_connection(("127.0.0.1", PORT), timeout=10)
    s.sendall((json.dumps(d) + "\n").encode())
    buf = b""
    while not buf.endswith(b"\n"):
        buf += s.recv(65536)
    s.close()
    return json.loads(buf)

cmd({"cmd": "tab", "tab": "local"})
# Wait for unitsync to finish loading before preloading previews.
deadline = time.time() + 120
while time.time() < deadline:
    st = cmd({"cmd": "state"})["state"]
    if st["usync"].get("loaded"):
        break
    time.sleep(2)
r = cmd({"cmd": "preload_previews"})
print("preload:", r)
maps = None
deadline = time.time() + 2400
while time.time() < deadline:
    st = cmd({"cmd": "state"})["state"]
    maps = st["usync"]["maps"]
    loaded = st["usync"]["map_previews_loaded"]
    failed = len(st["usync"]["map_previews_failed"])
    if loaded + failed >= maps and maps > 0:
        break
    time.sleep(2)
st = cmd({"cmd": "state"})["state"]
loaded = st["usync"]["map_previews_loaded"]
failed = st["usync"]["map_previews_failed"]
print(f"maps={maps} previews_loaded={loaded} previews_failed={len(failed)} failed_list={failed[:5]}")
if maps == 0 or failed or loaded < maps:
    print("E2E MAP PREVIEWS: FAIL")
    sys.exit(1)
print("E2E MAP PREVIEWS: PASS")
