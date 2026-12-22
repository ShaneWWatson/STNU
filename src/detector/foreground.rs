// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Foreground window inspection (Win32). Documented APIs only:
//! `GetForegroundWindow`, `GetWindowThreadProcessId`, `OpenProcess`
//! (`PROCESS_QUERY_LIMITED_INFORMATION`), `QueryFullProcessImageNameW`,
//! `GetClassNameW`, `GetWindowRect`, `MonitorFromWindow`, `GetMonitorInfoW`.

use windows::Win32::Foundation::{CloseHandle, HWND, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow};
use windows::Win32::System::Threading::{
    OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::WindowsAndMessaging::{
    GetClassNameW, GetDesktopWindow, GetForegroundWindow, GetShellWindow, GetWindowRect, GetWindowThreadProcessId, IsIconic,
};
use windows::core::PWSTR;

use crate::platform::ForegroundInfo;

/// Window classes that belong to the desktop/taskbar, never a game.
const SHELL_CLASSES: &[&str] = &["Progman", "WorkerW", "Shell_TrayWnd", "Shell_SecondaryTrayWnd"];

/// Reads the current foreground window. `None` if there is none or it has no owning process.
#[must_use]
pub fn query() -> Option<ForegroundInfo> {
    // SAFETY: plain query; returns a null HWND when there is no foreground window.
    let hwnd = unsafe { GetForegroundWindow() };
    if hwnd.is_invalid() {
        return None;
    }
    let mut pid = 0u32;
    // SAFETY: hwnd is a window handle from the system; pid is a valid out pointer.
    unsafe { GetWindowThreadProcessId(hwnd, Some(&raw mut pid)) };
    if pid == 0 {
        return None;
    }
    let class_name = class_name(hwnd);
    // SAFETY: plain queries.
    let is_shell = unsafe { hwnd == GetShellWindow() || hwnd == GetDesktopWindow() } || SHELL_CLASSES.contains(&class_name.as_str());
    Some(ForegroundInfo { pid, exe_path: exe_path(pid), class_name, is_shell, covers_monitor: covers_monitor(hwnd) })
}

/// Full image path of a process, or `None` (elevated/protected/exited).
#[must_use]
pub fn exe_path(pid: u32) -> Option<String> {
    // SAFETY: open with the least privilege that allows the query; handle closed below.
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = u32::try_from(buf.len()).unwrap_or(u32::MAX);
        let ok = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, PWSTR(buf.as_mut_ptr()), &raw mut len).is_ok();
        let _ = CloseHandle(h);
        ok.then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

fn class_name(hwnd: HWND) -> String {
    let mut buf = [0u16; 256];
    // SAFETY: buffer is valid for its length.
    let n = unsafe { GetClassNameW(hwnd, &mut buf) };
    String::from_utf16_lossy(&buf[..usize::try_from(n).unwrap_or(0)])
}

/// Signal D: the window rectangle covers its whole monitor (borderless or
/// exclusive full screen). Minimised windows never count.
fn covers_monitor(hwnd: HWND) -> bool {
    // SAFETY: valid out structs; failures return false.
    unsafe {
        if IsIconic(hwnd).as_bool() {
            return false;
        }
        let mut wr = RECT::default();
        if GetWindowRect(hwnd, &raw mut wr).is_err() {
            return false;
        }
        let mon = MonitorFromWindow(hwnd, MONITOR_DEFAULTTONEAREST);
        let mut mi = MONITORINFO { cbSize: u32::try_from(size_of::<MONITORINFO>()).unwrap_or(0), ..Default::default() };
        if !GetMonitorInfoW(mon, &raw mut mi).as_bool() {
            return false;
        }
        rect_covers(&wr, &mi.rcMonitor)
    }
}

/// True if `outer` contains `inner` entirely.
fn rect_covers(outer: &RECT, inner: &RECT) -> bool {
    outer.left <= inner.left && outer.top <= inner.top && outer.right >= inner.right && outer.bottom >= inner.bottom
}

#[cfg(test)]
mod tests {
    use super::*;

    fn r(left: i32, top: i32, right: i32, bottom: i32) -> RECT {
        RECT { left, top, right, bottom }
    }

    #[test]
    fn rect_cover_rules() {
        let mon = r(0, 0, 2560, 1440);
        assert!(rect_covers(&r(0, 0, 2560, 1440), &mon), "exact fit (borderless)");
        assert!(rect_covers(&r(-8, -8, 2568, 1448), &mon), "maximised-style overhang still covers");
        assert!(!rect_covers(&r(0, 0, 2560, 1400), &mon), "taskbar visible → not covering");
        let second = r(2560, 0, 4480, 1080);
        assert!(rect_covers(&r(2560, 0, 4480, 1080), &second), "second monitor");
    }
}
