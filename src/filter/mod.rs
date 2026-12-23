// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Notification filtering while a game session is active.
//!
//! [`FilterSession`] is created when a session starts and dropped when it ends,
//! so there is **no listener activity while IDLE**. It is written against the
//! [`NotificationSource`] trait; [`listener::WinRtSource`] is the real Windows
//! implementation and the tests use an in-memory fake.
//!
//! Strategy (Phase 0 measurements archived at tag `archive/phase-0-spike`):
//! * **Event-first:** when `NotificationChanged` works (needs package identity),
//!   each `Added` event is looked up by id and handled at once (~0.45 s to removal).
//!   A slow 5 s poll is the safety net.
//! * **Poll fallback:** without events, poll every 500 ms.
//! * Toasts that existed when the session started are never touched.
//! * After repeated listener errors the session's filtering is **suspended**
//!   (fail open): notifications flow normally until the next session.

pub mod policy;
pub mod store;

#[cfg(windows)]
pub mod listener;

use std::collections::HashSet;
use std::time::{Duration, Instant};

use anyhow::Result;

use policy::{AllowReason, Decision, Notice, Policy};
use store::{HeldNotification, HeldStore};

/// Poll interval when change events are working (safety net only).
pub const POLL_WITH_EVENTS: Duration = Duration::from_secs(5);
/// Poll interval when they are not (spec: 250–500 ms while gaming).
pub const POLL_WITHOUT_EVENTS: Duration = Duration::from_millis(500);
/// Consecutive listener failures before filtering is suspended for the session.
pub const MAX_CONSECUTIVE_ERRORS: u32 = 5;

/// One toast as read from the notification center.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Toast {
    pub id: u32,
    pub app_name: String,
    pub aumid: String,
    /// Title first, then body lines. Never log these.
    pub texts: Vec<String>,
}

/// Access to the notification center (`WinRT` behind a trait).
pub trait NotificationSource {
    /// Ids of every toast present now (used for the session baseline).
    ///
    /// # Errors
    /// Listener failures.
    fn list_ids(&mut self) -> Result<HashSet<u32>>;
    /// Ids present now plus full details for ids not in `known`.
    ///
    /// # Errors
    /// Listener failures.
    fn list_new(&mut self, known: &HashSet<u32>) -> Result<(HashSet<u32>, Vec<Toast>)>;
    /// One toast by id; `Ok(None)` if it is already gone.
    ///
    /// # Errors
    /// Listener failures.
    fn get(&mut self, id: u32) -> Result<Option<Toast>>;
    /// Removes one toast (also hides its banner).
    ///
    /// # Errors
    /// Listener failures.
    fn remove(&mut self, id: u32) -> Result<()>;
    /// Ids from `Added` change events since the last call.
    fn take_added(&mut self) -> Vec<u32>;
    /// True if change events are subscribed.
    fn events_supported(&self) -> bool;
}

/// What happened to one notification (for logs; carries no text).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FilterEvent {
    Held { app: String },
    WouldHold { app: String },
    Allowed { app: String, reason: AllowReason },
    RemoveFailed { app: String, error: String },
    ListenerError { error: String },
    Suspended,
}

/// Counters for one session.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct FilterStats {
    pub held: usize,
    pub allowed: usize,
    pub errors: usize,
}

/// Filtering state for one game session.
#[derive(Debug)]
pub struct FilterSession {
    seen: HashSet<u32>,
    next_poll: Instant,
    poll_every: Duration,
    consecutive_errors: u32,
    suspended: bool,
    dry_run: bool,
    stats: FilterStats,
}

impl FilterSession {
    /// Starts filtering: records the baseline so existing toasts are left alone.
    ///
    /// # Errors
    /// If the baseline can't be read; the caller then runs without filtering (fail open).
    pub fn start(src: &mut dyn NotificationSource, now: Instant, dry_run: bool) -> Result<Self> {
        let seen = src.list_ids()?;
        let poll_every = if src.events_supported() { POLL_WITH_EVENTS } else { POLL_WITHOUT_EVENTS };
        Ok(Self {
            seen,
            next_poll: now + poll_every,
            poll_every,
            consecutive_errors: 0,
            suspended: false,
            dry_run,
            stats: FilterStats::default(),
        })
    }

    /// Number of toasts in the baseline / seen set.
    #[must_use]
    pub fn seen_count(&self) -> usize {
        self.seen.len()
    }

    /// Counters so far.
    #[must_use]
    pub fn stats(&self) -> FilterStats {
        self.stats
    }

    /// True after too many listener errors (fail open for the rest of the session).
    #[must_use]
    pub fn is_suspended(&self) -> bool {
        self.suspended
    }

    /// Poll interval in use.
    #[must_use]
    pub fn poll_interval(&self) -> Duration {
        self.poll_every
    }

    /// Processes pending events and, when due, the safety-net poll.
    #[allow(clippy::too_many_arguments)] // explicit inputs keep this testable without globals
    pub fn step(
        &mut self,
        src: &mut dyn NotificationSource,
        policy: &Policy,
        store: &mut HeldStore,
        game_exe: Option<&str>,
        game_name: &str,
        now: Instant,
        now_ms: i64,
    ) -> Vec<FilterEvent> {
        let mut out = Vec::new();
        if self.suspended {
            let _ = src.take_added(); // keep the queue from growing
            return out;
        }

        // 1. Event path.
        for id in src.take_added() {
            if self.suspended {
                break;
            }
            if !self.seen.insert(id) {
                continue;
            }
            match src.get(id) {
                Ok(Some(t)) => {
                    self.ok();
                    self.handle(src, policy, store, &t, game_exe, game_name, now_ms, &mut out);
                }
                Ok(None) => self.ok(),
                Err(e) => {
                    // Forget the id so the safety-net poll can retry transient failures.
                    self.seen.remove(&id);
                    self.error(&e, &mut out);
                }
            }
        }

        // 2. Poll path (safety net, or the only path without events).
        if !self.suspended && now >= self.next_poll {
            self.next_poll = now + self.poll_every;
            match src.list_new(&self.seen) {
                Ok((present, fresh)) => {
                    self.ok();
                    for t in &fresh {
                        self.seen.insert(t.id);
                        self.handle(src, policy, store, t, game_exe, game_name, now_ms, &mut out);
                    }
                    // Forget ids that are gone so the set can't grow forever.
                    self.seen.retain(|id| present.contains(id));
                }
                Err(e) => self.error(&e, &mut out),
            }
        }
        out
    }

    #[allow(clippy::too_many_arguments)]
    fn handle(
        &mut self,
        src: &mut dyn NotificationSource,
        policy: &Policy,
        store: &mut HeldStore,
        t: &Toast,
        game_exe: Option<&str>,
        game_name: &str,
        now_ms: i64,
        out: &mut Vec<FilterEvent>,
    ) {
        let notice = Notice { app_name: &t.app_name, aumid: &t.aumid, texts: &t.texts };
        match policy.decide(&notice, game_exe) {
            Decision::Allow(reason) => {
                self.stats.allowed += 1;
                out.push(FilterEvent::Allowed { app: t.app_name.clone(), reason });
            }
            Decision::Hold if self.dry_run => out.push(FilterEvent::WouldHold { app: t.app_name.clone() }),
            Decision::Hold => match src.remove(t.id) {
                Ok(()) => {
                    // Store only after a successful removal: a toast we failed to
                    // remove is still visible, so it isn't "held".
                    store.push(HeldNotification::from_texts(&t.app_name, &t.aumid, &t.texts, game_name, now_ms));
                    self.stats.held += 1;
                    out.push(FilterEvent::Held { app: t.app_name.clone() });
                }
                Err(e) => {
                    self.stats.errors += 1;
                    out.push(FilterEvent::RemoveFailed { app: t.app_name.clone(), error: format!("{e:#}") });
                }
            },
        }
    }

    fn ok(&mut self) {
        self.consecutive_errors = 0;
    }

    fn error(&mut self, e: &anyhow::Error, out: &mut Vec<FilterEvent>) {
        self.stats.errors += 1;
        self.consecutive_errors += 1;
        out.push(FilterEvent::ListenerError { error: format!("{e:#}") });
        if self.consecutive_errors >= MAX_CONSECUTIVE_ERRORS {
            self.suspended = true;
            out.push(FilterEvent::Suspended);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;
    use anyhow::anyhow;
    use std::collections::BTreeMap;

    /// In-memory notification center.
    #[derive(Default)]
    #[allow(clippy::struct_excessive_bools)]
    struct Fake {
        toasts: BTreeMap<u32, Toast>,
        events: Vec<u32>,
        events_on: bool,
        fail_list: bool,
        fail_get_once: bool,
        fail_remove: bool,
        removed: Vec<u32>,
    }

    impl Fake {
        fn post(&mut self, id: u32, app: &str, text: &str) {
            self.toasts.insert(id, Toast { id, app_name: app.into(), aumid: String::new(), texts: vec![text.into()] });
            if self.events_on {
                self.events.push(id);
            }
        }
    }

    impl NotificationSource for Fake {
        fn list_ids(&mut self) -> Result<HashSet<u32>> {
            if self.fail_list {
                return Err(anyhow!("boom"));
            }
            Ok(self.toasts.keys().copied().collect())
        }
        fn list_new(&mut self, known: &HashSet<u32>) -> Result<(HashSet<u32>, Vec<Toast>)> {
            if self.fail_list {
                return Err(anyhow!("boom"));
            }
            let present = self.toasts.keys().copied().collect();
            let fresh = self.toasts.values().filter(|t| !known.contains(&t.id)).cloned().collect();
            Ok((present, fresh))
        }
        fn get(&mut self, id: u32) -> Result<Option<Toast>> {
            if self.fail_get_once {
                self.fail_get_once = false;
                return Err(anyhow!("transient get failure"));
            }
            Ok(self.toasts.get(&id).cloned())
        }
        fn remove(&mut self, id: u32) -> Result<()> {
            if self.fail_remove {
                return Err(anyhow!("denied"));
            }
            self.toasts.remove(&id);
            self.removed.push(id);
            Ok(())
        }
        fn take_added(&mut self) -> Vec<u32> {
            std::mem::take(&mut self.events)
        }
        fn events_supported(&self) -> bool {
            self.events_on
        }
    }

    fn policy() -> Policy {
        Policy::new(&Config::from_toml_str("[vip]\napps = [\"Phone Link\"]\nkeywords = [\"Sam\"]\n").unwrap(), None)
    }

    struct Rig {
        src: Fake,
        store: HeldStore,
        pol: Policy,
        t0: Instant,
    }

    impl Rig {
        fn new(events_on: bool) -> Self {
            Self {
                src: Fake { events_on, ..Fake::default() },
                store: HeldStore::in_memory(),
                pol: policy(),
                t0: Instant::now(),
            }
        }
        fn step(&mut self, s: &mut FilterSession, at: Duration) -> Vec<FilterEvent> {
            s.step(&mut self.src, &self.pol, &mut self.store, None, "Doom", self.t0 + at, 1000)
        }
    }

    #[test]
    fn existing_toasts_untouched_new_ones_filtered_via_events() {
        let mut r = Rig::new(true);
        r.src.post(1, "Outlook", "old meeting");
        let mut s = FilterSession::start(&mut r.src, r.t0, false).unwrap();
        assert_eq!(s.poll_interval(), POLL_WITH_EVENTS);

        r.src.post(2, "Discord", "hey");
        r.src.post(3, "Phone Link", "call");
        r.src.post(4, "Discord", "Sam: dinner?");
        let ev = r.step(&mut s, Duration::from_millis(20));
        assert_eq!(
            ev,
            vec![
                FilterEvent::Held { app: "Discord".into() },
                FilterEvent::Allowed { app: "Phone Link".into(), reason: AllowReason::VipApp },
                FilterEvent::Allowed { app: "Discord".into(), reason: AllowReason::VipKeyword },
            ]
        );
        assert_eq!(r.src.removed, vec![2]);
        assert!(r.src.toasts.contains_key(&1), "pre-existing toast left alone");
        assert_eq!(r.store.len(), 1);
        assert_eq!(r.store.items()[0].game, "Doom");
        assert_eq!(s.stats(), FilterStats { held: 1, allowed: 2, errors: 0 });

        // The safety-net poll must not re-handle anything.
        assert_eq!(r.step(&mut s, POLL_WITH_EVENTS), vec![]);
    }

    #[test]
    fn poll_path_without_events() {
        let mut r = Rig::new(false);
        let mut s = FilterSession::start(&mut r.src, r.t0, false).unwrap();
        assert_eq!(s.poll_interval(), POLL_WITHOUT_EVENTS);
        r.src.post(7, "Teams", "ping");
        assert_eq!(r.step(&mut s, Duration::from_millis(100)), vec![], "not due yet");
        assert_eq!(r.step(&mut s, POLL_WITHOUT_EVENTS), vec![FilterEvent::Held { app: "Teams".into() }]);
        assert_eq!(r.src.removed, vec![7]);
    }

    #[test]
    fn missed_event_is_caught_by_safety_net_poll() {
        let mut r = Rig::new(true);
        let mut s = FilterSession::start(&mut r.src, r.t0, false).unwrap();
        r.src.toasts.insert(9, Toast { id: 9, app_name: "Mail".into(), aumid: String::new(), texts: vec![] });
        assert_eq!(r.step(&mut s, Duration::from_secs(1)), vec![]);
        assert_eq!(r.step(&mut s, POLL_WITH_EVENTS), vec![FilterEvent::Held { app: "Mail".into() }]);
    }

    #[test]
    fn dry_run_removes_nothing() {
        let mut r = Rig::new(true);
        let mut s = FilterSession::start(&mut r.src, r.t0, true).unwrap();
        r.src.post(2, "Discord", "hey");
        assert_eq!(r.step(&mut s, Duration::ZERO), vec![FilterEvent::WouldHold { app: "Discord".into() }]);
        assert_eq!(r.src.removed, [] as [u32; 0]);
        assert_eq!(r.store.len(), 0);
    }

    #[test]
    fn failed_removal_is_not_stored() {
        let mut r = Rig::new(true);
        let mut s = FilterSession::start(&mut r.src, r.t0, false).unwrap();
        r.src.fail_remove = true;
        r.src.post(2, "Discord", "hey");
        let ev = r.step(&mut s, Duration::ZERO);
        assert!(matches!(&ev[0], FilterEvent::RemoveFailed { app, .. } if app == "Discord"));
        assert_eq!(r.store.len(), 0);
        assert_eq!(s.stats().held, 0);
    }

    #[test]
    fn repeated_errors_suspend_filtering_fail_open() {
        let mut r = Rig::new(false);
        let mut s = FilterSession::start(&mut r.src, r.t0, false).unwrap();
        r.src.fail_list = true;
        for i in 1..=MAX_CONSECUTIVE_ERRORS {
            r.step(&mut s, POLL_WITHOUT_EVENTS * i);
        }
        assert!(s.is_suspended());
        r.src.fail_list = false;
        r.src.post(5, "Discord", "hey");
        assert_eq!(r.step(&mut s, POLL_WITHOUT_EVENTS * 20), vec![], "suspended: nothing is held");
        assert!(r.src.toasts.contains_key(&5));
    }

    #[test]
    fn baseline_failure_is_reported() {
        let mut r = Rig::new(false);
        r.src.fail_list = true;
        assert!(FilterSession::start(&mut r.src, r.t0, false).is_err());
    }

    #[test]
    fn transient_get_error_is_retried_by_safety_net_poll() {
        let mut r = Rig::new(true);
        let mut s = FilterSession::start(&mut r.src, r.t0, false).unwrap();
        r.src.fail_get_once = true;
        r.src.post(11, "Discord", "hello");
        let ev = r.step(&mut s, Duration::from_millis(20));
        assert!(matches!(&ev[0], FilterEvent::ListenerError { .. }));
        assert_eq!(r.store.len(), 0);
        // Safety-net poll retries the unseen id and holds it.
        let ev = r.step(&mut s, POLL_WITH_EVENTS);
        assert_eq!(ev, vec![FilterEvent::Held { app: "Discord".into() }]);
        assert_eq!(r.src.removed, vec![11]);
    }

    #[test]
    fn event_batch_stops_when_suspended() {
        struct AlwaysFailGet(Vec<u32>, usize);
        impl NotificationSource for AlwaysFailGet {
            fn list_ids(&mut self) -> Result<HashSet<u32>> {
                Ok(HashSet::new())
            }
            fn list_new(&mut self, _: &HashSet<u32>) -> Result<(HashSet<u32>, Vec<Toast>)> {
                Ok((HashSet::new(), Vec::new()))
            }
            fn get(&mut self, _: u32) -> Result<Option<Toast>> {
                self.1 += 1;
                Err(anyhow!("persistent error"))
            }
            fn remove(&mut self, _: u32) -> Result<()> {
                Ok(())
            }
            fn take_added(&mut self) -> Vec<u32> {
                std::mem::take(&mut self.0)
            }
            fn events_supported(&self) -> bool {
                true
            }
        }
        let mut src = AlwaysFailGet((1..=10).collect(), 0);
        let mut store = HeldStore::in_memory();
        let pol = policy();
        let t0 = Instant::now();
        let mut s = FilterSession::start(&mut src, t0, false).unwrap();
        let ev = s.step(&mut src, &pol, &mut store, None, "Doom", t0, 1000);
        assert!(s.is_suspended());
        assert_eq!(src.1, MAX_CONSECUTIVE_ERRORS as usize);
        assert!(ev.contains(&FilterEvent::Suspended));
    }
}
