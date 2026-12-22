// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Turns [`art`](super::art) pixels into Win32 `HICON`s.

use std::ffi::c_void;

use anyhow::{Context, Result};
use windows::Win32::Foundation::TRUE;
use windows::Win32::Graphics::Gdi::{
    BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateBitmap, CreateDIBSection, DIB_RGB_COLORS, DeleteObject, GetDC, ReleaseDC,
};
use windows::Win32::UI::WindowsAndMessaging::{CreateIconIndirect, DestroyIcon, GetSystemMetrics, HICON, ICONINFO, SM_CXSMICON};

use super::art::{self, IconKind};

/// One set of tray icons, destroyed on drop.
pub struct IconSet {
    idle: HICON,
    gaming: HICON,
    paused: HICON,
    warning: HICON,
}

impl IconSet {
    /// Renders all icons at the system small-icon size.
    ///
    /// # Errors
    /// GDI failures.
    pub fn new() -> Result<Self> {
        // SAFETY: plain metric query.
        let size = u32::try_from(unsafe { GetSystemMetrics(SM_CXSMICON) }).unwrap_or(16).max(16);
        Ok(Self {
            idle: make_icon(IconKind::Idle, size)?,
            gaming: make_icon(IconKind::Gaming, size)?,
            paused: make_icon(IconKind::Paused, size)?,
            warning: make_icon(IconKind::Warning, size)?,
        })
    }

    /// The handle for a state.
    #[must_use]
    pub fn get(&self, kind: IconKind) -> HICON {
        match kind {
            IconKind::Idle => self.idle,
            IconKind::Gaming | IconKind::App => self.gaming,
            IconKind::Paused => self.paused,
            IconKind::Warning => self.warning,
        }
    }
}

impl Drop for IconSet {
    fn drop(&mut self) {
        for h in [self.idle, self.gaming, self.paused, self.warning] {
            // SAFETY: icons created by CreateIconIndirect and owned by this set.
            unsafe {
                let _ = DestroyIcon(h);
            }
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
    // SAFETY: standard DIB section creation; `bits` points to size*size*4 bytes
    // owned by the bitmap, which we fill exactly once before handing it to
    // CreateIconIndirect (which copies it). Both bitmaps are deleted afterwards.
    unsafe {
        let mut bits: *mut c_void = std::ptr::null_mut();
        let hdc = GetDC(None);
        let color = CreateDIBSection(Some(hdc), &raw const bmi, DIB_RGB_COLORS, &raw mut bits, None, 0);
        ReleaseDC(None, hdc);
        let color = color.context("CreateDIBSection")?;
        std::ptr::copy_nonoverlapping(pixels.as_ptr().cast::<u8>(), bits.cast::<u8>(), pixels.len() * 4);
        // All-zero AND mask: with a 32-bit colour bitmap Windows uses its alpha channel.
        let mask = CreateBitmap(edge, edge, 1, 1, None);
        let info = ICONINFO { fIcon: TRUE, xHotspot: 0, yHotspot: 0, hbmMask: mask, hbmColor: color };
        let icon = CreateIconIndirect(&raw const info);
        let _ = DeleteObject(color.into());
        let _ = DeleteObject(mask.into());
        icon.context("CreateIconIndirect")
    }
}
