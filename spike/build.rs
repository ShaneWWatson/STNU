// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Build script: embeds `packaging/stnu-spike.exe.manifest` into the executable.
//!
//! The manifest carries the `<msix>` element that ties the exe to the sparse
//! identity package. Without it, Windows will not give the process package
//! identity when it is launched directly, and `UserNotificationListener` refuses
//! to work.
//!
//! We hand the manifest to the MSVC linker (`/MANIFEST:EMBED /MANIFESTINPUT:`),
//! so no extra crate or resource compiler is needed.

use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let manifest = manifest_dir.join("packaging").join("stnu-spike.exe.manifest");

    println!("cargo:rerun-if-changed={}", manifest.display());

    let target_env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    // The spike only supports the MSVC toolchain; fail loudly rather than
    // producing an exe that silently lacks identity.
    assert!(target_env == "msvc", "stnu-spike must be built with an *-pc-windows-msvc target (got target_env={target_env:?})");

    println!("cargo:rustc-link-arg-bins=/MANIFEST:EMBED");
    println!("cargo:rustc-link-arg-bins=/MANIFESTINPUT:{}", manifest.display());
}
