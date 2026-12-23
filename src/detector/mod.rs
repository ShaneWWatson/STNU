// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Game detection: combines the signals into a verdict.
//!
//! | Signal | Strength | Source |
//! |---|---|---|
//! | A include list | strong | [`rules`] |
//! | B game library | strong | [`library`] |
//! | C QUNS D3D full screen | strong | [`quns`] |
//! | D window covers monitor | weak | [`foreground`] |
//! | E QUNS busy | weak | [`quns`] |
//! | X exclude list | **veto** | [`rules`] |
//!
//! Any strong signal, or both weak ones, means "gaming", unless vetoed.

pub mod library;
pub mod rules;

#[cfg(windows)]
pub mod foreground;
#[cfg(windows)]
pub mod quns;

use std::fmt;

use crate::platform::{ForegroundInfo, NotificationState, SystemProbe};
use library::GameRoots;
use rules::{ExeRules, file_name};

/// Which signals fired for the current foreground window.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
#[allow(clippy::struct_excessive_bools)] // one flag per spec signal, by design
pub struct Signals {
    /// A: exe on the include list.
    pub include: bool,
    /// B: exe inside a game library.
    pub library: bool,
    /// C: exclusive D3D full screen.
    pub d3d_fullscreen: bool,
    /// D: window covers its whole monitor.
    pub borderless: bool,
    /// E: QUNS reports busy (full-screen app).
    pub busy: bool,
    /// X: exe on the exclude list (veto).
    pub exclude: bool,
}

impl Signals {
    /// The spec's scoring rule.
    #[must_use]
    pub fn verdict(self) -> bool {
        if self.exclude {
            return false;
        }
        let strong = self.include || self.library || self.d3d_fullscreen;
        let weak = u8::from(self.borderless) + u8::from(self.busy);
        strong || weak >= 2
    }
}

impl fmt::Display for Signals {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let flags = [
            (self.include, "A:include"),
            (self.library, "B:library"),
            (self.d3d_fullscreen, "C:d3d-fullscreen"),
            (self.borderless, "D:covers-monitor"),
            (self.busy, "E:busy"),
            (self.exclude, "X:EXCLUDED"),
        ];
        let on: Vec<&str> = flags.iter().filter(|(b, _)| *b).map(|(_, n)| *n).collect();
        if on.is_empty() { f.write_str("none") } else { f.write_str(&on.join(" ")) }
    }
}

/// Identifies one running game (one process).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameId {
    /// Process id; sessions follow the process.
    pub pid: u32,
    /// Full exe path, if readable.
    pub exe: Option<String>,
}

impl GameId {
    /// Display name: exe file name, or `pid 1234` when the path is unknown.
    #[must_use]
    pub fn name(&self) -> String {
        self.exe.as_deref().map_or_else(|| format!("pid {}", self.pid), |e| file_name(e).to_owned())
    }

    /// Same game = same process.
    #[must_use]
    pub fn same_as(&self, other: &Self) -> bool {
        self.pid == other.pid
    }
}

impl fmt::Display for GameId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} (pid {})", self.name(), self.pid)
    }
}

/// Result of one detector evaluation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Evaluation {
    pub foreground: Option<ForegroundInfo>,
    pub notification_state: Option<NotificationState>,
    pub signals: Signals,
    /// `Some` exactly when the verdict is "gaming".
    pub game: Option<GameId>,
}

/// Pure scoring of one snapshot.
#[must_use]
pub fn evaluate(
    fg: Option<&ForegroundInfo>,
    quns: Option<NotificationState>,
    rules: &ExeRules,
    roots: &GameRoots,
) -> Evaluation {
    let mut signals = Signals::default();
    let fg_usable = fg.filter(|f| !f.is_shell);

    if let Some(f) = fg_usable {
        if let Some(exe) = f.exe_path.as_deref() {
            signals.include = rules.is_included(exe);
            signals.library = roots.contains(exe);
            signals.exclude = rules.is_excluded(exe);
        }
        signals.borderless = f.covers_monitor;
        signals.d3d_fullscreen = quns == Some(NotificationState::D3dFullScreen);
        signals.busy = quns == Some(NotificationState::Busy);
    }

    let game = match fg_usable {
        Some(f) if signals.verdict() => Some(GameId { pid: f.pid, exe: f.exe_path.clone() }),
        _ => None,
    };
    Evaluation { foreground: fg.cloned(), notification_state: quns, signals, game }
}

/// Holds the current rules and roots and evaluates the live system.
#[derive(Debug, Clone, Default)]
pub struct Detector {
    rules: ExeRules,
    roots: GameRoots,
}

impl Detector {
    /// Creates a detector.
    #[must_use]
    pub fn new(rules: ExeRules, roots: GameRoots) -> Self {
        Self { rules, roots }
    }

    /// Replaces the include/exclude rules (config reload).
    pub fn set_rules(&mut self, rules: ExeRules) {
        self.rules = rules;
    }

    /// Replaces the library roots (rescan).
    pub fn set_roots(&mut self, roots: GameRoots) {
        self.roots = roots;
    }

    /// Current roots.
    #[must_use]
    pub fn roots(&self) -> &GameRoots {
        &self.roots
    }

    /// Evaluates the system right now.
    pub fn evaluate(&self, probe: &dyn SystemProbe) -> Evaluation {
        let fg = probe.foreground();
        let quns = probe.notification_state();
        evaluate(fg.as_ref(), quns, &self.rules, &self.roots)
    }
}

/// The real Windows implementation of [`SystemProbe`].
#[cfg(windows)]
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsProbe;

#[cfg(windows)]
impl SystemProbe for WindowsProbe {
    fn foreground(&self) -> Option<ForegroundInfo> {
        foreground::query()
    }
    fn notification_state(&self) -> Option<NotificationState> {
        quns::query()
    }
    fn is_process_alive(&self, pid: u32) -> bool {
        crate::platform::is_process_alive(pid)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn fg(exe: Option<&str>, covers: bool) -> ForegroundInfo {
        ForegroundInfo {
            pid: 42,
            exe_path: exe.map(str::to_owned),
            class_name: "X".into(),
            is_shell: false,
            covers_monitor: covers,
        }
    }

    fn setup() -> (ExeRules, GameRoots) {
        let rules = ExeRules::new(&["mygame.exe".into()], &["chrome.exe".into(), "vlc.exe".into()]);
        let mut roots = GameRoots::default();
        roots.add(library::Source::Steam, PathBuf::from(r"C:\Steam\steamapps\common"));
        (rules, roots)
    }

    #[test]
    fn scoring_table() {
        let s = |include, library, d3d, borderless, busy, exclude| Signals {
            include,
            library,
            d3d_fullscreen: d3d,
            borderless,
            busy,
            exclude,
        };
        assert!(s(true, false, false, false, false, false).verdict(), "A alone");
        assert!(s(false, true, false, false, false, false).verdict(), "B alone");
        assert!(s(false, false, true, false, false, false).verdict(), "C alone");
        assert!(!s(false, false, false, true, false, false).verdict(), "D alone is weak");
        assert!(!s(false, false, false, false, true, false).verdict(), "E alone is weak");
        assert!(s(false, false, false, true, true, false).verdict(), "D + E");
        assert!(!s(true, true, true, true, true, true).verdict(), "veto always wins");
    }

    #[test]
    fn steam_game_borderless_and_fullscreen() {
        let (r, roots) = setup();
        let game = r"C:\Steam\steamapps\common\Doom\DOOMx64.exe";
        let e = evaluate(Some(&fg(Some(game), true)), Some(NotificationState::Busy), &r, &roots);
        assert!(e.signals.library && e.game.is_some());
        let e = evaluate(Some(&fg(Some(game), true)), Some(NotificationState::D3dFullScreen), &r, &roots);
        assert_eq!(e.game.unwrap().name(), "DOOMx64.exe");
    }

    #[test]
    fn windowed_unknown_game_is_idle() {
        let (r, roots) = setup();
        let e = evaluate(
            Some(&fg(Some(r"C:\Itch\game.exe"), false)),
            Some(NotificationState::AcceptsNotifications),
            &r,
            &roots,
        );
        assert_eq!(e.game, None);
    }

    #[test]
    fn included_game_detected_even_windowed() {
        let (r, roots) = setup();
        let e = evaluate(Some(&fg(Some(r"C:\Itch\MyGame.exe"), false)), None, &r, &roots);
        assert!(e.signals.include && e.game.is_some());
    }

    #[test]
    fn fullscreen_browser_and_vlc_are_vetoed() {
        let (r, roots) = setup();
        for exe in [r"C:\Program Files\Google\Chrome\Application\chrome.exe", r"C:\VLC\vlc.exe"] {
            let e = evaluate(Some(&fg(Some(exe), true)), Some(NotificationState::Busy), &r, &roots);
            assert!(e.signals.exclude && e.game.is_none(), "{exe}");
        }
    }

    #[test]
    fn elevated_game_falls_back_to_quns_and_geometry() {
        let (r, roots) = setup();
        let e = evaluate(Some(&fg(None, true)), Some(NotificationState::Busy), &r, &roots);
        assert_eq!(e.game, Some(GameId { pid: 42, exe: None }));
        assert_eq!(e.game.unwrap().name(), "pid 42");
        let e = evaluate(Some(&fg(None, false)), Some(NotificationState::AcceptsNotifications), &r, &roots);
        assert_eq!(e.game, None);
    }

    #[test]
    fn shell_and_no_window_are_never_games() {
        let (r, roots) = setup();
        let mut shell = fg(None, true);
        shell.is_shell = true;
        assert_eq!(evaluate(Some(&shell), Some(NotificationState::D3dFullScreen), &r, &roots).game, None);
        assert_eq!(evaluate(None, Some(NotificationState::D3dFullScreen), &r, &roots).game, None);
    }

    #[test]
    fn signals_display() {
        assert_eq!(Signals::default().to_string(), "none");
        let s = Signals { library: true, borderless: true, ..Signals::default() };
        assert_eq!(s.to_string(), "B:library D:covers-monitor");
    }
}
