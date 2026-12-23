// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Win32 plumbing for the tray: a hidden window that receives tray-icon
//! callbacks, the notification-area icon itself (`Shell_NotifyIconW`), the
//! popup menu, and the UI command queue that window procedures push into.
//! Documented APIs only.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};

use anyhow::{Context, Result, bail};
use windows::Win32::Foundation::{ERROR_CLASS_ALREADY_EXISTS, GetLastError, HWND, LPARAM, LRESULT, POINT, WPARAM};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Shell::{
    NIF_ICON, NIF_INFO, NIF_MESSAGE, NIF_SHOWTIP, NIF_TIP, NIIF_INFO, NIIF_WARNING, NIM_ADD, NIM_DELETE, NIM_MODIFY,
    NIM_SETVERSION, NIN_BALLOONUSERCLICK, NIN_SELECT, NOTIFYICON_VERSION_4, NOTIFYICONDATAW, Shell_NotifyIconW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    AppendMenuW, CreatePopupMenu, CreateWindowExW, DefWindowProcW, DestroyMenu, DestroyWindow, EndMenu, GetCursorPos,
    HICON, KillTimer, MENU_ITEM_FLAGS, MF_CHECKED, MF_GRAYED, MF_SEPARATOR, MF_STRING, PostMessageW, RegisterClassW,
    RegisterWindowMessageW, SetForegroundWindow, SetTimer, TPM_BOTTOMALIGN, TPM_RETURNCMD, TPM_RIGHTBUTTON,
    TrackPopupMenuEx, UnregisterClassW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_APP, WM_CLOSE, WM_CONTEXTMENU, WM_ENDSESSION,
    WM_NULL, WM_QUERYENDSESSION, WM_TIMER, WNDCLASSW,
};
use windows::core::{HSTRING, PCWSTR, w};

/// Window class of the hidden tray window (also used to find a running instance).
pub const TRAY_CLASS: PCWSTR = w!("ShadowHawkX.STNU.Tray");
/// Callback message for tray-icon events.
const WM_TRAY: u32 = WM_APP + 1;
/// Posted by a second instance (or toast activation) to show the held list.
pub const WM_STNU_SHOW_HELD: u32 = WM_APP + 2;
/// `NIN_KEYSELECT` = `NIN_SELECT | NINF_KEY` (shellapi.h); not exported by windows-rs.
const NIN_KEYSELECT: u32 = NIN_SELECT | 1;
/// Menu auto-close timer (keeps the engine's watchdog from seeing a stall).
const MENU_TIMER: usize = 1;
const MENU_TIMEOUT_MS: u32 = 20_000;

/// Something the user asked for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UiCommand {
    ShowMenu,
    ViewHeld,
    ClearHeld,
    HeldWindowClosed,
    ReAddIcon,
    Quit,
}

static UI_QUEUE: Mutex<Vec<UiCommand>> = Mutex::new(Vec::new());
static TASKBAR_CREATED: AtomicU32 = AtomicU32::new(0);
static TRAY_HWND: AtomicIsize = AtomicIsize::new(0);
static BALLOON_OPENS_HELD: AtomicBool = AtomicBool::new(false);

/// True if there is at least one queued UI command waiting to be processed.
#[must_use]
pub fn has_pending() -> bool {
    UI_QUEUE.lock().is_ok_and(|q| !q.is_empty())
}

/// Queues a command (any thread) and wakes the UI thread.
pub fn push(cmd: UiCommand) {
    if let Ok(mut q) = UI_QUEUE.lock() {
        q.push(cmd);
    }
    let raw = TRAY_HWND.load(Ordering::SeqCst);
    if raw != 0 {
        // SAFETY: posting WM_NULL to our own window just wakes the message wait.
        unsafe {
            let _ = PostMessageW(Some(HWND(raw as *mut _)), WM_NULL, WPARAM(0), LPARAM(0));
        }
    }
}

/// Takes all queued commands.
pub fn drain() -> Vec<UiCommand> {
    UI_QUEUE.lock().map_or_else(|_| Vec::new(), |mut q| std::mem::take(&mut *q))
}

extern "system" fn tray_wndproc(hwnd: HWND, msg: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match msg {
        WM_TRAY => {
            // NOTIFYICON_VERSION_4: LOWORD(lParam) is the event.
            #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // masked to 16 bits
            let event = (lparam.0 & 0xFFFF) as u32;
            match event {
                WM_CONTEXTMENU | NIN_SELECT | NIN_KEYSELECT => push(UiCommand::ShowMenu),
                NIN_BALLOONUSERCLICK if BALLOON_OPENS_HELD.load(Ordering::SeqCst) => {
                    push(UiCommand::ViewHeld);
                }
                _ => {}
            }
            LRESULT(0)
        }
        WM_STNU_SHOW_HELD => {
            push(UiCommand::ViewHeld);
            LRESULT(0)
        }
        WM_TIMER if wparam.0 == MENU_TIMER => {
            // SAFETY: closes the menu that TrackPopupMenuEx is showing on this thread.
            unsafe {
                let _ = EndMenu();
            }
            LRESULT(0)
        }
        WM_QUERYENDSESSION => LRESULT(1),
        WM_ENDSESSION => {
            // wParam == 0 means the shutdown/logoff was cancelled by another app.
            if wparam.0 != 0 {
                push(UiCommand::Quit);
            }
            LRESULT(0)
        }
        WM_CLOSE => {
            push(UiCommand::Quit);
            LRESULT(0)
        }
        m if m != 0 && m == TASKBAR_CREATED.load(Ordering::SeqCst) => {
            // Explorer restarted: the icon is gone and must be added again.
            push(UiCommand::ReAddIcon);
            LRESULT(0)
        }
        // SAFETY: default handling for everything else.
        _ => unsafe { DefWindowProcW(hwnd, msg, wparam, lparam) },
    }
}

/// A menu entry.
pub struct MenuItem {
    pub id: u32,
    pub text: String,
    pub enabled: bool,
    pub checked: bool,
}

impl MenuItem {
    #[must_use]
    pub fn new(id: u32, text: impl Into<String>) -> Self {
        Self { id, text: text.into(), enabled: true, checked: false }
    }
    #[must_use]
    pub fn disabled(mut self) -> Self {
        self.enabled = false;
        self
    }
}

/// `None` in a menu list = separator.
pub type Menu = Vec<Option<MenuItem>>;

/// The hidden window plus the notification-area icon.
pub struct Tray {
    hwnd: HWND,
    icon: HICON,
    tip: String,
}

impl Tray {
    /// Creates the hidden window and adds the icon.
    ///
    /// # Errors
    /// Window creation or `Shell_NotifyIconW` failure.
    pub fn new(icon: HICON, tip: &str) -> Result<Self> {
        // SAFETY: standard window-class registration and hidden window creation.
        let hwnd = unsafe {
            let hinstance = GetModuleHandleW(None).context("GetModuleHandleW")?;
            let wc = WNDCLASSW {
                lpfnWndProc: Some(tray_wndproc),
                hInstance: hinstance.into(),
                lpszClassName: TRAY_CLASS,
                ..Default::default()
            };
            if RegisterClassW(&raw const wc) == 0 && GetLastError() != ERROR_CLASS_ALREADY_EXISTS {
                bail!("RegisterClassW failed");
            }
            TASKBAR_CREATED.store(RegisterWindowMessageW(w!("TaskbarCreated")), Ordering::SeqCst);
            CreateWindowExW(
                WINDOW_EX_STYLE(0),
                TRAY_CLASS,
                w!("STNU"),
                WINDOW_STYLE(0),
                0,
                0,
                0,
                0,
                None,
                None,
                Some(hinstance.into()),
                None,
            )
            .context("CreateWindowExW (tray)")?
        };
        TRAY_HWND.store(hwnd.0 as isize, Ordering::SeqCst);
        let tray = Self { hwnd, icon, tip: tip.to_owned() };
        tray.add()?;
        Ok(tray)
    }

    fn base(&self) -> NOTIFYICONDATAW {
        NOTIFYICONDATAW {
            cbSize: u32::try_from(size_of::<NOTIFYICONDATAW>()).unwrap_or(0),
            hWnd: self.hwnd,
            uID: 1,
            ..Default::default()
        }
    }

    /// Adds the icon (also after an Explorer restart).
    ///
    /// # Errors
    /// If the shell refuses the icon.
    pub fn add(&self) -> Result<()> {
        let mut nid = self.base();
        nid.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        nid.uCallbackMessage = WM_TRAY;
        nid.hIcon = self.icon;
        copy_wide(&mut nid.szTip, &self.tip);
        // SAFETY: nid is fully initialised; these calls only read it.
        unsafe {
            if !Shell_NotifyIconW(NIM_ADD, &raw const nid).as_bool() {
                bail!("Shell_NotifyIconW(NIM_ADD) failed");
            }
            nid.Anonymous.uVersion = NOTIFYICON_VERSION_4;
            let _ = Shell_NotifyIconW(NIM_SETVERSION, &raw const nid);
        }
        Ok(())
    }

    /// Changes icon and tooltip.
    pub fn update(&mut self, icon: HICON, tip: &str) {
        self.icon = icon;
        tip.clone_into(&mut self.tip);
        let mut nid = self.base();
        nid.uFlags = NIF_ICON | NIF_TIP | NIF_SHOWTIP;
        nid.hIcon = icon;
        copy_wide(&mut nid.szTip, tip);
        // SAFETY: modifies our own icon.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &raw const nid);
        }
    }

    /// Shows a balloon (Windows shows it as a notification from the tray app).
    /// When `open_held_on_click` is true, clicking the balloon opens the held list.
    pub fn balloon(&self, title: &str, text: &str, warning: bool, open_held_on_click: bool) {
        BALLOON_OPENS_HELD.store(open_held_on_click, Ordering::SeqCst);
        let mut nid = self.base();
        nid.uFlags = NIF_INFO;
        copy_wide(&mut nid.szInfoTitle, title);
        copy_wide(&mut nid.szInfo, text);
        nid.dwInfoFlags = if warning { NIIF_WARNING } else { NIIF_INFO };
        // SAFETY: modifies our own icon.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_MODIFY, &raw const nid);
        }
    }

    /// Shows a popup menu at the cursor and returns the chosen id (0 = none).
    /// The menu closes itself after 20 s so the engine never stalls.
    #[must_use]
    pub fn show_menu(&self, items: &Menu) -> u32 {
        // SAFETY: menu created, shown modally on this thread, then destroyed.
        unsafe {
            let Ok(menu) = CreatePopupMenu() else { return 0 };
            for item in items {
                match item {
                    None => {
                        let _ = AppendMenuW(menu, MF_SEPARATOR, 0, None);
                    }
                    Some(i) => {
                        let mut flags: MENU_ITEM_FLAGS = MF_STRING;
                        if !i.enabled {
                            flags |= MF_GRAYED;
                        }
                        if i.checked {
                            flags |= MF_CHECKED;
                        }
                        let _ = AppendMenuW(menu, flags, i.id as usize, &HSTRING::from(&i.text));
                    }
                }
            }
            let mut pt = POINT::default();
            let _ = GetCursorPos(&raw mut pt);
            // Required so the menu closes when the user clicks elsewhere.
            let _ = SetForegroundWindow(self.hwnd);
            SetTimer(Some(self.hwnd), MENU_TIMER, MENU_TIMEOUT_MS, None);
            let chosen = TrackPopupMenuEx(
                menu,
                (TPM_RETURNCMD | TPM_RIGHTBUTTON | TPM_BOTTOMALIGN).0,
                pt.x,
                pt.y,
                self.hwnd,
                None,
            );
            let _ = KillTimer(Some(self.hwnd), MENU_TIMER);
            let _ = PostMessageW(Some(self.hwnd), WM_NULL, WPARAM(0), LPARAM(0));
            let _ = DestroyMenu(menu);
            u32::try_from(chosen.0).unwrap_or(0)
        }
    }
}

impl Drop for Tray {
    fn drop(&mut self) {
        let nid = self.base();
        TRAY_HWND.store(0, Ordering::SeqCst);
        // SAFETY: removes our icon, destroys our window, and unregisters its class.
        unsafe {
            let _ = Shell_NotifyIconW(NIM_DELETE, &raw const nid);
            let _ = DestroyWindow(self.hwnd);
            if let Ok(hinstance) = GetModuleHandleW(None) {
                let _ = UnregisterClassW(TRAY_CLASS, Some(hinstance.into()));
            }
        }
    }
}

/// Copies `s` into a fixed buffer, truncating without splitting UTF-16
/// surrogate pairs and always NUL-terminating.
fn copy_wide<const N: usize>(dst: &mut [u16; N], s: &str) {
    let mut n = 0;
    for (d, c) in dst.iter_mut().zip(s.encode_utf16().take(N - 1)) {
        *d = c;
        n += 1;
    }
    if n > 0 && (0xD800..=0xDBFF).contains(&dst[n - 1]) {
        n -= 1;
    }
    dst[n] = 0;
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copy_wide_truncates_and_terminates() {
        let mut buf = [0xFFFFu16; 8];
        copy_wide(&mut buf, "abcdefghijk");
        assert_eq!(String::from_utf16_lossy(&buf[..7]), "abcdefg");
        assert_eq!(buf[7], 0);
        copy_wide(&mut buf, "hi");
        assert_eq!(&buf[..3], &[u16::from(b'h'), u16::from(b'i'), 0]);
        // Must not leave a dangling high surrogate when truncating an emoji.
        let mut small = [0xFFFFu16; 3];
        copy_wide(&mut small, "a😀b");
        assert_eq!(small[..2], [u16::from(b'a'), 0]);
    }

    #[test]
    fn queue_round_trip() {
        push(UiCommand::ViewHeld);
        push(UiCommand::Quit);
        let q = drain();
        assert!(q.ends_with(&[UiCommand::ViewHeld, UiCommand::Quit]));
        assert_eq!(drain(), Vec::<UiCommand>::new());
    }
}
