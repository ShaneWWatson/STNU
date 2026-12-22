// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! `SHQueryUserNotificationState` (spec signals C and E): the documented shell
//! API that reports whether a full-screen or exclusive Direct3D app is running.

use windows::Win32::UI::Shell::SHQueryUserNotificationState;

use crate::platform::NotificationState;

/// Current notification state, or `None` if the call fails.
#[must_use]
pub fn query() -> Option<NotificationState> {
    // SAFETY: no arguments; returns an HRESULT-wrapped enum value.
    match unsafe { SHQueryUserNotificationState() } {
        Ok(state) => Some(NotificationState::from_raw(state.0)),
        Err(e) => {
            tracing::debug!(error = %e, "SHQueryUserNotificationState failed");
            None
        }
    }
}
