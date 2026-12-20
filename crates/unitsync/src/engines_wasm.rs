// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EngineInfo {
    pub name: String,
    pub version: String,
    pub directory: String,
    pub unitsync_path: Option<String>,
    pub executable_path: Option<String>,
    pub headless_path: Option<String>,
}

impl EngineInfo {
    pub fn label(&self) -> String {
        if self.version.is_empty() {
            self.name.clone()
        } else {
            format!("{} ({})", self.version, self.name)
        }
    }
}

pub fn discover_engines(_spring_root: &std::path::Path) -> Vec<EngineInfo> {
    Vec::new()
}
