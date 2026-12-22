// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! "Pause filtering for 1 hour" (spec §8.2). Pure logic; time is passed in.

use std::time::{Duration, Instant};

/// Default pause length from the tray menu.
pub const DEFAULT_PAUSE: Duration = Duration::from_hours(1);

/// Whether filtering is paused, and until when.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pause {
    until: Option<Instant>,
}

impl Pause {
    /// Pauses for `d` from `now` (replaces any earlier pause).
    pub fn pause(&mut self, now: Instant, d: Duration) {
        self.until = Some(now + d);
    }

    /// Ends the pause now.
    pub fn resume(&mut self) {
        self.until = None;
    }

    /// True while paused.
    #[must_use]
    pub fn is_paused(&self, now: Instant) -> bool {
        self.until.is_some_and(|u| now < u)
    }

    /// Time left, if paused.
    #[must_use]
    pub fn remaining(&self, now: Instant) -> Option<Duration> {
        self.until.filter(|u| now < *u).map(|u| u - now)
    }

    /// Returns true exactly once when a pause runs out, and clears it.
    pub fn take_expired(&mut self, now: Instant) -> bool {
        if self.until.is_some_and(|u| now >= u) {
            self.until = None;
            true
        } else {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pause_lifecycle() {
        let t0 = Instant::now();
        let mut p = Pause::default();
        assert!(!p.is_paused(t0));
        p.pause(t0, DEFAULT_PAUSE);
        assert!(p.is_paused(t0 + Duration::from_mins(59)));
        assert_eq!(p.remaining(t0 + Duration::from_mins(15)), Some(Duration::from_mins(45)));
        assert!(!p.take_expired(t0 + Duration::from_mins(59)));
        assert!(p.take_expired(t0 + DEFAULT_PAUSE), "expires at exactly one hour");
        assert!(!p.take_expired(t0 + DEFAULT_PAUSE), "only reported once");
        assert!(!p.is_paused(t0 + DEFAULT_PAUSE));
    }

    #[test]
    fn manual_resume() {
        let t0 = Instant::now();
        let mut p = Pause::default();
        p.pause(t0, DEFAULT_PAUSE);
        p.resume();
        assert!(!p.is_paused(t0));
        assert!(!p.take_expired(t0 + DEFAULT_PAUSE), "a manual resume is not an expiry");
        assert_eq!(p.remaining(t0), None);
    }
}
