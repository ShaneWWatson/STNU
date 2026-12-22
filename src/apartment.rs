// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Single-threaded apartment (STA) setup and a message-pumping async wait.
//!
//! `RequestAccessAsync` must run on a UI (STA) thread. Blocking an STA on an
//! async operation without pumping messages can deadlock, so every `WinRT` async
//! call goes through [`wait`], which pumps while it waits. The main loop also
//! "sleeps" with [`pump_for`] so callbacks keep flowing. (Proven in Phase 0.)

use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use windows::Foundation::{AsyncStatus, IAsyncOperation};
use windows::Win32::System::WinRT::{RO_INIT_SINGLETHREADED, RoInitialize, RoUninitialize};
use windows::Win32::UI::WindowsAndMessaging::{
    DispatchMessageW, MSG, MWMO_INPUTAVAILABLE, MsgWaitForMultipleObjectsEx, PM_REMOVE, PeekMessageW, QS_ALLINPUT,
    TranslateMessage,
};
use windows::core::RuntimeType;

/// RAII guard: the thread is an initialised STA while this lives.
pub struct Sta(());

impl Sta {
    /// Initialises the Windows Runtime on this thread as an STA.
    ///
    /// # Errors
    /// Fails if the thread was already initialised with another model.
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

fn drain_messages() {
    let mut msg = MSG::default();
    // SAFETY: standard message loop on the calling thread.
    unsafe {
        while PeekMessageW(&raw mut msg, None, 0, 0, PM_REMOVE).as_bool() {
            let _ = TranslateMessage(&raw const msg);
            DispatchMessageW(&raw const msg);
        }
    }
}

/// Pumps messages for `duration`, waking early when a message arrives.
pub fn pump_for(duration: Duration) {
    let deadline = Instant::now() + duration;
    loop {
        drain_messages();
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        let remaining = u32::try_from((deadline - now).as_millis()).unwrap_or(u32::MAX).max(1);
        // SAFETY: no handles; waits for input or timeout.
        unsafe {
            let _ = MsgWaitForMultipleObjectsEx(None, remaining, QS_ALLINPUT, MWMO_INPUTAVAILABLE);
        }
    }
}

/// Pumps messages until `status()` stops reporting `Started`, and returns the
/// final status. Works for any async shape (with or without progress).
///
/// # Errors
/// `status()` failing, or a timeout (the operation is left running).
pub fn wait_status(status: impl Fn() -> windows::core::Result<AsyncStatus>, timeout: Duration) -> Result<AsyncStatus> {
    let started = Instant::now();
    loop {
        match status()? {
            AsyncStatus::Started if started.elapsed() > timeout => bail!("async operation timed out after {timeout:?}"),
            AsyncStatus::Started => pump_for(Duration::from_millis(10)),
            done => return Ok(done),
        }
    }
}

/// Waits for a `WinRT` async operation while pumping messages.
///
/// # Errors
/// The operation's error, cancellation, or a timeout.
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
            _ => return Err(windows::core::Error::from_hresult(op.ErrorCode()?).into()),
        }
    }
}
