// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! The held-list window: a plain native window with a read-only
//! text box (newest first) and a "Clear all" button. Modeless; it runs on the
//! main thread's message pump like everything else.

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, RECT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    COLOR_BTNFACE, CreateFontW, DEFAULT_CHARSET, DeleteObject, FONT_CLIP_PRECISION, FONT_OUTPUT_PRECISION,
    FONT_QUALITY, FW_NORMAL, HBRUSH, HFONT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::WindowsAndMessaging::{
    BN_CLICKED, BS_PUSHBUTTON, CW_USEDEFAULT, CreateWindowExW, DefWindowProcW, DestroyWindow, ES_AUTOVSCROLL,
    ES_MULTILINE, ES_READONLY, GetClientRect, GetDlgItem, HMENU, IsWindow, MoveWindow, RegisterClassW, SW_SHOW,
    SW_SHOWNORMAL, SendMessageW, SetForegroundWindow, SetWindowTextW, ShowWindow, WINDOW_EX_STYLE, WINDOW_STYLE,
    WM_CLOSE, WM_COMMAND, WM_DESTROY, WM_SETFONT, WM_SIZE, WNDCLASSW, WS_BORDER, WS_CHILD, WS_OVERLAPPEDWINDOW,
    WS_TABSTOP, WS_VISIBLE, WS_VSCROLL,
};
use windows::core::{HSTRING, PCWSTR, w};

use super::shell::{UiCommand, push};

const CLASS: PCWSTR = w!("ShadowHawkX.STNU.HeldList");
const ID_TEXT: usize = 1001;
const ID_CLEAR: usize = 1002;
/// `EM_SETLIMITTEXT`: lift the 32K default text limit.
const EM_SETLIMITTEXT: u32 = 0x00C5;

extern "system" fn wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => {
            layout(hwnd);
            LRESULT(0)
        }
        WM_COMMAND if (wparam.0 & 0xFFFF) == ID_CLEAR && (wparam.0 >> 16) == BN_CLICKED as usize => {
            push(UiCommand::ClearHeld);
            LRESULT(0)
        }
        WM_CLOSE => {
            // SAFETY: destroying our own window.
            unsafe {
                let _ = DestroyWindow(hwnd);
            }
            LRESULT(0)
        }
        WM_DESTROY => {
            push(UiCommand::HeldWindowClosed);
            LRESULT(0)
        }
        // SAFETY: default handling.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// Places the text box and button for the current size and DPI.
fn layout(hwnd: HWND) {
    // SAFETY: queries/moves child windows of our own window.
    unsafe {
        let mut rc = RECT::default();
        if GetClientRect(hwnd, &raw mut rc).is_err() {
            return;
        }
        let scale = |v: i32| v * i32::try_from(GetDpiForWindow(hwnd)).unwrap_or(96) / 96;
        let (pad, bh, bw) = (scale(8), scale(30), scale(110));
        let (w, h) = (rc.right - rc.left, rc.bottom - rc.top);
        if let Ok(text) = child(hwnd, ID_TEXT) {
            let _ = MoveWindow(text, pad, pad, (w - 2 * pad).max(0), (h - 3 * pad - bh).max(0), true);
        }
        if let Ok(btn) = child(hwnd, ID_CLEAR) {
            let _ = MoveWindow(btn, (w - pad - bw).max(0), (h - pad - bh).max(0), bw, bh, true);
        }
    }
}

fn child(parent: HWND, id: usize) -> Result<HWND> {
    // SAFETY: looks up a child by control id.
    unsafe { GetDlgItem(Some(parent), i32::try_from(id).unwrap_or(0)).context("GetDlgItem") }
}

/// The window, if open.
#[derive(Default)]
pub struct HeldWindow {
    hwnd: Option<HWND>,
    font: Option<HFONT>,
    class_registered: bool,
}

impl HeldWindow {
    /// Opens (or brings to front) the window with `text`.
    ///
    /// # Errors
    /// Window creation failures.
    #[allow(clippy::too_many_lines)]
    pub fn show(&mut self, text: &str) -> Result<()> {
        if let Some(h) = self.hwnd
            // SAFETY: validity check of a handle we created.
            && unsafe { IsWindow(Some(h)).as_bool() }
        {
            self.set_text(text);
            // SAFETY: activating our own window.
            unsafe {
                let _ = ShowWindow(h, SW_SHOW);
                let _ = SetForegroundWindow(h);
            }
            return Ok(());
        }
        // SAFETY: standard window + child control creation on this thread.
        unsafe {
            let hinstance = GetModuleHandleW(None).context("GetModuleHandleW")?;
            if !self.class_registered {
                let wc = WNDCLASSW {
                    lpfnWndProc: Some(wndproc),
                    hInstance: hinstance.into(),
                    lpszClassName: CLASS,
                    hbrBackground: HBRUSH((COLOR_BTNFACE.0 + 1) as usize as *mut _),
                    ..Default::default()
                };
                if RegisterClassW(&raw const wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                    bail!("RegisterClassW (held list) failed");
                }
                self.class_registered = true;
            }
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(0),
                CLASS,
                w!("STNU – held notifications"),
                WS_OVERLAPPEDWINDOW,
                CW_USEDEFAULT,
                CW_USEDEFAULT,
                720,
                560,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .context("CreateWindowExW (held list)")?;
            let dpi = i32::try_from(GetDpiForWindow(hwnd)).unwrap_or(96);
            let font = CreateFontW(
                -(10 * dpi / 72),
                0,
                0,
                0,
                FW_NORMAL.0.cast_signed(),
                0,
                0,
                0,
                DEFAULT_CHARSET,
                FONT_OUTPUT_PRECISION::default(),
                FONT_CLIP_PRECISION::default(),
                FONT_QUALITY::default(),
                0,
                w!("Segoe UI"),
            );
            let text_style = WS_CHILD
                | WS_VISIBLE
                | WS_BORDER
                | WS_VSCROLL
                | WINDOW_STYLE((ES_MULTILINE | ES_READONLY | ES_AUTOVSCROLL) as u32);
            let edit = match CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("EDIT"),
                None,
                text_style,
                0,
                0,
                0,
                0,
                Some(hwnd),
                Some(HMENU(ID_TEXT as *mut _)),
                Some(hinstance.into()),
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    let _ = DeleteObject(font.into());
                    let _ = DestroyWindow(hwnd);
                    return Err(e).context("CreateWindowExW (text)");
                }
            };
            let btn = match CreateWindowExW(
                WINDOW_EX_STYLE(0),
                w!("BUTTON"),
                w!("Clear all"),
                WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(BS_PUSHBUTTON as u32),
                0,
                0,
                0,
                0,
                Some(hwnd),
                Some(HMENU(ID_CLEAR as *mut _)),
                Some(hinstance.into()),
                None,
            ) {
                Ok(h) => h,
                Err(e) => {
                    let _ = DeleteObject(font.into());
                    let _ = DestroyWindow(hwnd);
                    return Err(e).context("CreateWindowExW (button)");
                }
            };
            for c in [edit, btn] {
                SendMessageW(c, WM_SETFONT, Some(WPARAM(font.0 as usize)), Some(LPARAM(1)));
            }
            SendMessageW(edit, EM_SETLIMITTEXT, Some(WPARAM(0)), Some(LPARAM(0)));
            self.hwnd = Some(hwnd);
            if let Some(old) = self.font.replace(font) {
                let _ = DeleteObject(old.into());
            }
            self.set_text(text);
            layout(hwnd);
            // The first ShowWindow in a process may be overridden by how the
            // process was launched (e.g. hidden); the second call is honoured.
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
            let _ = SetForegroundWindow(hwnd);
        }
        Ok(())
    }

    /// True while the window is open.
    #[must_use]
    pub fn is_open(&self) -> bool {
        self.hwnd.is_some()
    }

    /// Replaces the text if the window is open.
    pub fn set_text(&self, text: &str) {
        if let Some(h) = self.hwnd
            && let Ok(edit) = child(h, ID_TEXT)
        {
            // SAFETY: sets text on our own child control.
            unsafe {
                let _ = SetWindowTextW(edit, &HSTRING::from(text));
            }
        }
    }

    /// Called when the window reports it was destroyed.
    pub fn closed(&mut self) {
        self.hwnd = None;
    }

    /// Closes it (shutdown).
    pub fn close(&mut self) {
        if let Some(h) = self.hwnd.take() {
            // SAFETY: destroying our own window.
            unsafe {
                let _ = DestroyWindow(h);
            }
        }
    }
}

impl Drop for HeldWindow {
    fn drop(&mut self) {
        self.close();
        if let Some(f) = self.font.take() {
            // SAFETY: font created by us, no longer selected into any window.
            unsafe {
                let _ = DeleteObject(f.into());
            }
        }
    }
}
