// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

#[cfg(target_arch = "wasm32")]
mod web {
    use rustlobby::app::LobbyApp;
    use wasm_bindgen::JsCast;

    pub fn start() {
        let _ = eframe::WebLogger::init(log::LevelFilter::Info);
        wasm_bindgen_futures::spawn_local(async {
            let Some(document) = web_sys::window().and_then(|w| w.document()) else {
                return;
            };
            let Some(canvas) = document
                .get_element_by_id("rustlobby_canvas")
                .and_then(|e| e.dyn_into::<web_sys::HtmlCanvasElement>().ok())
            else {
                return;
            };
            let runner = eframe::WebRunner::new();
            let result = runner
                .start(
                    canvas,
                    eframe::WebOptions::default(),
                    Box::new(|cc| Ok(Box::new(LobbyApp::new(cc)))),
                )
                .await;
            if let Err(e) = result {
                let msg = document.get_element_by_id("rustlobby_loading");
                if let Some(el) = msg {
                    el.set_inner_html(&format!("<p>RustLobby failed to start: {e:?}</p>"));
                }
            } else if let Some(el) = document.get_element_by_id("rustlobby_loading") {
                el.remove();
            }
        });
    }
}

#[cfg(target_arch = "wasm32")]
fn main() {
    web::start();
}

#[cfg(not(target_arch = "wasm32"))]
fn main() {
    eprintln!("rustlobby-web only runs in the browser: build with `trunk build --release` in crates/gui/web");
}
