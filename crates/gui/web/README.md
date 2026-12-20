RustLobby web (WASM) build
==========================

Build with `packaging/build-web.sh` or `trunk build --release` in this directory.
The deployable output is `dist/web/` and `dist/rustlobby-web-0.0.1.zip`.

The browser build uses the same RustLobby egui UI compiled to WebAssembly. The
browser extension + small native host replace the desktop UnitSync worker and
provide the raw TCP/STLS lobby socket, UnitSync operations, downloads and
Spring game launching. Settings and saved credentials use `localStorage`.
