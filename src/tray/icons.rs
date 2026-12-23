// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Turns [`art`] pixels into Win32 `HICON`s.

use std::ffi::c_void;

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::TRUE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject, GetDC,
    ReleaseDC,
};
use windows::Win32::UI::HiDpi::{GetDpiForSystem, GetSystemMetricsForDpi};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, HICON, ICONINFO, SM_CXSMICON};

use super::art::{self, IconKind};

/// Owns one `HICON` and destroys it on drop (prevents leaks on partial init).
struct OwnedIcon(HICON);

impl Drop for OwnedIcon {
    fn drop(&mut self) {
        // SAFETY: icon created by CreateIconIndirect and owned by this wrapper.
        unsafe {
            let _ = DestroyIcon(self.0);
        }
    }
}

/// One set of tray icons, destroyed on drop.
pub struct IconSet {
    idle: OwnedIcon,
    gaming: OwnedIcon,
    paused: OwnedIcon,
    warning: OwnedIcon,
}

impl IconSet {
    /// Renders all icons at the system small-icon size.
    ///
    /// # Errors
    /// GDI failures.
    pub fn new() -> Result<Self> {
        // SAFETY: plain DPI and metric queries.
        let dpi = unsafe { GetDpiForSystem() }.max(96);
        let size = u32::try_from(unsafe { GetSystemMetricsForDpi(SM_CXSMICON, dpi) }).unwrap_or(16).max(16);
        Ok(Self {
            idle: OwnedIcon(make_icon(IconKind::Idle, size)?),
            gaming: OwnedIcon(make_icon(IconKind::Gaming, size)?),
            paused: OwnedIcon(make_icon(IconKind::Paused, size)?),
            warning: OwnedIcon(make_icon(IconKind::Warning, size)?),
        })
    }

    /// The handle for a state.
    #[must_use]
    pub fn get(&self, kind: IconKind) -> HICON {
        match kind {
            IconKind::Idle => self.idle.0,
            IconKind::Gaming | IconKind::App => self.gaming.0,
            IconKind::Paused => self.paused.0,
            IconKind::Warning => self.warning.0,
        }
    }
}

fn make_icon(kind: IconKind, size: u32) -> Result<HICON> {
    let pixels = art::render(kind, size);
    let edge = i32::try_from(size).context("icon size")?;
    let bmi = BITMAPINFO {
        bmiHeader: BITMAPINFOHEADER {
            biSize: u32::try_from(size_of::<BITMAPINFOHEADER>()).unwrap_or(40),
            biWidth: edge,
            biHeight: -edge, // negative = top-down rows, matching `art::render`
            biPlanes: 1,
            biBitCount: 32,
            biCompression: BI_RGB.0,
            ..Default::default()
        },
        ..Default::default()
    };
    // Explicit zero-initialised monochrome AND mask (CreateBitmap rows are WORD/16-bit aligned).
    let mask_row_bytes = (size as usize).div_ceil(16) * 2;
    let mask_bits = vec![0u8; mask_row_bytes * size as usize];
    // SAFETY: standard DIB section creation; `bits` is checked non-null and points to
    // size*size*4 bytes owned by the bitmap, which we fill exactly once before handing
    // it to CreateIconIndirect (which copies it). Both bitmaps are deleted afterwards.
    unsafe {
        let mut bits: *mut c_void = std::ptr::null_mut();
        let hdc = GetDC(None);
        let color = CreateDIBSection(Some(hdc), &raw const bmi, DIB_RGB_COLORS, &raw mut bits, None, 0);
        ReleaseDC(None, hdc);
        let color = color.context("CreateDIBSection")?;
        if bits.is_null() {
            let _ = DeleteObject(color.into());
            bail!("CreateDIBSection returned null bits");
        }
        std::ptr::copy_nonoverlapping(pixels.as_ptr().cast::<u8>(), bits.cast::<u8>(), pixels.len() * 4);
        // All-zero AND mask: with a 32-bit colour bitmap Windows uses its alpha channel.
        let mask = CreateBitmap(edge, edge, 1, 1, Some(mask_bits.as_ptr().cast()));
        if mask.is_invalid() {
            let _ = DeleteObject(color.into());
            bail!("CreateBitmap (icon mask) failed");
        }
        let info = ICONINFO { fIcon: TRUE, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&raw const info);
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon.context("CreateIconIndirect")
    }
}
