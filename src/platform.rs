// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Platform abstraction: keep Win32/WinRT behind traits.
//!
//! The detector and state machine only see the plain types and the
//! [`SystemProbe`] trait defined here, so they can be tested with fakes. The
//! Windows-only helpers below (`registry`, drive letters, process liveness,
//! known folders, message boxes) are compiled only on Windows.

use std::path::Path;

/// Writes `bytes` to `path` atomically (sibling `.tmp` file + rename).
///
/// Creates parent directories if missing and removes the temporary file if
/// the rename fails.
///
/// # Errors
/// I/O errors creating directories, writing the temp file, or renaming it.
pub(crate) fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let mut name = path.file_name().unwrap_or_default().to_os_string();
    name.push(".tmp");
    let tmp = path.with_file_name(name);
    if let Err(e) = std::fs::write(&tmp, bytes) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(())
}

/// What we know about the window in the foreground.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForegroundInfo {
    /// Owning process id.
    pub pid: u32,
    /// Full exe path, or `None` if the process could not be opened
    /// (elevated/protected). Then only QUNS + geometry signals apply.
    pub exe_path: Option<String>,
    /// Window class name (for diagnostics and shell detection).
    pub class_name: String,
    /// True for the desktop, taskbar and other shell windows (ignored).
    pub is_shell: bool,
    /// True if the window rectangle covers its whole monitor (borderless check, signal D).
    pub covers_monitor: bool,
}

/// Result of `SHQueryUserNotificationState` (spec signals C and E).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NotificationState {
    /// `QUNS_NOT_PRESENT`: screen saver or locked.
    NotPresent,
    /// `QUNS_BUSY`: a full-screen application is running.
    Busy,
    /// `QUNS_RUNNING_D3D_FULL_SCREEN`: exclusive-mode Direct3D full screen.
    D3dFullScreen,
    /// `QUNS_PRESENTATION_MODE`.
    PresentationMode,
    /// `QUNS_ACCEPTS_NOTIFICATIONS`: nothing special going on.
    AcceptsNotifications,
    /// `QUNS_QUIET_TIME`: first-hour-after-setup quiet time.
    QuietTime,
    /// `QUNS_APP`: a Windows Store app is running full screen.
    App,
    /// A value this build doesn't know.
    Unknown(i32),
}

impl NotificationState {
    /// Maps the raw `QUERY_USER_NOTIFICATION_STATE` value.
    #[must_use]
    pub fn from_raw(v: i32) -> Self {
        match v {
            1 => Self::NotPresent,
            2 => Self::Busy,
            3 => Self::D3dFullScreen,
            4 => Self::PresentationMode,
            5 => Self::AcceptsNotifications,
            6 => Self::QuietTime,
            7 => Self::App,
            other => Self::Unknown(other),
        }
    }
}

/// Everything the detector needs from the operating system.
pub trait SystemProbe {
    /// The current foreground window, or `None` if there is none.
    fn foreground(&self) -> Option<ForegroundInfo>;
    /// `SHQueryUserNotificationState`, or `None` if the call failed.
    fn notification_state(&self) -> Option<NotificationState>;
    /// True if the process is still running. Unknown → true (the grace period
    /// and watchdog still end the session, so "unknown" can't get stuck).
    fn is_process_alive(&self, pid: u32) -> bool;
}

/// Drive letters of fixed/local drives, e.g. `['C', 'D']`.
///
/// Filters with `GetDriveTypeW` so disconnected network shares or empty
/// removable drives are skipped (avoids stalling the UI thread).
#[cfg(windows)]
#[must_use]
pub fn fixed_drive_letters() -> Vec<char> {
    use windows::Win32::Storage::FileSystem::{GetDriveTypeW, GetLogicalDrives};
    use windows::core::PCWSTR;
    const DRIVE_FIXED: u32 = 3;
    // SAFETY: no arguments; returns a bitmask.
    let mask = unsafe { GetLogicalDrives() };
    (0..26u8)
        .filter(|i| mask & (1 << i) != 0)
        .filter(|i| {
            let root = [u16::from(b'A' + i), u16::from(b':'), u16::from(b'\\'), 0];
            // SAFETY: NUL-terminated drive root string.
            unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == DRIVE_FIXED }
        })
        .map(|i| char::from(b'A' + i))
        .collect()
}

/// Checks whether a process is still running.
#[cfg(windows)]
#[must_use]
pub fn is_process_alive(pid: u32) -> bool {
    use windows::Win32::Foundation::{CloseHandle, ERROR_INVALID_PARAMETER, WAIT_TIMEOUT};
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_SYNCHRONIZE, WaitForSingleObject};

    // SAFETY: OpenProcess/WaitForSingleObject/CloseHandle with a handle we own.
    unsafe {
        match OpenProcess(PROCESS_SYNCHRONIZE, false, pid) {
            Ok(h) => {
                let alive = WaitForSingleObject(h, 0) == WAIT_TIMEOUT;
                let _ = CloseHandle(h);
                alive
            }
            // The pid no longer exists.
            Err(e) if e.code() == ERROR_INVALID_PARAMETER.to_hresult() => false,
            // Access denied etc.: assume alive (grace/watchdog still apply).
            Err(_) => true,
        }
    }
}

/// Resolves a Windows known folder (wraps `SHGetKnownFolderPath` + `CoTaskMemFree`).
#[cfg(windows)]
pub(crate) fn known_folder(id: &windows::core::GUID) -> anyhow::Result<std::path::PathBuf> {
    use anyhow::Context;
    use std::ffi::c_void;
    use windows::Win32::System::Com::CoTaskMemFree;
    use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    // SAFETY: the returned buffer is owned by us and freed with CoTaskMemFree.
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).context("SHGetKnownFolderPath")?;
        let path = std::path::PathBuf::from(p.to_string().unwrap_or_default());
        CoTaskMemFree(Some(p.0.cast::<c_void>()));
        Ok(path)
    }
}

/// Shows a modal `MessageBoxW`; returns `true` when the user clicked Yes.
#[cfg(windows)]
pub(crate) fn message_box(
    caption: &str,
    text: &str,
    style: windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE,
) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{IDYES, MessageBoxW};
    use windows::core::HSTRING;
    // SAFETY: modal message box with HSTRING-backed NUL-terminated UTF-16 strings.
    unsafe { MessageBoxW(None, &HSTRING::from(text), &HSTRING::from(caption), style) == IDYES }
}

/// Minimal read-only registry helpers.
#[cfg(windows)]
pub mod registry {
    use windows::Win32::Foundation::ERROR_SUCCESS;
    use windows::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, HKEY_LOCAL_MACHINE, KEY_READ, RRF_RT_REG_EXPAND_SZ, RRF_RT_REG_SZ, RegCloseKey,
        RegEnumKeyExW, RegGetValueW, RegOpenKeyExW,
    };
    use windows::core::{HSTRING, PWSTR};

    /// An open registry key, closed automatically on drop.
    struct RegKey(HKEY);

    impl Drop for RegKey {
        fn drop(&mut self) {
            // SAFETY: handle opened by RegOpenKeyExW, closed once.
            unsafe {
                let _ = RegCloseKey(self.0);
            }
        }
    }

    /// Which registry hive to read.
    #[derive(Debug, Clone, Copy)]
    pub enum Hive {
        CurrentUser,
        LocalMachine,
    }

    impl Hive {
        fn handle(self) -> HKEY {
            match self {
                Self::CurrentUser => HKEY_CURRENT_USER,
                Self::LocalMachine => HKEY_LOCAL_MACHINE,
            }
        }
    }

    /// Reads a string value; `None` if missing or not a string.
    #[must_use]
    pub fn read_string(hive: Hive, subkey: &str, value: &str) -> Option<String> {
        let (sk, val) = (HSTRING::from(subkey), HSTRING::from(value));
        let flags = RRF_RT_REG_SZ | RRF_RT_REG_EXPAND_SZ;
        let mut size = 0u32;
        // SAFETY: first call queries the size; second fills a buffer of that size.
        unsafe {
            if RegGetValueW(hive.handle(), &sk, &val, flags, None, None, Some(&raw mut size)) != ERROR_SUCCESS
                || size == 0
            {
                return None;
            }
            let mut buf = vec![0u16; (size as usize).div_ceil(2)];
            if RegGetValueW(hive.handle(), &sk, &val, flags, None, Some(buf.as_mut_ptr().cast()), Some(&raw mut size))
                != ERROR_SUCCESS
            {
                return None;
            }
            let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
            Some(String::from_utf16_lossy(&buf[..len]))
        }
    }

    /// Names of the direct subkeys of `subkey`; empty if it doesn't exist.
    #[must_use]
    pub fn subkeys(hive: Hive, subkey: &str) -> Vec<String> {
        let sk = HSTRING::from(subkey);
        let mut key = HKEY::default();
        let mut out = Vec::new();
        // SAFETY: open/enumerate a key handle owned by `RegKey` (closed on drop).
        unsafe {
            if RegOpenKeyExW(hive.handle(), &sk, None, KEY_READ, &raw mut key).is_err() {
                return out;
            }
            let key = RegKey(key);
            let mut index = 0u32;
            loop {
                let mut name = [0u16; 256];
                let mut len = u32::try_from(name.len()).unwrap_or(0);
                let rc =
                    RegEnumKeyExW(key.0, index, Some(PWSTR(name.as_mut_ptr())), &raw mut len, None, None, None, None);
                if rc != ERROR_SUCCESS {
                    break;
                }
                out.push(String::from_utf16_lossy(&name[..len as usize]));
                index += 1;
            }
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_quns_values() {
        assert_eq!(NotificationState::from_raw(3), NotificationState::D3dFullScreen);
        assert_eq!(NotificationState::from_raw(2), NotificationState::Busy);
        assert_eq!(NotificationState::from_raw(42), NotificationState::Unknown(42));
    }
}
