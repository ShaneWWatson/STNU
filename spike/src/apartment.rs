// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Single-threaded apartment (STA) setup and a message-pumping async wait.
//!
//! `UserNotificationListener::RequestAccessAsync` must be called from a UI
//! (STA) thread. On an STA, blocking on an async operation without pumping
//! window messages can deadlock, because completion callbacks and events are
//! delivered through the message queue. So instead of `.get()`, every async
//! call in the spike goes through [`wait`], which pumps messages while it waits.

use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use windows::Foundation::{AsyncStatus, IAsyncOperation};
use windows::Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    TranslateMessage, WM_QUIT,
};
use windows::core::RuntimeType;

/// RAII guard: the thread is an initialized STA for as long as this lives.
pub struct Sta(());

impl Sta {
    /// Initializes the Windows Runtime on the current thread as an STA.
    ///
    /// # Errors
    /// Fails if the thread was already initialized with a different model.
    pub fn init() -> Result<Self> {
        // SAFETY: plain FFI call; balanced by RoUninitialize in Drop.
        unsafe { RoInitialize(RO_INIT_SINGLETHREADED) }.map_err(|e| anyhow!("RoInitialize(STA) failed: {e}"))?;
        Ok(Self(()))
    }
}

impl Drop for Sta {
    fn drop(&mut self) {
        // SAFETY: matches the successful RoInitialize in `init`.
        unsafe { RoUninitialize() };
    }
}

/// Dispatches every message currently waiting in this thread's queue.
/// Returns `true` if `WM_QUIT` was received.
fn drain_messages() -> bool {
    let mut quit = false;
    let mut msg = MSG::default();
    // SAFETY: standard Win32 message loop on the calling thread.
    unsafe {
        while PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            if msg.message == WM_QUIT {
                quit = true;
                continue;
            }
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }
    quit
}

/// Pumps messages for `duration`, waking immediately when a message arrives
/// (so events are delivered promptly) instead of sleeping blindly.
pub fn pump_for(duration: Duration) {
    let deadline = Instant::now() + duration;
    loop {
        if drain_messages() {
            break;
        }
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        // Clamp below u32::MAX so MsgWaitForMultipleObjectsEx never sees INFINITE.
        let remaining = u32::try_from((deadline - now).as_millis()).unwrap_or(u32::MAX - 1).clamp(1, u32::MAX - 1);
        // SAFETY: no handles passed; just waits for input or timeout.
        unsafe {
            let _ = MsgWaitForMultipleObjectsEx(None, remaining, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
}

/// Waits for a `WinRT` async operation while pumping messages.
///
/// # Errors
/// Returns the operation's error, or an error if it is cancelled or exceeds `timeout`.
pub fn wait<T>(op: &IAsyncOperation<T>, timeout: Duration) -> Result<T>
where
    T: RuntimeType + 'static,
{
    let started = Instant::now();
    loop {
        match op.Status()? {
            AsyncStatus::Started => {
                if started.elapsed() > timeout {
                    let _ = op.Cancel();
                    bail!("async operation timed out after {timeout:?}");
                }
                pump_for(Duration::from_millis(5));
            }
            AsyncStatus::Completed => return Ok(op.GetResults()?),
            AsyncStatus::Canceled => bail!("async operation was cancelled"),
            _ => {
                let hr = op.ErrorCode()?;
                return Err(windows::core::Error::from_hresult(hr).into());
            }
        }
    }
}
