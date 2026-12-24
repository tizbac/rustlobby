// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

pub mod app;
pub mod battle_room;
pub mod battles_view;
pub mod chat_view;
pub mod console_view;
#[cfg(not(target_arch = "wasm32"))]
pub mod control;
#[cfg(not(target_arch = "wasm32"))]
pub mod downloads_view;
#[cfg(target_arch = "wasm32")]
#[path = "downloads_wasm.rs"]
pub mod downloads_view;
pub mod flags;
pub mod settings;
pub mod sound;
pub mod unitsync_view;
mod local_view;
mod model_view;
pub mod util;
