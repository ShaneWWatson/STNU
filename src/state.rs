// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! The session state machine: IDLE → ENTERING → GAMING ⇄ GRACE → IDLE.
//!
//! Pure logic: time is passed in as a monotonic [`Duration`] since start, and
//! the "is the game process still alive?" question is answered by a closure.
//! That makes every timing rule testable without sleeping.
//!
//! Rules
//! * **Enter debounce:** a game must hold the foreground for
//!   `enter_debounce` before a session starts (no flicker from a launcher splash).
//! * **Grace:** losing focus (alt-tab, overlay, a quick Discord reply) starts a
//!   grace timer; coming back within `grace` resumes the same session.
//! * **Process exit:** if the game process dies, the session ends at once.
//! * **Game switch:** focus moving straight to *another* game keeps the session
//!   going under the new game.
//! * **Watchdog (never stuck):** a gap between ticks larger than
//!   `stall_threshold` (sleep/hibernate, a frozen thread) ends any session, and
//!   no session can outlive `max_session`, after which the game must be
//!   re-detected from scratch.

use std::fmt;
use std::time::Duration;

use crate::detector::GameId;

/// Timing parameters.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Timings {
    pub enter_debounce: Duration,
    pub grace: Duration,
    pub stall_threshold: Duration,
    pub max_session: Duration,
}

impl Timings {
    /// Builds timings from config seconds, with fixed watchdog values.
    #[must_use]
    pub fn from_config(enter_debounce_seconds: u32, grace_seconds: u32) -> Self {
        Self {
            enter_debounce: Duration::from_secs(u64::from(enter_debounce_seconds)),
            grace: Duration::from_secs(u64::from(grace_seconds)),
            stall_threshold: Duration::from_secs(30),
            max_session: Duration::from_hours(12),
        }
    }
}

/// Current state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    Idle,
    /// Game in foreground, waiting out the debounce.
    Entering {
        game: GameId,
        since: Duration,
    },
    /// Session active; non-VIP notifications are held.
    Gaming {
        game: GameId,
        started: Duration,
    },
    /// Session active but the game lost focus; ends when `left + grace` passes.
    Grace {
        game: GameId,
        started: Duration,
        left: Duration,
    },
}

impl State {
    /// True while notifications should be held (GAMING or GRACE).
    #[cfg(test)]
    pub(crate) fn is_session(&self) -> bool {
        matches!(self, Self::Gaming { .. } | Self::Grace { .. })
    }

    /// Short label for logs.
    #[must_use]
    pub fn label(&self) -> &'static str {
        match self {
            Self::Idle => "IDLE",
            Self::Entering { .. } => "ENTERING",
            Self::Gaming { .. } => "GAMING",
            Self::Grace { .. } => "GRACE",
        }
    }
}

/// Why a session ended.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EndReason {
    GraceExpired,
    ProcessExited,
    Stalled,
    MaxDuration,
    /// Requested by the caller (shutdown, user toggle).
    Forced,
}

impl fmt::Display for EndReason {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::GraceExpired => "grace period expired",
            Self::ProcessExited => "game process exited",
            Self::Stalled => "watchdog: ticks stalled (sleep/resume?)",
            Self::MaxDuration => "watchdog: maximum session length reached",
            Self::Forced => "stopped",
        })
    }
}

/// Something that happened on a tick, for logging and the filter.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Transition {
    EnterStarted { game: GameId },
    EnterCancelled,
    SessionStarted { game: GameId },
    GraceStarted { game: GameId },
    GraceResumed { game: GameId },
    GameSwitched { from: GameId, to: GameId },
    SessionEnded { game: GameId, reason: EndReason, duration: Duration },
}

/// The state machine.
#[derive(Debug, Clone)]
pub struct StateMachine {
    state: State,
    timings: Timings,
    last_tick: Option<Duration>,
}

impl StateMachine {
    /// Starts in IDLE.
    #[must_use]
    pub fn new(timings: Timings) -> Self {
        Self { state: State::Idle, timings, last_tick: None }
    }

    /// Current state.
    #[must_use]
    pub fn state(&self) -> &State {
        &self.state
    }

    /// Updates timings (config reload); takes effect on the next tick.
    pub fn set_timings(&mut self, timings: Timings) {
        self.timings = timings;
    }

    /// Ends any session now (shutdown / user override). Fail-open helper.
    pub fn force_idle(&mut self, now: Duration) -> Option<Transition> {
        let t = self.end_if_session(now, EndReason::Forced);
        self.state = State::Idle;
        t
    }

    /// Advances the machine.
    ///
    /// * `now` – monotonic time since start.
    /// * `fg_game` – the game in the foreground right now, if the detector says so.
    /// * `alive` – whether a pid is still running.
    pub fn tick(&mut self, now: Duration, fg_game: Option<&GameId>, alive: &dyn Fn(u32) -> bool) -> Vec<Transition> {
        let mut out = Vec::new();

        // Watchdog 1: a long gap between ticks means we can't trust anything.
        if let Some(prev) = self.last_tick.replace(now)
            && now.saturating_sub(prev) > self.timings.stall_threshold
        {
            out.extend(self.end_if_session(now, EndReason::Stalled));
            self.state = State::Idle;
        }

        // Watchdog 2: hard cap on session length.
        if let State::Gaming { started, .. } | State::Grace { started, .. } = &self.state
            && now.saturating_sub(*started) >= self.timings.max_session
        {
            out.extend(self.end_if_session(now, EndReason::MaxDuration));
            self.state = State::Idle;
            // Don't immediately re-enter on this tick; it starts fresh next time.
            return out;
        }

        let state = std::mem::replace(&mut self.state, State::Idle);
        self.state = match state {
            State::Idle => match fg_game {
                Some(g) => self.begin_enter(g.clone(), now, &mut out),
                None => State::Idle,
            },

            State::Entering { game, since } => match fg_game {
                Some(g) if g.same_as(&game) => {
                    if now.saturating_sub(since) >= self.timings.enter_debounce {
                        out.push(Transition::SessionStarted { game: game.clone() });
                        State::Gaming { game, started: now }
                    } else {
                        State::Entering { game, since }
                    }
                }
                Some(g) => self.begin_enter(g.clone(), now, &mut out),
                None => {
                    out.push(Transition::EnterCancelled);
                    State::Idle
                }
            },

            State::Gaming { game, started } => {
                if alive(game.pid) {
                    match fg_game {
                        Some(g) if g.same_as(&game) => State::Gaming { game, started },
                        Some(g) => {
                            out.push(Transition::GameSwitched { from: game, to: g.clone() });
                            State::Gaming { game: g.clone(), started }
                        }
                        None => {
                            out.push(Transition::GraceStarted { game: game.clone() });
                            State::Grace { game, started, left: now }
                        }
                    }
                } else {
                    out.push(ended(&game, EndReason::ProcessExited, now, started));
                    self.after_end(fg_game, now, &mut out)
                }
            }

            State::Grace { game, started, left } => {
                if alive(game.pid) {
                    match fg_game {
                        Some(g) if g.same_as(&game) => {
                            out.push(Transition::GraceResumed { game: game.clone() });
                            State::Gaming { game, started }
                        }
                        Some(g) => {
                            out.push(Transition::GameSwitched { from: game, to: g.clone() });
                            State::Gaming { game: g.clone(), started }
                        }
                        None if now.saturating_sub(left) >= self.timings.grace => {
                            out.push(ended(&game, EndReason::GraceExpired, now, started));
                            State::Idle
                        }
                        None => State::Grace { game, started, left },
                    }
                } else {
                    out.push(ended(&game, EndReason::ProcessExited, now, started));
                    self.after_end(fg_game, now, &mut out)
                }
            }
        };
        out
    }

    fn begin_enter(&self, game: GameId, now: Duration, out: &mut Vec<Transition>) -> State {
        if self.timings.enter_debounce.is_zero() {
            out.push(Transition::SessionStarted { game: game.clone() });
            State::Gaming { game, started: now }
        } else {
            out.push(Transition::EnterStarted { game: game.clone() });
            State::Entering { game, since: now }
        }
    }

    /// After a process-exit end: if another game is already focused, start entering it.
    fn after_end(&self, fg_game: Option<&GameId>, now: Duration, out: &mut Vec<Transition>) -> State {
        match fg_game {
            Some(g) => self.begin_enter(g.clone(), now, out),
            None => State::Idle,
        }
    }

    fn end_if_session(&self, now: Duration, reason: EndReason) -> Option<Transition> {
        match &self.state {
            State::Gaming { game, started } | State::Grace { game, started, .. } => {
                Some(ended(game, reason, now, *started))
            }
            _ => None,
        }
    }
}

fn ended(game: &GameId, reason: EndReason, now: Duration, started: Duration) -> Transition {
    Transition::SessionEnded { game: game.clone(), reason, duration: now.saturating_sub(started) }
}

#[cfg(test)]
mod tests {
    use super::*;

    const fn s(secs: u64) -> Duration {
        Duration::from_secs(secs)
    }

    fn game(pid: u32) -> GameId {
        GameId { pid, exe: Some(format!(r"C:\Games\g{pid}.exe")) }
    }

    fn sm() -> StateMachine {
        StateMachine::new(Timings { enter_debounce: s(3), grace: s(15), stall_threshold: s(30), max_session: s(3600) })
    }

    fn alive(_: u32) -> bool {
        true
    }

    fn dead(_: u32) -> bool {
        false
    }

    /// Ticks once per second from `from` to `to` (inclusive) with the same input.
    fn run(m: &mut StateMachine, from: u64, to: u64, g: Option<&GameId>) -> Vec<Transition> {
        (from..=to).flat_map(|t| m.tick(s(t), g, &alive)).collect()
    }

    #[test]
    fn debounce_then_session() {
        let mut m = sm();
        let g = game(1);
        assert_eq!(m.tick(s(0), Some(&g), &alive), vec![Transition::EnterStarted { game: g.clone() }]);
        assert_eq!(run(&mut m, 1, 2, Some(&g)), vec![]);
        assert_eq!(m.state().label(), "ENTERING");
        assert_eq!(m.tick(s(3), Some(&g), &alive), vec![Transition::SessionStarted { game: g.clone() }]);
        assert!(m.state().is_session());
    }

    #[test]
    fn short_focus_never_starts_a_session() {
        let mut m = sm();
        let g = game(1);
        run(&mut m, 0, 2, Some(&g));
        assert_eq!(m.tick(s(3), None, &alive), vec![Transition::EnterCancelled]);
        assert_eq!(m.state(), &State::Idle);
    }

    #[test]
    fn zero_debounce_starts_immediately() {
        let mut m = sm();
        m.set_timings(Timings { enter_debounce: Duration::ZERO, ..m.timings });
        let g = game(1);
        assert_eq!(m.tick(s(0), Some(&g), &alive), vec![Transition::SessionStarted { game: g }]);
    }

    #[test]
    fn alt_tab_within_grace_resumes() {
        let mut m = sm();
        let g = game(1);
        run(&mut m, 0, 10, Some(&g));
        assert_eq!(m.tick(s(11), None, &alive), vec![Transition::GraceStarted { game: g.clone() }]);
        assert!(run(&mut m, 12, 25, None).is_empty(), "still inside the 15 s grace");
        assert_eq!(m.tick(s(26), Some(&g), &alive), vec![Transition::GraceResumed { game: g.clone() }]);
        // Session start time is preserved across the grace.
        assert_eq!(m.state(), &State::Gaming { game: g, started: s(3) });
    }

    #[test]
    fn grace_expires() {
        let mut m = sm();
        let g = game(1);
        run(&mut m, 0, 10, Some(&g));
        m.tick(s(11), None, &alive);
        assert_eq!(run(&mut m, 12, 25, None), vec![]);
        let t = m.tick(s(26), None, &alive);
        assert_eq!(t, vec![Transition::SessionEnded { game: g, reason: EndReason::GraceExpired, duration: s(23) }]);
        assert_eq!(m.state(), &State::Idle);
    }

    #[test]
    fn process_exit_ends_immediately_even_in_grace() {
        let mut m = sm();
        let g = game(1);
        run(&mut m, 0, 10, Some(&g));
        let t = m.tick(s(11), Some(&g), &dead);
        assert!(matches!(t[0], Transition::SessionEnded { reason: EndReason::ProcessExited, .. }));

        let mut m = sm();
        run(&mut m, 0, 10, Some(&g));
        m.tick(s(11), None, &alive);
        let t = m.tick(s(12), None, &dead);
        assert!(matches!(t[0], Transition::SessionEnded { reason: EndReason::ProcessExited, .. }));
        assert_eq!(m.state(), &State::Idle);
    }

    #[test]
    fn switching_games_keeps_the_session() {
        let mut m = sm();
        let (a, b) = (game(1), game(2));
        run(&mut m, 0, 10, Some(&a));
        assert_eq!(m.tick(s(11), Some(&b), &alive), vec![Transition::GameSwitched { from: a.clone(), to: b.clone() }]);
        assert_eq!(m.state(), &State::Gaming { game: b.clone(), started: s(3) });
        // Also from grace.
        m.tick(s(12), None, &alive);
        assert_eq!(m.tick(s(13), Some(&a), &alive), vec![Transition::GameSwitched { from: b, to: a }]);
    }

    #[test]
    fn switching_during_debounce_restarts_it() {
        let mut m = sm();
        let (a, b) = (game(1), game(2));
        run(&mut m, 0, 2, Some(&a));
        assert_eq!(m.tick(s(3), Some(&b), &alive), vec![Transition::EnterStarted { game: b.clone() }]);
        assert_eq!(run(&mut m, 4, 5, Some(&b)), vec![]);
        assert_eq!(m.tick(s(6), Some(&b), &alive), vec![Transition::SessionStarted { game: b }]);
    }

    #[test]
    fn watchdog_stall_ends_session() {
        let mut m = sm();
        let g = game(1);
        run(&mut m, 0, 10, Some(&g));
        // 10 minutes with no ticks (laptop lid closed).
        let t = m.tick(s(610), Some(&g), &alive);
        assert!(matches!(t[0], Transition::SessionEnded { reason: EndReason::Stalled, .. }));
        // Same tick re-evaluates from IDLE: the game must pass the debounce again.
        assert_eq!(t[1], Transition::EnterStarted { game: g });
    }

    #[test]
    fn watchdog_max_duration() {
        let mut m = sm();
        let g = game(1);
        // Tick every 20 s (under the stall threshold) for over an hour.
        let mut ended_at = None;
        for t in (0..4000).step_by(20) {
            for tr in m.tick(s(t), Some(&g), &alive) {
                if let Transition::SessionEnded { reason: EndReason::MaxDuration, .. } = tr {
                    ended_at.get_or_insert(t);
                }
            }
        }
        let at = ended_at.expect("max-duration watchdog must fire");
        assert!((3600..3700).contains(&at), "fired at {at}");
    }

    #[test]
    fn force_idle_ends_session() {
        let mut m = sm();
        let g = game(1);
        run(&mut m, 0, 10, Some(&g));
        assert!(matches!(m.force_idle(s(11)), Some(Transition::SessionEnded { reason: EndReason::Forced, .. })));
        assert_eq!(m.state(), &State::Idle);
        assert_eq!(m.force_idle(s(12)), None);
    }
}
