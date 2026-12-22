// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Build script (MSVC only):
//!
//! 1. Embeds an application manifest into each executable:
//!    * `stnu.exe` gets `app.manifest` (package application `STNU`).
//!    * `stnu-cli.exe` gets `cli.manifest` (package application `STNUCli`).
//!    * `stnu-setup.exe` gets `setup.manifest` (no package identity on purpose).
//!
//!    All declare per-monitor-v2 DPI awareness; the first two also carry the
//!    `<msix>` element that links the exe to the sparse identity package
//!    (`packaging/AppxManifest.xml`).
//! 2. Gives every executable STNU's icon. The icon is drawn by the same code
//!    as the tray icons (`src/tray/art.rs`, included below) and written as a
//!    compiled resource file (`.res`) that the linker takes directly, so no
//!    resource compiler or image files are needed.
//! 3. Optional installer payload: when `STNU_PAYLOAD_DIR` is set (by
//!    `packaging/build-package.ps1`), copies the signed `stnu.exe` and
//!    `STNU.identity.msix` (and `STNU.cer`, if present) from it into `OUT_DIR`
//!    and enables `cfg(stnu_payload)` / `cfg(stnu_payload_cert)`, so
//!    `stnu-setup.exe` carries what it installs. Normal builds have no payload.

use std::path::{Path, PathBuf};

#[allow(dead_code, clippy::all, clippy::pedantic)]
#[path = "src/tray/art.rs"]
mod art;

/// Icon sizes in the exe's icon group (Explorer picks the best match).
const ICON_SIZES: [u32; 6] = [16, 24, 32, 48, 64, 256];

fn main() {
    let root = PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"));
    let out = PathBuf::from(std::env::var("OUT_DIR").expect("OUT_DIR"));
    let os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let env = std::env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    let msvc = os == "windows" && env == "msvc";
    println!("cargo:rerun-if-changed=src/tray/art.rs");

    for (bin, file) in [("stnu", "app.manifest"), ("stnu-cli", "cli.manifest"), ("stnu-setup", "setup.manifest")] {
        let manifest = root.join(file);
        println!("cargo:rerun-if-changed={}", manifest.display());
        if msvc {
            println!("cargo:rustc-link-arg-bin={bin}=/MANIFEST:EMBED");
            println!("cargo:rustc-link-arg-bin={bin}=/MANIFESTINPUT:{}", manifest.display());
        }
    }

    if msvc {
        let res = out.join("stnu-icon.res");
        std::fs::write(&res, icon_res()).expect("write icon .res");
        println!("cargo:rustc-link-arg-bins={}", res.display());
    }

    payload(&out);
}

/// Installer payload (see module docs).
fn payload(out: &Path) {
    println!("cargo:rustc-check-cfg=cfg(stnu_payload)");
    println!("cargo:rustc-check-cfg=cfg(stnu_payload_cert)");
    println!("cargo:rerun-if-env-changed=STNU_PAYLOAD_DIR");
    let Some(dir) = std::env::var_os("STNU_PAYLOAD_DIR").map(PathBuf::from) else { return };
    for name in ["stnu.exe", "STNU.identity.msix"] {
        let src = dir.join(name);
        println!("cargo:rerun-if-changed={}", src.display());
        std::fs::copy(&src, out.join(name)).unwrap_or_else(|e| panic!("STNU_PAYLOAD_DIR: {}: {e}", src.display()));
    }
    println!("cargo:rustc-cfg=stnu_payload");
    let cer = dir.join("STNU.cer");
    println!("cargo:rerun-if-changed={}", cer.display());
    if cer.exists() {
        std::fs::copy(&cer, out.join("STNU.cer")).expect("copy STNU.cer");
        println!("cargo:rustc-cfg=stnu_payload_cert");
    }
}

// ---------------------------------------------------------------------------
// Compiled resource (.res) writer: one RT_GROUP_ICON (id 1) + one RT_ICON per size.
// Format: https://learn.microsoft.com/windows/win32/menurc/resourceheader
// ---------------------------------------------------------------------------

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;
const LANG_EN_US: u16 = 0x0409;

fn icon_res() -> Vec<u8> {
    let mut res = Vec::new();
    // A .res file starts with an empty entry.
    entry(&mut res, 0, 0, 0, &[]);
    let mut group = Vec::new();
    group.extend_from_slice(&0u16.to_le_bytes()); // reserved
    group.extend_from_slice(&1u16.to_le_bytes()); // type: icon
    group.extend_from_slice(&u16::try_from(ICON_SIZES.len()).unwrap().to_le_bytes());
    for (i, &size) in ICON_SIZES.iter().enumerate() {
        let id = u16::try_from(i + 1).unwrap();
        let image = icon_image(size);
        entry(&mut res, RT_ICON, id, 0x1010, &image);
        let dim = if size >= 256 { 0 } else { u8::try_from(size).unwrap() };
        group.extend_from_slice(&[dim, dim, 0, 0]); // width, height, colours, reserved
        group.extend_from_slice(&1u16.to_le_bytes()); // planes
        group.extend_from_slice(&32u16.to_le_bytes()); // bits per pixel
        group.extend_from_slice(&u32::try_from(image.len()).unwrap().to_le_bytes());
        group.extend_from_slice(&id.to_le_bytes());
    }
    entry(&mut res, RT_GROUP_ICON, 1, 0x1030, &group);
    res
}

/// One resource entry with ordinal type and name.
fn entry(res: &mut Vec<u8>, kind: u16, name: u16, flags: u16, data: &[u8]) {
    res.extend_from_slice(&u32::try_from(data.len()).unwrap().to_le_bytes()); // DataSize
    res.extend_from_slice(&32u32.to_le_bytes()); // HeaderSize
    res.extend_from_slice(&[0xFF, 0xFF]);
    res.extend_from_slice(&kind.to_le_bytes());
    res.extend_from_slice(&[0xFF, 0xFF]);
    res.extend_from_slice(&name.to_le_bytes());
    res.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    res.extend_from_slice(&flags.to_le_bytes()); // MemoryFlags
    res.extend_from_slice(&if kind == 0 { 0 } else { LANG_EN_US }.to_le_bytes());
    res.extend_from_slice(&0u32.to_le_bytes()); // Version
    res.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    res.extend_from_slice(data);
    while !res.len().is_multiple_of(4) {
        res.push(0);
    }
}

/// A 32-bit DIB icon image: BITMAPINFOHEADER (height doubled), bottom-up BGRA
/// rows, then an all-zero AND mask (alpha does the masking).
fn icon_image(size: u32) -> Vec<u8> {
    let px = art::render_bgra_straight(art::IconKind::App, size);
    let mask_row = (size.div_ceil(32) * 4) as usize;
    let mut v = Vec::new();
    v.extend_from_slice(&40u32.to_le_bytes());
    v.extend_from_slice(&i32::try_from(size).unwrap().to_le_bytes());
    v.extend_from_slice(&i32::try_from(size * 2).unwrap().to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes()); // planes
    v.extend_from_slice(&32u16.to_le_bytes()); // bit count
    v.extend_from_slice(&0u32.to_le_bytes()); // BI_RGB
    v.extend_from_slice(&u32::try_from(px.len() * 4 + mask_row * size as usize).unwrap().to_le_bytes());
    v.extend_from_slice(&[0u8; 16]); // resolution + palette fields
    for y in (0..size as usize).rev() {
        for p in &px[y * size as usize..(y + 1) * size as usize] {
            v.extend_from_slice(p);
        }
    }
    v.resize(v.len() + mask_row * size as usize, 0);
    v
}
