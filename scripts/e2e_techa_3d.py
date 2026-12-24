#!/usr/bin/env python3
"""E2E: pick a Tech Annihilation install (SDP-based), load its unit list and
verify a 3D unit model loads and displays."""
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
time.sleep(1)
games = cmd({"cmd": "state"})["state"].get("local_games") or []
ta = [g for g in games if g.startswith("Tech Annihilation")]
if not ta:
    print("E2E TECHA 3D: FAIL (no Tech Annihilation install found)")
    sys.exit(1)
print("TA installs:", len(ta), "trying:", ta[0])

selected = None
for name in [ta[0]] + ta[1:3]:
    cmd({"cmd": "set_local", "game": name})
    deadline = time.time() + 180
    while time.time() < deadline:
        st = cmd({"cmd": "state"})["state"]
        if st.get("local_units"):
            selected = name
            break
        if st.get("local_error"):
            break
        time.sleep(3)
    if selected:
        break

if not selected:
    print("E2E TECHA 3D: FAIL (units never loaded)")
    sys.exit(1)
print("units loaded for", selected)

units = cmd({"cmd": "state"})["state"]["local_units"]
unit = units[0]
cmd({"cmd": "set_local", "unit": unit})
r = {}
loaded = False
deadline = time.time() + 60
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