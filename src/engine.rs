// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! The engine: detector + state machine + filter + config/library upkeep,
//! advanced by [`Engine::step`]. Shared by the console `run`/`detect` commands
//! and the tray app, which only differ in how they show [`EngineEvent`]s.
//!
//! Single-threaded by design: the caller runs `step()` on its STA thread and
//! pumps messages for [`Engine::wait_hint`] between steps.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::{self, Config, ConfigStore, ReloadOutcome};
use crate::detector::library::{self, GameRoots, WindowsLibraryEnv};
use crate::detector::rules::ExeRules;
use crate::detector::{Detector, GameId, WindowsProbe};
use crate::filter::listener::{self, WinRtSource};
use crate::filter::policy::{AllowReason, Policy};
use crate::filter::store::{self, HeldStore};
use crate::filter::{FilterEvent, FilterSession, FilterStats, NotificationSource};
use crate::pause::Pause;
use crate::platform::SystemProbe;
use crate::state::{State, StateMachine, Timings, Transition};

/// How often the config file is checked for changes.
const CONFIG_POLL: Duration = Duration::from_secs(2);
/// How often game libraries are rescanned (new installs).
const LIBRARY_RESCAN: Duration = Duration::from_mins(10);
/// Filter step interval while a filter is active.
const FILTER_STEP: Duration = Duration::from_millis(20);

/// How the engine should run.
#[derive(Debug, Clone, Copy)]
pub struct EngineOptions {
    pub interval: Duration,
    pub verbose: bool,
    /// Filter notifications during sessions (false = detection only).
    pub filtering: bool,
    pub dry_run: bool,
}

/// What happened in a step, for the UI / console to show.
#[derive(Debug, Clone)]
pub enum EngineEvent {
    Transition(Transition),
    Filter(FilterEvent),
    FilterStarted { existing: usize, events: bool, poll_ms: u128 },
    FilterStopped { why: &'static str },
    SessionSummary(SessionSummary),
    ConfigReloaded,
    ConfigRejected(String),
    PauseEnded,
}

/// End-of-session report.
#[derive(Debug, Clone)]
pub struct SessionSummary {
    pub game: String,
    pub played: Duration,
    /// Unix ms when the session started (held items at or after this belong to it).
    pub since_ms: i64,
    /// Per-app counts of what was held this session, most first.
    pub counts: Vec<(String, usize)>,
    pub stats: FilterStats,
    pub suspended: bool,
    pub dry_run: bool,
    /// False if the session ran without any filtering (paused, access denied, ...).
    pub filtered: bool,
}

/// Snapshot for the tray tooltip / status line.
#[derive(Debug, Clone)]
pub struct Status {
    pub state: &'static str,
    pub game: Option<String>,
    pub held_this_session: usize,
    pub paused_for: Option<Duration>,
}

struct ActiveFilter {
    src: WinRtSource,
    session: FilterSession,
}

struct SessionInfo {
    started_ms: i64,
    /// Stats from filter instances that already ended this session (pause/resume).
    carry: FilterStats,
    suspended: bool,
    filtered: bool,
}

/// The engine.
pub struct Engine {
    cfg: ConfigStore,
    detector: Detector,
    sm: StateMachine,
    probe: WindowsProbe,
    policy: Policy,
    held: HeldStore,
    own_aumid: Option<String>,
    opts: EngineOptions,
    active: Option<ActiveFilter>,
    session: Option<SessionInfo>,
    pause: Pause,
    start: Instant,
    next_tick: Instant,
    next_config: Instant,
    next_rescan: Instant,
    last_fg: Option<(u32, Option<String>, String)>,
    last_app: Option<String>,
    config_error: Option<String>,
    own_pid: u32,
    /// Run statistics.
    pub ticks: u64,
    pub tick_cost: Duration,
    pub sessions: u32,
    pub total_held: usize,
}

impl Engine {
    /// Loads config, discovers libraries and prepares (but doesn't open) the listener.
    #[must_use]
    pub fn new(config_path: PathBuf, opts: EngineOptions) -> Self {
        let (cfg, err) = ConfigStore::open(config_path);
        let config_error = match err {
            None => None,
            Some(config::ConfigError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {
                tracing::info!(path = %cfg.path().display(), "no config file; using default settings");
                None
            }
            Some(e) => {
                tracing::warn!(path = %cfg.path().display(), error = %e, "config invalid; using default settings");
                Some(e.to_string())
            }
        };
        let c = cfg.config();
        let detector = Detector::new(ExeRules::new(&c.games.include, &c.games.exclude), discover(c));
        let sm = StateMachine::new(timings(c));
        let own_aumid = listener::own_aumid();
        let policy = Policy::new(c, own_aumid.as_deref());
        let mut held = held_path(c).map_or_else(HeldStore::in_memory, HeldStore::persistent);
        held.purge(store::now_ms(), store::MAX_AGE);
        let now = Instant::now();
        Self {
            cfg,
            detector,
            sm,
            probe: WindowsProbe,
            policy,
            held,
            own_aumid,
            opts,
            active: None,
            session: None,
            pause: Pause::default(),
            start: now,
            next_tick: now,
            next_config: now + CONFIG_POLL,
            next_rescan: now + LIBRARY_RESCAN,
            last_fg: None,
            last_app: None,
            config_error,
            own_pid: std::process::id(),
            ticks: 0,
            tick_cost: Duration::ZERO,
            sessions: 0,
            total_held: 0,
        }
    }

    // ----- accessors ---------------------------------------------------------

    #[must_use]
    pub fn config(&self) -> &Config {
        self.cfg.config()
    }
    #[must_use]
    pub fn config_path(&self) -> &Path {
        self.cfg.path()
    }
    /// The last config problem (invalid file at start or a rejected edit), if any.
    #[must_use]
    pub fn config_error(&self) -> Option<&str> {
        self.config_error.as_deref()
    }
    #[must_use]
    pub fn roots(&self) -> &GameRoots {
        self.detector.roots()
    }
    #[must_use]
    pub fn has_identity(&self) -> bool {
        self.own_aumid.is_some()
    }
    #[must_use]
    pub fn own_aumid(&self) -> Option<&str> {
        self.own_aumid.as_deref()
    }
    #[must_use]
    pub fn held(&self) -> &HeldStore {
        &self.held
    }
    pub fn held_mut(&mut self) -> &mut HeldStore {
        &mut self.held
    }
    /// Full exe path of the most recent non-shell foreground app other than STNU.
    #[must_use]
    pub fn last_app(&self) -> Option<&str> {
        self.last_app.as_deref()
    }

    /// Status snapshot.
    #[must_use]
    pub fn status(&self) -> Status {
        let held_this_session = self.session.as_ref().map_or(0, |s| s.carry.held)
            + self.active.as_ref().map_or(0, |a| a.session.stats().held);
        Status {
            state: self.sm.state().label(),
            game: session_game(self.sm.state()).map(GameId::name),
            held_this_session,
            paused_for: self.pause.remaining(Instant::now()),
        }
    }

    /// How long the caller may wait (pumping messages) before the next `step`.
    #[must_use]
    pub fn wait_hint(&self) -> Duration {
        let until_tick = self.next_tick.saturating_duration_since(Instant::now());
        if self.active.is_some() { until_tick.min(FILTER_STEP) } else { until_tick }
    }

    // ----- actions -------------------------------------------------------------

    /// Rescans game libraries now.
    pub fn rescan(&mut self) {
        self.detector.set_roots(discover(self.cfg.config()));
        self.next_rescan = Instant::now() + LIBRARY_RESCAN;
    }

    /// Pauses filtering for `d`. An active filter stops at once (fail open).
    pub fn pause_for(&mut self, d: Duration) -> Vec<EngineEvent> {
        self.pause.pause(Instant::now(), d);
        let mut out = Vec::new();
        if self.stop_filter() {
            out.push(EngineEvent::FilterStopped { why: "paused" });
        }
        out
    }

    /// Ends a pause; if a game session is running, filtering starts again with a
    /// fresh baseline (toasts that arrived during the pause are left alone).
    pub fn resume(&mut self) -> Vec<EngineEvent> {
        self.pause.resume();
        self.maybe_start_filter()
    }

    /// Enables or disables filtering dynamically (e.g. when notification access
    /// is granted in Windows Settings while STNU is already running).
    pub fn set_filtering(&mut self, enabled: bool) -> Vec<EngineEvent> {
        self.opts.filtering = enabled;
        if enabled {
            self.maybe_start_filter()
        } else if self.stop_filter() {
            vec![EngineEvent::FilterStopped { why: "disabled" }]
        } else {
            Vec::new()
        }
    }

    /// Ends any session (shutdown). Returns the final events, including a summary.
    pub fn shutdown(&mut self) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        if let Some(t) = self.sm.force_idle(self.start.elapsed()) {
            self.on_transition(&t, &mut out);
            out.insert(0, EngineEvent::Transition(t));
        }
        out
    }

    // ----- the step ---------------------------------------------------------------

    /// Advances everything that is due. Never blocks for long.
    pub fn step(&mut self) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        let now = Instant::now();

        if self.pause.take_expired(now) {
            out.push(EngineEvent::PauseEnded);
            out.extend(self.maybe_start_filter());
        }

        if now >= self.next_tick {
            self.next_tick = now + self.opts.interval;
            self.detector_tick(&mut out);
        }

        if let Some(f) = self.active.as_mut() {
            let game = session_game(self.sm.state());
            let exe = game.and_then(|g| g.exe.as_deref());
            let name = game.map_or_default(GameId::name);
            for ev in f.session.step(&mut f.src, &self.policy, &mut self.held, exe, &name, now, store::now_ms()) {
                out.push(EngineEvent::Filter(ev));
            }
        }

        let after = Instant::now();
        if after >= self.next_config {
            self.next_config = after + CONFIG_POLL;
            self.reload_config(&mut out);
        }
        if after >= self.next_rescan {
            self.rescan();
        }
        out
    }

    fn detector_tick(&mut self, out: &mut Vec<EngineEvent>) {
        let t0 = Instant::now();
        let eval = self.detector.evaluate(&self.probe);
        let probe = self.probe;
        let transitions = self.sm.tick(self.start.elapsed(), eval.game.as_ref(), &|pid| probe.is_process_alive(pid));
        self.tick_cost += t0.elapsed();
        self.ticks += 1;

        if let Some(f) = &eval.foreground
            && !f.is_shell
            && f.pid != self.own_pid
            && let Some(exe) = &f.exe_path
        {
            self.last_app = Some(exe.clone());
        }

        if self.opts.verbose {
            let key = eval.foreground.as_ref().map(|f| (f.pid, f.exe_path.clone(), eval.signals.to_string()));
            if key != self.last_fg {
                if let Some(f) = &eval.foreground {
                    tracing::debug!(
                        exe = f.exe_path.as_deref().unwrap_or("<unreadable>"),
                        pid = f.pid,
                        quns = ?eval.notification_state,
                        signals = %eval.signals,
                        game = eval.game.is_some(),
                        "foreground changed"
                    );
                }
                self.last_fg = key;
            }
        }

        for t in transitions {
            out.push(EngineEvent::Transition(t.clone()));
            self.on_transition(&t, out);
        }
    }

    fn on_transition(&mut self, t: &Transition, out: &mut Vec<EngineEvent>) {
        match t {
            Transition::SessionStarted { .. } => {
                self.sessions += 1;
                self.session = Some(SessionInfo {
                    started_ms: store::now_ms(),
                    carry: FilterStats::default(),
                    suspended: false,
                    filtered: false,
                });
                out.extend(self.maybe_start_filter());
            }
            Transition::SessionEnded { game, duration, .. } => {
                self.stop_filter();
                if let Some(s) = self.session.take() {
                    let counts = if self.opts.dry_run { Vec::new() } else { self.held.counts_since(s.started_ms) };
                    self.total_held += s.carry.held;
                    out.push(EngineEvent::SessionSummary(SessionSummary {
                        game: game.name(),
                        played: *duration,
                        since_ms: s.started_ms,
                        counts,
                        stats: s.carry,
                        suspended: s.suspended,
                        dry_run: self.opts.dry_run,
                        filtered: s.filtered,
                    }));
                }
                self.held.purge(store::now_ms(), store::MAX_AGE);
            }
            _ => {}
        }
    }

    /// Starts a filter if a session is running, filtering is on and not paused.
    fn maybe_start_filter(&mut self) -> Vec<EngineEvent> {
        let mut out = Vec::new();
        if self.active.is_some()
            || self.session.is_none()
            || !self.opts.filtering
            || self.pause.is_paused(Instant::now())
        {
            return out;
        }
        let mut src = match WinRtSource::open() {
            Ok(s) => s,
            Err(e) => {
                tracing::warn!(error = %e, "could not open the notification listener; not filtering");
                return out;
            }
        };
        match FilterSession::start(&mut src, Instant::now(), self.opts.dry_run) {
            Ok(session) => {
                out.push(EngineEvent::FilterStarted {
                    existing: session.seen_count(),
                    events: src.events_supported(),
                    poll_ms: session.poll_interval().as_millis(),
                });
                if let Some(s) = self.session.as_mut() {
                    s.filtered = true;
                }
                self.active = Some(ActiveFilter { src, session });
            }
            Err(e) => tracing::warn!(error = %e, "could not read the notification list; not filtering"),
        }
        out
    }

    /// Stops the active filter (unsubscribes), folding its stats into the session.
    fn stop_filter(&mut self) -> bool {
        let Some(f) = self.active.take() else { return false };
        if let Some(s) = self.session.as_mut() {
            let st = f.session.stats();
            s.carry.held += st.held;
            s.carry.allowed += st.allowed;
            s.carry.errors += st.errors;
            s.suspended |= f.session.is_suspended();
        }
        true
    }

    fn reload_config(&mut self, out: &mut Vec<EngineEvent>) {
        let old_roots = self.cfg.config().games.extra_roots.clone();
        match self.cfg.poll() {
            ReloadOutcome::Unchanged => {}
            ReloadOutcome::Reloaded => {
                let c = self.cfg.config();
                self.detector.set_rules(ExeRules::new(&c.games.include, &c.games.exclude));
                self.sm.set_timings(timings(c));
                self.policy = Policy::new(c, self.own_aumid.as_deref());
                self.held.set_path(held_path(c));
                if c.games.extra_roots != old_roots {
                    self.detector.set_roots(discover(c));
                }
                self.config_error = None;
                out.push(EngineEvent::ConfigReloaded);
            }
            ReloadOutcome::Rejected(e) => {
                self.config_error = Some(e.to_string());
                out.push(EngineEvent::ConfigRejected(e.to_string()));
            }
        }
    }
}

fn discover(c: &Config) -> GameRoots {
    library::discover(&WindowsLibraryEnv, &c.games.extra_roots)
}

fn timings(c: &Config) -> Timings {
    Timings::from_config(c.general.enter_debounce_seconds, c.general.grace_seconds)
}

fn held_path(c: &Config) -> Option<PathBuf> {
    if c.general.persist_held { store::default_path() } else { None }
}

fn session_game(state: &State) -> Option<&GameId> {
    match state {
        State::Gaming { game, .. } | State::Grace { game, .. } => Some(game),
        _ => None,
    }
}

/// Logs an event. Privacy: app names, reasons and counts only, never
/// notification text.
pub fn log_event(ev: &EngineEvent, state: &str) {
    match ev {
        EngineEvent::Transition(t) => match t {
            Transition::EnterStarted { game } => {
                tracing::info!(state, "game in focus: {game}. Waiting out the debounce");
            }
            Transition::EnterCancelled => tracing::info!(state, "focus left before the debounce ended; no session"),
            Transition::SessionStarted { game } => tracing::info!(state, ">>> SESSION STARTED: {game}"),
            Transition::GraceStarted { game } => tracing::info!(state, "{game} lost focus; grace timer started"),
            Transition::GraceResumed { game } => tracing::info!(state, "{game} back in focus; session continues"),
            Transition::GameSwitched { from, to } => tracing::info!(state, "switched game: {from} -> {to}"),
            Transition::SessionEnded { game, reason, duration } => {
                tracing::info!(state, "<<< SESSION ENDED: {game} after {} s ({reason})", duration.as_secs());
            }
        },
        EngineEvent::Filter(f) => match f {
            FilterEvent::Held { app } => tracing::info!("held a notification from {app}"),
            FilterEvent::WouldHold { app } => tracing::info!("[dry run] would hold a notification from {app}"),
            FilterEvent::Allowed { app, reason } => {
                let why = match reason {
                    AllowReason::OwnApp => "STNU itself",
                    AllowReason::VipApp => "VIP app",
                    AllowReason::VipKeyword => "VIP keyword",
                    AllowReason::GameAllowApp => "allowed for this game",
                    AllowReason::ModeAllowAll => "mode allow_all",
                };
                tracing::info!("let through a notification from {app} ({why})");
            }
            FilterEvent::RemoveFailed { app, error } => {
                tracing::warn!(error, "could not remove a notification from {app}; it stays visible");
            }
            FilterEvent::ListenerError { error } => tracing::warn!(error, "notification listener error"),
            FilterEvent::Suspended => {
                tracing::warn!("too many listener errors: filtering suspended for this session (fail open)");
            }
        },
        EngineEvent::FilterStarted { existing, events, poll_ms } => {
            let mode = if *events { "event-driven" } else { "polling" };
            tracing::info!(existing, poll_ms, "filtering ON ({mode}); existing notifications are left alone");
        }
        EngineEvent::FilterStopped { why } => tracing::info!("filtering OFF ({why})"),
        EngineEvent::SessionSummary(s) => {
            let held: usize = s.counts.iter().map(|(_, n)| n).sum();
            tracing::info!(game = %s.game, held, allowed = s.stats.allowed, errors = s.stats.errors, "session summary");
        }
        EngineEvent::ConfigReloaded => tracing::info!("config reloaded"),
        EngineEvent::ConfigRejected(e) => {
            tracing::warn!(error = %e, "config change rejected; keeping the previous settings");
        }
        EngineEvent::PauseEnded => tracing::info!("pause ended; filtering resumes for the next notification"),
    }
}
