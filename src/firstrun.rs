// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! First-run state, kept in `%LOCALAPPDATA%\STNU\state.json`.
//!
//! Remembers that the welcome (spec §9 Phase 4: "first-run explanation +
//! permission request") was shown, so it appears once. A missing or corrupt
//! file simply means "first run" again: harmless.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Bump to show the welcome again after a significant change.
pub const WELCOME_VERSION: u32 = 1;

/// Persisted app state (not settings: those live in `config.toml`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct AppState {
    /// The welcome version last shown (0 = never).
    pub welcome_shown: u32,
}

impl AppState {
    /// True if the welcome should be shown now.
    #[must_use]
    pub fn needs_welcome(&self) -> bool {
        self.welcome_shown < WELCOME_VERSION
    }

    /// Reads the state; missing/corrupt files give the default.
    #[must_use]
    pub fn load(path: &Path) -> Self {
        std::fs::read_to_string(path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default()
    }

    /// Writes the state (temp file + rename).
    ///
    /// # Errors
    /// I/O errors.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(std::io::Error::other)?)?;
        std::fs::rename(tmp, path)
    }
}

/// `%LOCALAPPDATA%\STNU\state.json`.
#[must_use]
pub fn default_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(crate::config::APP_DIR).join("state.json"))
}

/// The welcome text (shown before Windows' own permission prompt).
pub const WELCOME_TEXT: &str = "\
Welcome to STNU (Shut the Notifications Up)!

While you play a game, STNU quietly holds back notifications so they don't pop \
up over your game. VIP apps and keywords you choose still get through. When \
you stop playing, STNU tells you what you missed.

Privacy: notifications never leave this PC. STNU keeps what it held in memory \
(or in a local file only if you turn on persist_held), and its log files never \
contain notification text.

Next, Windows will ask whether STNU may access your notifications. Choose Yes \
so it can hold them back. You can change this later in Settings > Privacy & \
security > Notifications.";

/// The start-with-Windows question.
pub const STARTUP_QUESTION: &str = "\
Start STNU automatically when you sign in to Windows?

You can change this any time from the tray menu (Start with Windows).";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_defaults() {
        let dir = std::env::temp_dir().join(format!("stnu-firstrun-{}", std::process::id()));
        let path = dir.join("state.json");
        assert!(AppState::load(&path).needs_welcome(), "missing file = first run");
        let s = AppState { welcome_shown: WELCOME_VERSION };
        s.save(&path).unwrap();
        assert_eq!(AppState::load(&path), s);
        assert!(!AppState::load(&path).needs_welcome());
        std::fs::write(&path, "{ not json").unwrap();
        assert!(AppState::load(&path).needs_welcome(), "corrupt file = first run again");
        std::fs::write(&path, r#"{"welcome_shown":1,"future_field":true}"#).unwrap();
        assert!(!AppState::load(&path).needs_welcome(), "unknown fields are ignored");
        let _ = std::fs::remove_dir_all(dir);
    }
}
