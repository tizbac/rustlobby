#!/usr/bin/env python3
"""E2E: install Tech Annihilation and verify a 3D unit model displays."""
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
cmd({"cmd": "set_local", "tab": "games"})
game_names = ["Tech Annihilation", "techa", "TA"]
downloaded = False
for name in game_names:
    r = cmd({"cmd": "download_game", "game": name})
    print("download_game", name, r)
    if r.get("ok"):
        downloaded = True
        break
if not downloaded:
    print("E2E TECHA 3D: FAIL (could not start download)")
    sys.exit(1)
# wait for the game to show up in the unitsync list
deadline = time.time() + 900
game_entry = None
while time.time() < deadline:
    st = cmd({"cmd": "state"})["state"]
    # games aren't in state; wait until units load after selecting
    time.sleep(5)
    break
# select by trying names until units load
selected = None
for name in game_names:
    r = cmd({"cmd": "set_local", "game": name})
    deadline = time.time() + 120
    while time.time() < deadline:
        st = cmd({"cmd": "state"})["state"]
        units = st.get("local_units") or []
        if units:
            selected = name
            break
        time.sleep(3)
    if selected:
        break
if not selected:
    print("E2E TECHA 3D: FAIL (units never loaded)")
    sys.exit(1)
print("units loaded for", selected)
unit = cmd({"cmd": "state"})["state"]["local_units"][0]
cmd({"cmd": "set_local", "unit": unit})
deadline = time.time() + 60
loaded = False
while time.time() < deadline:
    r = cmd({"cmd": "unit_model_state"})
    if r.get("loaded"):
        loaded = True
        break
    time.sleep(2)
print("model state:", r)
if not loaded:
    print("E2E TECHA 3D: FAIL (model not loaded)")
    sys.exit(1)
print("E2E TECHA 3D: PASS")
