// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! `stnu.exe`: the STNU tray app.
//!
//! Built for the Windows GUI subsystem, so starting it (from Explorer, the
//! Start menu or the startup task) never opens a console window. Logs go to
//! rotating files in `%LOCALAPPDATA%\STNU\logs`. Console commands live in
//! `stnu-cli.exe`.
//!
//! Options: `--open-held` (open the held list), `--config PATH`.

#![cfg_attr(windows, windows_subsystem = "windows")]

use std::process::ExitCode;

fn main() -> ExitCode {
    #[cfg(windows)]
    {
        stnu::app::run_tray_exe(std::env::args().skip(1))
    }
    #[cfg(not(windows))]
    {
        eprintln!("STNU only runs on Windows.");
        ExitCode::FAILURE
    }
}
