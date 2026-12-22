// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Thin wrapper over `Windows.UI.Notifications.Management.UserNotificationListener`.
//!
//! Converts `WinRT` objects into the plain [`Toast`] struct so the rest of the
//! spike never touches COM types directly.

use std::collections::HashSet;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use windows::ApplicationModel::Package;
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{KnownNotificationBindings, NotificationKinds, UserNotification};
use windows::Win32::System::SystemInformation::{GetLocalTime, GetSystemTimePreciseAsFileTime};

use crate::apartment::wait;

/// A snapshot of one toast in the notification center.
#[derive(Debug, Clone)]
pub struct Toast {
    /// Listener-assigned id (stable while the toast exists).
    pub id: u32,
    /// App display name, e.g. "Discord".
    pub app_name: String,
    /// App User Model ID of the sender.
    pub aumid: String,
    /// `CreationTime` in 100 ns ticks since 1601-01-01 UTC.
    pub created_ticks: i64,
    /// Text elements of the `ToastGeneric` binding (title first, then body lines).
    pub texts: Vec<String>,
}

/// Current time in the same tick format as [`Toast::created_ticks`].
#[must_use]
pub fn now_ticks() -> i64 {
    // SAFETY: simple FFI call with no arguments.
    let ft = unsafe { GetSystemTimePreciseAsFileTime() };
    (i64::from(ft.dwHighDateTime) << 32) | i64::from(ft.dwLowDateTime)
}

/// Local wall-clock time as `HH:MM:SS.mmm`, for lining up with other tools' logs.
#[must_use]
pub fn local_clock() -> String {
    // SAFETY: simple FFI call with no arguments.
    let t = unsafe { GetLocalTime() };
    format!("{:02}:{:02}:{:02}.{:03}", t.wHour, t.wMinute, t.wSecond, t.wMilliseconds)
}

/// Returns this process's package family name, or an error if it has no identity.
///
/// # Errors
/// Fails when the exe is not running with sparse-package identity.
pub fn package_family_name() -> Result<String> {
    let pkg = Package::Current().context("no package identity (is the sparse package registered and the exe in the registered folder?)")?;
    Ok(pkg.Id()?.FamilyName()?.to_string_lossy())
}

/// Gets the listener singleton.
///
/// # Errors
/// Fails if the listener cannot be created (typically: missing identity/capability).
pub fn current() -> Result<UserNotificationListener> {
    UserNotificationListener::Current().context("UserNotificationListener::Current() failed")
}

/// Human-readable access status.
#[must_use]
pub fn describe_status(status: UserNotificationListenerAccessStatus) -> &'static str {
    match status {
        UserNotificationListenerAccessStatus::Allowed => "Allowed",
        UserNotificationListenerAccessStatus::Denied => "Denied",
        UserNotificationListenerAccessStatus::Unspecified => "Unspecified (never asked)",
        _ => "Unknown",
    }
}

/// Reads the access status without prompting.
///
/// # Errors
/// Propagates `WinRT` errors.
pub fn access_status(l: &UserNotificationListener) -> Result<UserNotificationListenerAccessStatus> {
    l.GetAccessStatus().context("GetAccessStatus failed")
}

/// Calls `RequestAccessAsync` (may show a consent prompt) and waits up to 5 minutes.
///
/// # Errors
/// Propagates `WinRT` errors or a timeout.
pub fn request_access(l: &UserNotificationListener) -> Result<UserNotificationListenerAccessStatus> {
    let op = l.RequestAccessAsync().context("RequestAccessAsync failed to start")?;
    wait(&op, Duration::from_secs(300)).context("RequestAccessAsync failed")
}

/// Fails with a helpful message unless access is `Allowed` (fail open: we just stop).
///
/// # Errors
/// Returns an error when access is not granted.
pub fn ensure_allowed(l: &UserNotificationListener) -> Result<()> {
    let status = access_status(l)?;
    if status != UserNotificationListenerAccessStatus::Allowed {
        bail!(
            "notification access is {}. Run `stnu-spike access`, or allow it in Settings > Privacy & security > Notifications.",
            describe_status(status)
        );
    }
    Ok(())
}

/// Lists every current toast. Unreadable entries are skipped with a warning.
///
/// # Errors
/// Propagates the failure of `GetNotificationsAsync` itself.
pub fn snapshot(l: &UserNotificationListener) -> Result<Vec<Toast>> {
    let op = l.GetNotificationsAsync(NotificationKinds::Toast).context("GetNotificationsAsync failed to start")?;
    let list = wait(&op, Duration::from_secs(10)).context("GetNotificationsAsync failed")?;
    let mut out = Vec::new();
    for n in list {
        match to_toast(&n) {
            Ok(t) => out.push(t),
            Err(e) => eprintln!("warn: skipped an unreadable notification: {e:#}"),
        }
    }
    Ok(out)
}

/// Lists current toasts but only reads full details for ids NOT in `known`.
///
/// Reading a toast's app info and text costs several cross-process calls, so a
/// full [`snapshot`] of a busy notification center (100+ toasts) is slow. Here
/// we read just `Id()` for every entry and the details only for new ones.
/// Returns `(ids_present_now, new_toasts)`.
///
/// # Errors
/// Propagates the failure of `GetNotificationsAsync` itself.
pub fn snapshot_new(l: &UserNotificationListener, known: &HashSet<u32>) -> Result<(HashSet<u32>, Vec<Toast>)> {
    let op = l.GetNotificationsAsync(NotificationKinds::Toast).context("GetNotificationsAsync failed to start")?;
    let list = wait(&op, Duration::from_secs(10)).context("GetNotificationsAsync failed")?;
    let mut present = HashSet::new();
    let mut fresh = Vec::new();
    for n in list {
        let Ok(id) = n.Id() else { continue };
        present.insert(id);
        if !known.contains(&id) {
            match to_toast(&n) {
                Ok(t) => fresh.push(t),
                Err(e) => eprintln!("warn: skipped an unreadable notification: {e:#}"),
            }
        }
    }
    Ok((present, fresh))
}

/// Looks up a single toast by id (much cheaper than a full listing).
/// Returns `Ok(None)` if it no longer exists.
///
/// # Errors
/// Propagates `WinRT` errors other than "not found".
pub fn get(l: &UserNotificationListener, id: u32) -> Result<Option<Toast>> {
    match l.GetNotification(id) {
        Ok(n) => to_toast(&n).map(Some),
        // A null result (toast already gone) surfaces as an error with a zero/empty code.
        Err(e) if e.code().is_ok() => Ok(None),
        Err(e) => Err(e).with_context(|| format!("GetNotification({id}) failed")),
    }
}

/// Removes one toast by id.
///
/// # Errors
/// Propagates `WinRT` errors.
pub fn remove(l: &UserNotificationListener, id: u32) -> Result<()> {
    l.RemoveNotification(id).with_context(|| format!("RemoveNotification({id}) failed"))
}

fn to_toast(n: &UserNotification) -> Result<Toast> {
    let id = n.Id()?;
    let created_ticks = n.CreationTime()?.universal_time;
    let (app_name, aumid) = match n.AppInfo() {
        Ok(info) => (
            info.DisplayInfo().and_then(|d| d.DisplayName()).map_or_else(|_| "<unknown>".into(), |s| s.to_string_lossy()),
            info.AppUserModelId().map_or_default(|s| s.to_string_lossy()),
        ),
        Err(_) => ("<unknown>".into(), String::new()),
    };
    // Some toasts have no ToastGeneric binding; that is not an error for us.
    let texts = read_texts(n).unwrap_or_default();
    Ok(Toast { id, app_name, aumid, created_ticks, texts })
}

fn read_texts(n: &UserNotification) -> Result<Vec<String>> {
    let binding = n.Notification()?.Visual()?.GetBinding(&KnownNotificationBindings::ToastGeneric()?)?;
    let mut texts = Vec::new();
    for e in binding.GetTextElements()? {
        texts.push(e.Text()?.to_string_lossy());
    }
    Ok(texts)
}
