// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! STNU (Shut the Notifications Up): a game-aware notification layer for Windows.
//!
//! This library holds everything; three small executables use it:
//! * `stnu.exe` (`src/main.rs`): the tray app, Windows GUI subsystem.
//! * `stnu-cli.exe` (`src/bin/stnu-cli.rs`): console commands for testing.
//! * `stnu-setup.exe` (`src/bin/stnu-setup.rs`): installer and uninstaller.
//!
//! Module map:
//! * [`cli`]: argument parsing
//! * [`config`]: TOML config with validation and hot reload
//! * [`config_edit`]: comment-preserving config edits from the tray menu
//! * [`platform`]: OS abstraction (trait + Windows helpers)
//! * [`detector`]: signals A–E/X and scoring; library discovery
//! * [`state`]: IDLE → ENTERING → GAMING ⇄ GRACE → IDLE with watchdogs
//! * [`filter`]: policy (VIP rules), held store, listener loop
//! * [`pause`]: "pause filtering for 1 hour"
//! * [`summary`]: user-facing text (summary, status line, held list)
//! * [`notify`]: STNU's own toasts (summary, repost)
//! * [`firstrun`]: first-run state (welcome shown, startup offered)
//! * [`logging`]: console logging, and rotating log files for the tray app
//! * [`png`]: a tiny PNG writer (package logos, drawn at install time)
//! * [`tray`]: notification-area icon, menu, held-list window
//! * `engine` (Windows): detector + state machine + filter, stepped by tray or console
//! * `startup` (Windows): "Start with Windows" via the package's `StartupTask`
//! * `installer` (Windows): self-install / uninstall of the single-file release
//! * `app` (Windows): entry points for `stnu.exe` and `stnu-cli.exe`

pub mod cli;
pub mod config;
pub mod config_edit;
pub mod detector;
pub mod filter;
pub mod firstrun;
pub mod logging;
pub mod notify;
pub mod pause;
pub mod platform;
pub mod png;
pub mod state;
pub mod summary;
pub mod tray;

#[cfg(windows)]
pub mod apartment;
#[cfg(windows)]
pub mod app;
#[cfg(windows)]
pub mod engine;
#[cfg(windows)]
pub mod installer;
#[cfg(windows)]
pub mod startup;
