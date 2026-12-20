// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

mod app;
mod battle_room;
mod battles_view;
mod chat_view;
mod console_view;
mod control;
mod downloads_view;
mod flags;
mod settings;
mod sound;
mod unitsync_view;
mod util;

use app::LobbyApp;

fn main() -> eframe::Result<()> {
    // Worker mode: the lobby spawns this same executable with
    // `--unitsync-worker` so unitsync is only ever loaded out-of-process.
    if std::env::args().nth(1).as_deref() == Some("--unitsync-worker") {
        lobby_unitsync::worker::run_worker();
    }

    let mut options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1320.0, 860.0])
            .with_min_inner_size([900.0, 600.0])
            .with_title("RustLobby"),
        ..Default::default()
    };
    // On Linux, let winit auto-select Wayland when WAYLAND_DISPLAY is set and
    // X11 otherwise. For Xvfb/offscreen testing run with RUSTLOBBY_BACKEND=x11
    // (RUSTLOBBY_BACKEND=wayland forces Wayland when needed).
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        if let Ok(backend) = std::env::var("RUSTLOBBY_BACKEND") {
            let backend = backend.to_ascii_lowercase();
            if backend == "x11" {
                options.event_loop_builder = Some(Box::new(|builder| {
                    use winit::platform::x11::EventLoopBuilderExtX11;
                    builder.with_x11();
                }));
            } else if backend == "wayland" {
                options.event_loop_builder = Some(Box::new(|builder| {
                    use winit::platform::wayland::EventLoopBuilderExtWayland;
                    builder.with_wayland();
                }));
            }
        }
    }
    eframe::run_native(
        "RustLobby",
        options,
        Box::new(|cc| Ok(Box::new(LobbyApp::new(cc)))),
    )
}
