// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! `UserNotificationListener` implementation of [`NotificationSource`]
//! (documented `WinRT` API: `Windows.UI.Notifications.Management`).
//!
//! A [`WinRtSource`] subscribes to `NotificationChanged` when created and
//! unsubscribes when dropped, so it exists only during a game session.

use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use windows::ApplicationModel::Package;
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::Management::{UserNotificationListener, UserNotificationListenerAccessStatus};
use windows::UI::Notifications::{
    KnownNotificationBindings, NotificationKinds, UserNotification, UserNotificationChangedEventArgs,
    UserNotificationChangedKind,
};

use super::{NotificationSource, Toast};
use crate::apartment::wait;

/// Timeout for one `GetNotificationsAsync` call (keeps the detector loop responsive).
const LIST_TIMEOUT: Duration = Duration::from_secs(5);

/// The privacy explanation shown before asking for access.
pub const ACCESS_EXPLANATION: &str = "\
STNU needs permission to read your notifications.
This lets it hold back notifications while you play and show you what you missed
afterwards. Nothing leaves your PC.";

/// Listener access state.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    Allowed,
    Denied,
    Unspecified,
}

impl Access {
    fn from_winrt(s: UserNotificationListenerAccessStatus) -> Self {
        match s {
            UserNotificationListenerAccessStatus::Allowed => Self::Allowed,
            UserNotificationListenerAccessStatus::Denied => Self::Denied,
            _ => Self::Unspecified,
        }
    }
}

/// This process's package family name, if it has package identity.
#[must_use]
pub fn package_family_name() -> Option<String> {
    let pkg = Package::Current().ok()?;
    Some(pkg.Id().ok()?.FamilyName().ok()?.to_string_lossy())
}

/// This app's own AUMID (`<PFN>!STNU`), if it has identity.
#[must_use]
pub fn own_aumid() -> Option<String> {
    package_family_name().map(|pfn| format!("{pfn}!STNU"))
}

/// Current access status, without prompting.
///
/// # Errors
/// If the listener can't be created.
pub fn access_status() -> Result<Access> {
    let l = UserNotificationListener::Current().context("UserNotificationListener::Current() failed")?;
    Ok(Access::from_winrt(l.GetAccessStatus().context("GetAccessStatus failed")?))
}

/// Asks for access (may show a Windows consent prompt). Call on the STA main thread.
///
/// # Errors
/// `WinRT` failures or a 5-minute timeout.
pub fn request_access() -> Result<Access> {
    let l = UserNotificationListener::Current().context("UserNotificationListener::Current() failed")?;
    let op = l.RequestAccessAsync().context("RequestAccessAsync failed to start")?;
    Ok(Access::from_winrt(wait(&op, Duration::from_secs(300)).context("RequestAccessAsync failed")?))
}

/// Real notification center access for one session.
pub struct WinRtSource {
    l: UserNotificationListener,
    added: Arc<Mutex<Vec<u32>>>,
    token: Option<i64>,
}

impl WinRtSource {
    /// Creates the source and tries to subscribe to change events.
    ///
    /// # Errors
    /// If the listener can't be created.
    pub fn open() -> Result<Self> {
        let l = UserNotificationListener::Current().context("UserNotificationListener::Current() failed")?;
        let added: Arc<Mutex<Vec<u32>>> = Arc::default();
        let sink = Arc::clone(&added);
        let handler =
            TypedEventHandler::<UserNotificationListener, UserNotificationChangedEventArgs>::new(move |_, args| {
                if let Some(args) = args.as_ref()
                    && args.ChangeKind()? == UserNotificationChangedKind::Added
                {
                    let id = args.UserNotificationId()?;
                    if let Ok(mut v) = sink.lock() {
                        v.push(id);
                    }
                }
                Ok(())
            });
        let token = match l.NotificationChanged(&handler) {
            Ok(t) => Some(t),
            Err(e) => {
                // Expected without package identity (0x80070490).
                tracing::info!(
                    hresult = format!("{:#010X}", e.code().0),
                    "change events unavailable; polling every 500 ms"
                );
                None
            }
        };
        Ok(Self { l, added, token })
    }
}

impl Drop for WinRtSource {
    fn drop(&mut self) {
        if let Some(t) = self.token.take()
            && let Err(e) = self.l.RemoveNotificationChanged(t)
        {
            tracing::warn!(error = %e, "could not unsubscribe NotificationChanged");
        }
    }
}

impl NotificationSource for WinRtSource {
    fn list_ids(&mut self) -> Result<HashSet<u32>> {
        let list = wait(&self.l.GetNotificationsAsync(NotificationKinds::Toast)?, LIST_TIMEOUT)
            .context("GetNotificationsAsync")?;
        Ok(list.into_iter().filter_map(|n| n.Id().ok()).collect())
    }

    fn list_new(&mut self, known: &HashSet<u32>) -> Result<(HashSet<u32>, Vec<Toast>)> {
        let list = wait(&self.l.GetNotificationsAsync(NotificationKinds::Toast)?, LIST_TIMEOUT)
            .context("GetNotificationsAsync")?;
        let mut present = HashSet::new();
        let mut fresh = Vec::new();
        for n in list {
            let Ok(id) = n.Id() else { continue };
            present.insert(id);
            if !known.contains(&id) {
                match to_toast(&n) {
                    Ok(t) => fresh.push(t),
                    Err(e) => tracing::debug!(error = %e, "skipped an unreadable notification"),
                }
            }
        }
        Ok((present, fresh))
    }

    fn get(&mut self, id: u32) -> Result<Option<Toast>> {
        match self.l.GetNotification(id) {
            Ok(n) => to_toast(&n).map(Some),
            // Already gone: surfaces as an error whose code is success.
            Err(e) if e.code().is_ok() => Ok(None),
            Err(e) => Err(e).with_context(|| format!("GetNotification({id})")),
        }
    }

    fn remove(&mut self, id: u32) -> Result<()> {
        self.l.RemoveNotification(id).with_context(|| format!("RemoveNotification({id})"))
    }

    fn take_added(&mut self) -> Vec<u32> {
        self.added.lock().map_or_else(|_| Vec::new(), |mut v| std::mem::take(&mut *v))
    }

    fn events_supported(&self) -> bool {
        self.token.is_some()
    }
}

fn to_toast(n: &UserNotification) -> Result<Toast> {
    let id = n.Id()?;
    let (app_name, aumid) = match n.AppInfo() {
        Ok(info) => (
            info.DisplayInfo()
                .and_then(|d| d.DisplayName())
                .map_or_else(|_| "<unknown>".into(), |s| s.to_string_lossy()),
            info.AppUserModelId().map_or_default(|s| s.to_string_lossy()),
        ),
        Err(_) => ("<unknown>".into(), String::new()),
    };
    let texts = read_texts(n).unwrap_or_default();
    Ok(Toast { id, app_name, aumid, texts })
}

fn read_texts(n: &UserNotification) -> Result<Vec<String>> {
    let binding = n.Notification()?.Visual()?.GetBinding(&KnownNotificationBindings::ToastGeneric()?)?;
    binding.GetTextElements()?.into_iter().map(|e| Ok(e.Text()?.to_string_lossy())).collect()
}
