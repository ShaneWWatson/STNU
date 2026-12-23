// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! "Start with Windows" through the package's
//! `StartupTask` extension (`packaging/AppxManifest.xml`, task id
//! [`TASK_ID`]). Documented API: `Windows.ApplicationModel.StartupTask`.
//! Requires package identity; without it the feature is unavailable.
//!
//! Windows owns the final say: if the user turned STNU off in Settings >
//! Apps > Startup (or Task Manager), apps may not re-enable it themselves.

use std::time::Duration;

use anyhow::{Context, Result};
use windows::ApplicationModel::{StartupTask, StartupTaskState};
use windows::core::HSTRING;

use crate::apartment;

/// Must match `uap5:StartupTask/@TaskId` in the package manifest.
pub const TASK_ID: &str = "STNUStartup";
const TIMEOUT: Duration = Duration::from_secs(10);

/// Simplified startup state for the UI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Startup {
    /// Starts at sign-in.
    On,
    /// Off; the app may turn it on.
    Off,
    /// The user turned it off in Settings / Task Manager; only they can turn it back on.
    OffByUser,
    /// Set by group policy; read-only.
    ByPolicy { on: bool },
    /// No package identity or no startup task declared.
    Unavailable,
}

/// Our task. Startup tasks belong to the application that declares them
/// (`STNU`, i.e. `stnu.exe`): called from `stnu-cli.exe` this fails, so the CLI
/// asks `stnu.exe --startup ...` instead (see [`exit_code`]).
fn task() -> Result<StartupTask> {
    let op = StartupTask::GetAsync(&HSTRING::from(TASK_ID)).context("StartupTask::GetAsync")?;
    apartment::wait(&op, TIMEOUT).context("StartupTask::GetAsync")
}

/// Exit code `stnu.exe --startup` reports a state with (read by `stnu-cli startup`).
#[must_use]
pub fn exit_code(s: Startup) -> u8 {
    match s {
        Startup::On => 10,
        Startup::Off => 11,
        Startup::OffByUser => 12,
        Startup::ByPolicy { on: true } => 13,
        Startup::ByPolicy { on: false } => 14,
        Startup::Unavailable => 15,
    }
}

/// Inverse of [`exit_code`]; `None` for anything else (an error).
#[must_use]
pub fn from_exit_code(code: i32) -> Option<Startup> {
    Some(match code {
        10 => Startup::On,
        11 => Startup::Off,
        12 => Startup::OffByUser,
        13 => Startup::ByPolicy { on: true },
        14 => Startup::ByPolicy { on: false },
        15 => Startup::Unavailable,
        _ => return None,
    })
}

fn map(s: StartupTaskState) -> Startup {
    match s {
        StartupTaskState::Enabled => Startup::On,
        StartupTaskState::DisabledByUser => Startup::OffByUser,
        StartupTaskState::DisabledByPolicy => Startup::ByPolicy { on: false },
        StartupTaskState::EnabledByPolicy => Startup::ByPolicy { on: true },
        _ => Startup::Off,
    }
}

/// Current state; `Unavailable` on any error (e.g. no identity).
#[must_use]
pub fn state() -> Startup {
    task().and_then(|t| Ok(map(t.State()?))).unwrap_or(Startup::Unavailable)
}

/// Turns starting with Windows on or off; returns the resulting state.
///
/// # Errors
/// If the task can't be read or changed.
pub fn set(on: bool) -> Result<Startup> {
    let t = task()?;
    if on {
        let op = t.RequestEnableAsync().context("RequestEnableAsync")?;
        Ok(map(apartment::wait(&op, TIMEOUT).context("RequestEnableAsync")?))
    } else {
        t.Disable().context("Disable")?;
        Ok(map(t.State()?))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_codes_round_trip() {
        for s in [
            Startup::On,
            Startup::Off,
            Startup::OffByUser,
            Startup::ByPolicy { on: true },
            Startup::ByPolicy { on: false },
            Startup::Unavailable,
        ] {
            assert_eq!(from_exit_code(i32::from(exit_code(s))), Some(s));
        }
        assert_eq!(from_exit_code(0), None, "success without a state is not a state");
        assert_eq!(from_exit_code(1), None, "failure is an error");
    }
}
