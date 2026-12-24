// Copyright (C) 2026 Tiziano Bacocco
// SPDX-License-Identifier: GPL-3.0-or-later

//! Persistent application settings. Passwords are never written to the JSON
//! settings file: when "save credentials" is checked the password goes to the
//! operating system's keyring/credential store (Secret Service on Linux,
//! Credential Manager on Windows, Keychain on macOS).

#[cfg(not(target_arch = "wasm32"))]
use std::fs;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

pub const KEYRING_SERVICE: &str = "rustlobby";

/// Default server presets, matching SkyLobby's current default list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerPreset {
    pub alias: &'static str,
    pub host: &'static str,
    pub port: &'static str,
}

pub const DEFAULT_SERVERS: &[ServerPreset] = &[
    ServerPreset {
        alias: "Recoil Official",
        host: "lobby.recoilengine.org",
        port: "8200",
    },
    ServerPreset {
        alias: "Metal Factions",
        host: "mfserver3.metalfactions.pt",
        port: "8200",
    },
    ServerPreset {
        alias: "Spring Official",
        host: "lobby.springrts.com",
        port: "8200",
    },
    ServerPreset {
        alias: "Tech Annihilation",
        host: "lobby.techa-rts.com",
        port: "8200",
    },
    ServerPreset {
        alias: "Beyond All Reason",
        host: "server4.beyondallreason.info",
        port: "8200",
    },
];

pub fn find_server_preset(host: &str, port: &str) -> Option<&'static ServerPreset> {
    let host = host.trim();
    let port = port.trim();
    DEFAULT_SERVERS
        .iter()
        .find(|p| p.host.eq_ignore_ascii_case(host) && p.port == port)
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppSettings {
    pub server_host: String,
    pub server_port: String,
    pub username: String,
    pub email: String,
    pub save_credentials: bool,
    pub spring_root: String,
    pub unitsync_path: String,
    pub show_irc_colors: bool,
    pub auto_accept_join_requests: bool,
    pub join_battle_as_player: bool,
    pub autostart_game: bool,
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            server_host: "lobby.springrts.com".into(),
            server_port: "8200".into(),
            username: String::new(),
            email: String::new(),
            save_credentials: false,
            spring_root: String::new(),
            unitsync_path: String::new(),
            show_irc_colors: true,
            auto_accept_join_requests: true,
            join_battle_as_player: true,
            autostart_game: false,
        }
    }
}

#[cfg(target_arch = "wasm32")]
pub fn config_path() -> PathBuf {
    PathBuf::from("rustlobby-settings.json")
}

#[cfg(not(target_arch = "wasm32"))]
pub fn config_path() -> PathBuf {
    if cfg!(windows) {
        if let Ok(appdata) = std::env::var("APPDATA") {
            return PathBuf::from(appdata).join("rustlobby").join("settings.json");
        }
    }
    if let Ok(xdg) = std::env::var("XDG_CONFIG_HOME") {
        if !xdg.trim().is_empty() {
            return PathBuf::from(xdg).join("rustlobby").join("settings.json");
        }
    }
    if let Ok(home) = std::env::var("HOME") {
        return PathBuf::from(home)
            .join(".config")
            .join("rustlobby")
            .join("settings.json");
    }
    PathBuf::from("rustlobby-settings.json")
}

impl AppSettings {
    #[cfg(target_arch = "wasm32")]
    pub fn load() -> Self {
        let Some(text) = lobby_web_bridge::storage_get("rustlobby.settings") else {
            return Self::default();
        };
        serde_json::from_str::<AppSettings>(&text).unwrap_or_default()
    }

    #[cfg(target_arch = "wasm32")]
    pub fn save(&self) -> Result<(), String> {
        let text = serde_json::to_string(self).map_err(|e| e.to_string())?;
        lobby_web_bridge::storage_set("rustlobby.settings", &text);
        Ok(())
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn load() -> Self {
        let path = config_path();
        let Ok(text) = fs::read_to_string(&path) else {
            return Self::default();
        };
        match serde_json::from_str::<AppSettings>(&text) {
            Ok(s) => s,
            Err(_) => Self::default(),
        }
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn save(&self) -> Result<(), String> {
        let path = config_path();
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)
                .map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        let text = serde_json::to_string_pretty(self).map_err(|e| e.to_string())?;
        fs::write(&path, text).map_err(|e| format!("write {}: {e}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            if let Ok(meta) = fs::metadata(&path) {
                let mut perms = meta.permissions();
                perms.set_mode(0o600);
                let _ = fs::set_permissions(&path, perms);
            }
        }
        Ok(())
    }
}

fn account_key(host: &str, port: &str, username: &str) -> String {
    format!("{username}@{host}:{port}")
}

/// Save a password in the system credential store/keyring (desktop) or
/// localStorage (WASM build).
#[cfg(not(target_arch = "wasm32"))]
pub fn keyring_save(host: &str, port: &str, username: &str, password: &str) -> Result<(), String> {
    let user = account_key(host, port, username);
    let entry = keyring::Entry::new(KEYRING_SERVICE, &user)
        .map_err(|e| format!("system keyring unavailable: {e}"))?;
    entry
        .set_password(password)
        .map_err(|e| format!("system keyring write failed: {e}"))
}

/// Load a password from the system credential store/keyring.
#[cfg(not(target_arch = "wasm32"))]
pub fn keyring_load(host: &str, port: &str, username: &str) -> Result<String, String> {
    let user = account_key(host, port, username);
    let entry = keyring::Entry::new(KEYRING_SERVICE, &user)
        .map_err(|e| format!("system keyring unavailable: {e}"))?;
    entry
        .get_password()
        .map_err(|e| format!("no saved credentials in system keyring: {e}"))
}

/// Remove saved credentials from the system credential store/keyring.
#[cfg(not(target_arch = "wasm32"))]
pub fn keyring_delete(host: &str, port: &str, username: &str) -> Result<(), String> {
    let user = account_key(host, port, username);
    let entry = keyring::Entry::new(KEYRING_SERVICE, &user)
        .map_err(|e| format!("system keyring unavailable: {e}"))?;
    match entry.delete_credential() {
        Ok(()) | Err(keyring::Error::NoEntry) => Ok(()),
        Err(e) => Err(format!("system keyring delete failed: {e}")),
    }
}

#[cfg(target_arch = "wasm32")]
pub fn keyring_save(host: &str, port: &str, username: &str, password: &str) -> Result<(), String> {
    let key = format!("rustlobby.credential.{}", account_key(host, port, username));
    lobby_web_bridge::storage_set(&key, password);
    Ok(())
}

#[cfg(target_arch = "wasm32")]
pub fn keyring_load(host: &str, port: &str, username: &str) -> Result<String, String> {
    let key = format!("rustlobby.credential.{}", account_key(host, port, username));
    lobby_web_bridge::storage_get(&key)
        .ok_or_else(|| "no saved credentials in browser storage".to_string())
}

#[cfg(target_arch = "wasm32")]
pub fn keyring_delete(host: &str, port: &str, username: &str) -> Result<(), String> {
    let key = format!("rustlobby.credential.{}", account_key(host, port, username));
    lobby_web_bridge::storage_remove(&key);
    Ok(())
}
