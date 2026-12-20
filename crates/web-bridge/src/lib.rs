// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Lightweight page <-> browser-extension message bridge used by the WASM
//! build. A content script relays messages to/from a native-messaging host
//! that provides the real TCP lobby connection, UnitSync, downloads and game
//! launching (replacing the desktop UnitSync worker process).

#[cfg(target_arch = "wasm32")]
mod imp {
    use std::cell::RefCell;
    use std::collections::VecDeque;

    use wasm_bindgen::closure::Closure;
    use wasm_bindgen::JsCast;
    use wasm_bindgen::JsValue;

    thread_local! {
        static INBOX: RefCell<VecDeque<serde_json::Value>> = const { RefCell::new(VecDeque::new()) };
        static LISTENER: RefCell<Option<Closure<dyn FnMut(web_sys::MessageEvent)>>> = const { RefCell::new(None) };
        static INITIALIZED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
    }

    fn window() -> Option<web_sys::Window> {
        web_sys::window()
    }

    pub fn init() {
        INITIALIZED.with(|done| {
            if done.get() {
                return;
            }
            done.set(true);
            let Some(win) = window() else { return };
            let handler = Closure::<dyn FnMut(web_sys::MessageEvent)>::new(move |ev: web_sys::MessageEvent| {
                let data = ev.data();
                let Some(obj) = data.dyn_ref::<js_sys::Object>() else { return };
                let source = js_sys::Reflect::get(obj, &JsValue::from_str("source"))
                    .ok()
                    .and_then(|v| v.as_string());
                if source.as_deref() != Some("rustlobby-extension") {
                    return;
                }
                let payload = js_sys::Reflect::get(obj, &JsValue::from_str("payload"))
                    .ok()
                    .and_then(|v| v.as_string());
                if let Some(text) = payload {
                    if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
                        INBOX.with(|inbox| inbox.borrow_mut().push_back(value));
                    }
                }
            });
            let _ = win.add_event_listener_with_callback(
                "message",
                handler.as_ref().unchecked_ref(),
            );
            LISTENER.with(|slot| *slot.borrow_mut() = Some(handler));
        });
    }

    pub fn send(value: serde_json::Value) {
        init();
        let Some(win) = window() else { return };
        let payload = serde_json::to_string(&value).unwrap_or_default();
        let msg = js_sys::Object::new();
        let _ = js_sys::Reflect::set(
            &msg,
            &JsValue::from_str("source"),
            &JsValue::from_str("rustlobby-page"),
        );
        let _ = js_sys::Reflect::set(
            &msg,
            &JsValue::from_str("payload"),
            &JsValue::from_str(&payload),
        );
        let _ = win.post_message(&msg.into(), "*");
    }

    pub fn poll() -> Vec<serde_json::Value> {
        init();
        INBOX.with(|inbox| inbox.borrow_mut().drain(..).collect())
    }

    pub fn poll_matching(kinds: &[&str]) -> Vec<serde_json::Value> {
        init();
        INBOX.with(|inbox| {
            let mut inbox = inbox.borrow_mut();
            let mut out = Vec::new();
            let mut keep = VecDeque::new();
            while let Some(v) = inbox.pop_front() {
                let kind = v.get("kind").and_then(|k| k.as_str()).unwrap_or("");
                if kinds.contains(&kind) {
                    out.push(v);
                } else {
                    keep.push_back(v);
                }
            }
            *inbox = keep;
            out
        })
    }

    pub fn storage_get(key: &str) -> Option<String> {
        let storage = window()?.local_storage().ok()??;
        storage.get_item(key).ok()?
    }

    pub fn storage_set(key: &str, value: &str) {
        if let Some(storage) = window().and_then(|w| w.local_storage().ok().flatten()) {
            let _ = storage.set_item(key, value);
        }
    }

    pub fn storage_remove(key: &str) {
        if let Some(storage) = window().and_then(|w| w.local_storage().ok().flatten()) {
            let _ = storage.remove_item(key);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
mod imp {
    pub fn init() {}
    pub fn send(_value: serde_json::Value) {}
    pub fn poll() -> Vec<serde_json::Value> {
        Vec::new()
    }
    pub fn poll_matching(_kinds: &[&str]) -> Vec<serde_json::Value> {
        Vec::new()
    }
    pub fn storage_get(_key: &str) -> Option<String> {
        None
    }
    pub fn storage_set(_key: &str, _value: &str) {}
    pub fn storage_remove(_key: &str) {}
}

pub use imp::{init, poll, poll_matching, send, storage_get, storage_remove, storage_set};
