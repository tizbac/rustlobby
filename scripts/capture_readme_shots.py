#!/usr/bin/env python3
"""Capture window-only README screenshots at 1600x1000 via the control socket."""
import socket, json, time, subprocess, sys, os

PORT = 18356
OUT = "/home/tiziano/rustlobby/docs/screenshots"

def cmd(d):
    s = socket.create_connection(("127.0.0.1", PORT), timeout=10)
    s.sendall((json.dumps(d) + "\n").encode())
    buf = b""
    while not buf.endswith(b"\n"):
        buf += s.recv(65536)
    s.close()
    return json.loads(buf)

def shot(name):
    wid = subprocess.check_output(
        ["xdotool", "search", "--name", "RustLobby"], env={**os.environ, "DISPLAY": ":97"}
    ).split()[0]
    # park the cursor away from the window so no tooltip is captured
    subprocess.check_call(["xdotool", "mousemove", "1590", "990"],
                          env={**os.environ, "DISPLAY": ":97"})
    time.sleep(0.5)
    subprocess.check_call([
        "import", "-window", wid.decode(), f"{OUT}/{name}.png",
    ], env={**os.environ, "DISPLAY": ":97"})
    print("shot", name)

def wait(cond, secs=60):
    deadline = time.time() + secs
    while time.time() < deadline:
        if cond():
            return True
        time.sleep(1)
    return False

# window size
wid = subprocess.check_output(
    ["xdotool", "search", "--name", "RustLobby"], env={**os.environ, "DISPLAY": ":97"}
).split()[0]
subprocess.check_call(["xdotool", "windowsize", wid.decode(), "1600", "1000"],
                      env={**os.environ, "DISPLAY": ":97"})
time.sleep(1)

state = lambda: cmd({"cmd": "state"})["state"]

# 1. login (logged out, chat tab)
cmd({"cmd": "logout"})
time.sleep(1)
cmd({"cmd": "tab", "tab": "chat"})
time.sleep(1)
shot("login")

# 2. chat (logged in)
r = cmd({"cmd": "login", "host": "127.0.0.1", "port": "18310",
         "username": "admin", "password": "adminpass"})
print("login:", r)
wait(lambda: state().get("logged_in"))
time.sleep(3)
shot("chat")

# 3. battles list
cmd({"cmd": "tab", "tab": "battles"})
time.sleep(3)
shot("battles")

# 4. battle room
cmd({"cmd": "host_battle", "title": "RustLobby screenshot test",
     "map": "Epic_Black_Dragon_Island_x40_V3.1", "map_hash": "12345",
     "mod": "Balanced Annihilation V15.6.8", "mod_hash": "7654321",
     "engine": "spring", "engine_version": "2026.11.10"})
time.sleep(2)
cmd({"cmd": "tab", "tab": "battle_room"})
time.sleep(3)
shot("battle-room")
cmd({"cmd": "chat", "target": "battle", "text": "hello from the README :)"})
time.sleep(1)
shot("battle-room")

# 5. local maps
cmd({"cmd": "tab", "tab": "local"})
time.sleep(1)
cmd({"cmd": "set_local", "tab": "maps"})
# Wait for unitsync, then preload every preview from cache so no card shows
# the "loading..." placeholder.
deadline = time.time() + 120
while time.time() < deadline:
    st = state()
    if st["usync"].get("loaded") and st["usync"]["maps"] > 0:
        break
    time.sleep(2)
cmd({"cmd": "preload_previews"})
deadline = time.time() + 120
while time.time() < deadline:
    st = state()["state"]["usync"]
    if st["map_previews_loaded"] + len(st["map_previews_failed"]) >= st["maps"]:
        break
    time.sleep(2)
time.sleep(2)
shot("maps")

# 6. local games (list only, no selection)
cmd({"cmd": "set_local", "tab": "games"})
cmd({"cmd": "set_local", "game": "Balanced Annihilation V15.6.8"})
time.sleep(8)
wait(lambda: state().get("local_units"), 120)
time.sleep(2)
shot("games")

# 7. unit model close view (textured TA model + 3D preview)
cmd({"cmd": "set_local", "game": "Tech Annihilation $VERSION"})
wait(lambda: state().get("local_units"), 120)
time.sleep(2)
cmd({"cmd": "set_local", "unit": "armack"})
wait(lambda: state().get("local_selected_unit"), 30)
time.sleep(8)
shot("unit-model")

# 8. tech tree
cmd({"cmd": "set_local", "tab": "tech"})
time.sleep(4)
shot("tech-tree")

# 9. replays
cmd({"cmd": "set_local", "tab": "replays"})
time.sleep(3)
shot("replays")

# 10. downloads
cmd({"cmd": "tab", "tab": "downloads"})
time.sleep(2)
shot("downloads")

# 11. console (unit-sync worker lifecycle)
cmd({"cmd": "tab", "tab": "console"})
time.sleep(2)
shot("unitsync")

print("done")