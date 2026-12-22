// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! `stnu-setup.exe`: the installer and uninstaller.
//!
//! Shipped as `STNU-Setup-<version>.exe` (double-click to install) and copied
//! into the install folder as `uninstall.exe` (Settings > Apps > Uninstall, or
//! the tray menu). It carries the signed `stnu.exe` and the identity package
//! inside itself, and runs without package identity (see `setup.manifest`).
//!
//! Options: (none) install · `--uninstall` remove · `--trust-cert` (internal,
//! run elevated by the installer). All logic is in [`stnu::installer`].
#![cfg_attr(windows, windows_subsystem = "windows")]

#[cfg(windows)]
fn main() -> std::process::ExitCode {
    stnu::installer::setup_main(std::env::args().skip(1))
}

#[cfg(not(windows))]
fn main() {
    eprintln!("stnu-setup only runs on Windows.");
    std::process::exit(1);
}
