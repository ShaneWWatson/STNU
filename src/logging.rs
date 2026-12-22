// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Logging setup.
//!
//! * Console commands log to stderr (`init_console`).
//! * The tray app has no console, so it logs to daily-rotated files in
//!   `%LOCALAPPDATA%\STNU\logs\stnu.YYYY-MM-DD.log`, keeping the newest
//!   [`KEEP_FILES`] (`init_file`).
//!
//! Level: `info` by default (`debug` with `--verbose`), overridable with the
//! `STNU_LOG` environment variable (e.g. `STNU_LOG=stnu=debug`).
//!
//! Privacy (spec §7.5): nothing in STNU logs notification text at any level;
//! only app names, counts, reasons and exe paths.

use std::path::{Path, PathBuf};

use tracing_appender::non_blocking::WorkerGuard;
use tracing_appender::rolling::{Builder, Rotation};
use tracing_subscriber::EnvFilter;
use tracing_subscriber::fmt::time::ChronoLocal;

/// How many daily log files to keep.
pub const KEEP_FILES: usize = 7;
/// Log file name prefix and suffix: `stnu.2026-12-21.log`.
const PREFIX: &str = "stnu";
const SUFFIX: &str = "log";

fn filter(verbose: bool) -> EnvFilter {
    let default = if verbose { "stnu=debug" } else { "stnu=info" };
    EnvFilter::try_from_env("STNU_LOG").unwrap_or_else(|_| EnvFilter::new(default))
}

/// Logs to stderr with local timestamps.
pub fn init_console(verbose: bool) {
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter(verbose))
        .with_timer(ChronoLocal::new("%H:%M:%S%.3f".to_owned()))
        .with_target(false)
        .with_writer(std::io::stderr)
        .try_init();
}

/// `%LOCALAPPDATA%\STNU\logs`.
#[must_use]
pub fn default_dir() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(crate::config::APP_DIR).join("logs"))
}

/// Logs to rotating files in `dir`. Keep the returned guard alive for the
/// whole program: dropping it flushes and stops the background writer.
///
/// # Errors
/// If the folder can't be created or the appender can't start.
pub fn init_file(dir: &Path) -> anyhow::Result<WorkerGuard> {
    std::fs::create_dir_all(dir)?;
    let appender = Builder::new()
        .rotation(Rotation::DAILY)
        .filename_prefix(PREFIX)
        .filename_suffix(SUFFIX)
        .max_log_files(KEEP_FILES)
        .build(dir)?;
    let (writer, guard) = tracing_appender::non_blocking(appender);
    let _ = tracing_subscriber::fmt()
        .with_env_filter(filter(false))
        .with_timer(ChronoLocal::new("%Y-%m-%d %H:%M:%S%.3f".to_owned()))
        .with_target(false)
        .with_ansi(false)
        .with_writer(writer)
        .try_init();
    Ok(guard)
}

/// Sends panics to the log as well as stderr, so a crash in the tray app
/// (which has no console) leaves a trace. Notifications are unaffected by a
/// crash: STNU only ever removes toasts, so after a crash Windows behaves
/// normally (fail open).
pub fn install_panic_hook() {
    let default = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        tracing::error!("STNU crashed: {info}");
        default(info);
    }));
}
