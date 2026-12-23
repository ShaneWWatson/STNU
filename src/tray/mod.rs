// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! The tray app: notification-area icon + menu, summary toast,
//! held-list window, pause for 1 hour. Runs the [`crate::engine::Engine`] on the main STA thread.

pub mod art;
#[cfg(windows)]
pub mod held_window;
#[cfg(windows)]
pub mod icons;
#[cfg(windows)]
pub mod shell;

#[cfg(windows)]
pub use imp::run;

#[cfg(windows)]
mod imp {
    use std::path::{Path, PathBuf};
    use std::time::{Duration, Instant};

    use anyhow::{Context, Result};
    use windows::Win32::Foundation::{CloseHandle, ERROR_ALREADY_EXISTS, GetLastError, HANDLE, LPARAM, WPARAM};
    use windows::Win32::System::Threading::CreateMutexW;
    use windows::Win32::UI::Shell::{FOLDERID_System, ShellExecuteW};
    use windows::Win32::UI::WindowsAndMessaging::{
        FindWindowW, MB_ICONINFORMATION, MB_ICONQUESTION, MB_OK, MB_YESNO, MESSAGEBOX_STYLE, PostMessageW,
        SW_SHOWNORMAL,
    };
    use windows::core::{HSTRING, w};

    use super::art::IconKind;
    use super::held_window::HeldWindow;
    use super::icons::IconSet;
    use super::shell::{self, Menu, MenuItem, TRAY_CLASS, Tray, UiCommand, WM_STNU_SHOW_HELD};
    use crate::apartment;
    use crate::config::SummaryMode;
    use crate::config_edit::{self, GameList};
    use crate::detector::rules::file_name;
    use crate::engine::{Engine, EngineEvent, EngineOptions, SessionSummary, log_event};
    use crate::filter::FilterEvent;
    use crate::filter::listener::{self, Access};
    use crate::firstrun::{self, AppState};
    use crate::notify::Notifier;
    use crate::pause::DEFAULT_PAUSE;
    use crate::platform::{known_folder, message_box};
    use crate::startup::{self, Startup};
    use crate::summary::{self, StatusInfo};

    const ID_FIX: u32 = 2;
    const ID_PAUSE: u32 = 10;
    const ID_ADD_GAME: u32 = 11;
    const ID_EXCLUDE: u32 = 12;
    const ID_VIEW: u32 = 13;
    const ID_CONFIG: u32 = 14;
    const ID_RESCAN: u32 = 15;
    const ID_STARTUP: u32 = 16;
    const ID_LOGS: u32 = 17;
    const ID_UNINSTALL: u32 = 18;
    const ID_QUIT: u32 = 99;
    /// How often to re-check notification access while it is denied/unavailable.
    const ACCESS_RECHECK: Duration = Duration::from_secs(5);

    /// Owns the single-instance mutex.
    struct InstanceGuard(HANDLE);
    impl Drop for InstanceGuard {
        fn drop(&mut self) {
            // SAFETY: handle from CreateMutexW, closed once.
            unsafe {
                let _ = CloseHandle(self.0);
            }
        }
    }

    /// `None` if another STNU tray is already running (it is asked to show the held list).
    fn single_instance() -> Result<Option<InstanceGuard>> {
        // SAFETY: named mutex in the session namespace; GetLastError read right after.
        unsafe {
            let h = CreateMutexW(None, true, w!("Local\\ShadowHawkX.STNU.Tray")).context("CreateMutexW")?;
            if GetLastError() == ERROR_ALREADY_EXISTS {
                let _ = CloseHandle(h);
                if let Ok(hwnd) = FindWindowW(TRAY_CLASS, None) {
                    let _ = PostMessageW(Some(hwnd), WM_STNU_SHOW_HELD, WPARAM(0), LPARAM(0));
                }
                return Ok(None);
            }
            Ok(Some(InstanceGuard(h)))
        }
    }

    /// Modal message box (only used before the engine starts, or for quick notices).
    fn ask(text: &str, style: MESSAGEBOX_STYLE) -> bool {
        message_box("STNU", text, style)
    }

    /// Explain, then ask (only if Windows has never asked).
    /// `explained` = the welcome already explained it. Returns (filtering possible, warning).
    fn check_access(explained: bool) -> (bool, Option<String>) {
        match listener::access_status() {
            Ok(Access::Allowed) => (true, None),
            Ok(Access::Unspecified) => {
                if !explained {
                    ask(listener::ACCESS_EXPLANATION, MB_OK | MB_ICONINFORMATION);
                }
                match listener::request_access() {
                    Ok(Access::Allowed) => (true, None),
                    _ => (false, Some("notification access is off".to_owned())),
                }
            }
            Ok(Access::Denied) => (false, Some("notification access is off".to_owned())),
            Err(e) => {
                tracing::warn!(error = %e, "notification listener unavailable");
                (false, Some("notification listener unavailable".to_owned()))
            }
        }
    }

    /// First run: welcome + privacy note, Windows' permission
    /// prompt, a default config file, and the start-with-Windows question.
    /// Shown once per [`firstrun::WELCOME_VERSION`]. Returns the access result.
    fn first_run(config_path: &Path) -> (bool, Option<String>) {
        let state_path = firstrun::default_path();
        let mut state = state_path.as_deref().map_or_else(AppState::default, AppState::load);
        if !state.needs_welcome() {
            return check_access(false);
        }
        tracing::info!("first run: showing the welcome");
        ask(firstrun::WELCOME_TEXT, MB_OK | MB_ICONINFORMATION);
        let access = check_access(true);
        if let Err(e) = crate::config::ensure_exists(config_path) {
            tracing::warn!(error = %e, "could not create the default config");
        }
        if startup::state() == Startup::Off && ask(firstrun::STARTUP_QUESTION, MB_YESNO | MB_ICONQUESTION) {
            match startup::set(true) {
                Ok(s) => tracing::info!(state = ?s, "start with Windows"),
                Err(e) => tracing::warn!(error = %e, "could not turn on start with Windows"),
            }
        }
        state.welcome_shown = firstrun::WELCOME_VERSION;
        if let Some(p) = &state_path
            && let Err(e) = state.save(p)
        {
            tracing::warn!(error = %e, "could not save first-run state");
        }
        access
    }

    fn shell_open(target: &str) -> bool {
        // SAFETY: ShellExecuteW with HSTRING-backed NUL-terminated string; returns > 32 on success.
        let r = unsafe { ShellExecuteW(None, w!("open"), &HSTRING::from(target), None, None, SW_SHOWNORMAL) };
        r.0 as isize > 32
    }

    fn system32_notepad() -> String {
        if let Ok(dir) = known_folder(&FOLDERID_System) {
            let candidate = dir.join("notepad.exe");
            if candidate.is_file() {
                return candidate.to_string_lossy().into_owned();
            }
        }
        "notepad.exe".to_owned()
    }

    fn open_config(path: &Path) {
        if let Err(e) = crate::config::ensure_exists(path) {
            tracing::warn!(error = %e, "could not create the config file");
        }
        let p = path.to_string_lossy();
        let is_toml = path.extension().is_some_and(|e| e.eq_ignore_ascii_case("toml"));
        if !is_toml || !shell_open(&p) {
            // Only delegate .toml files to shell associations; otherwise (or if no
            // app is registered for .toml) open directly in Notepad from System32.
            let notepad = system32_notepad();
            let args = format!("\"{p}\"");
            // SAFETY: ShellExecuteW with HSTRING-backed NUL-terminated strings.
            unsafe {
                let _ =
                    ShellExecuteW(None, w!("open"), &HSTRING::from(notepad), &HSTRING::from(args), None, SW_SHOWNORMAL);
            }
        }
    }

    fn fmt_time(ms: i64) -> String {
        chrono::DateTime::from_timestamp_millis(ms)
            .map_or_default(|t| t.with_timezone(&chrono::Local).format("%a %H:%M").to_string())
    }

    fn startup_item(state: Startup) -> MenuItem {
        let mut item = MenuItem::new(ID_STARTUP, "Start with Windows");
        match state {
            Startup::On => item.checked = true,
            Startup::Off | Startup::OffByUser => {}
            Startup::ByPolicy { on } => {
                item.checked = on;
                item = item.disabled();
            }
            Startup::Unavailable => {
                item = MenuItem::new(ID_STARTUP, "Start with Windows (needs package identity)").disabled();
            }
        }
        item
    }

    fn toggle_startup(tray: &Tray) {
        match startup::state() {
            Startup::OffByUser => {
                // Windows doesn't let apps undo the user's own choice; send them to the setting.
                tray.balloon("STNU", "You turned STNU off in Startup apps. Turn it back on there.", false, false);
                shell_open("ms-settings:startupapps");
            }
            current => {
                let want = current != Startup::On;
                match startup::set(want) {
                    Ok(Startup::On) => tray.balloon("STNU", "STNU will start when you sign in.", false, false),
                    Ok(Startup::OffByUser) => tray.balloon(
                        "STNU",
                        "Windows says startup was turned off by you; change it in Settings > Apps > Startup.",
                        true,
                        false,
                    ),
                    Ok(_) => tray.balloon("STNU", "STNU won't start automatically.", false, false),
                    Err(e) => tray.balloon("STNU could not change startup", &format!("{e:#}"), true, false),
                }
            }
        }
    }

    /// Everything the loop owns.
    struct App {
        engine: Engine,
        tray: Tray,
        icons: IconSet,
        held_win: HeldWindow,
        notifier: Option<Notifier>,
        access_warning: Option<String>,
        filtering_possible: bool,
        shown: (IconKind, String),
        warned: Option<String>,
        next_access_check: Instant,
    }

    impl App {
        fn warning(&self) -> Option<String> {
            self.access_warning.clone().or_else(|| {
                self.engine
                    .config_error()
                    .map(|_| "the config file has an error (using the last good settings)".to_owned())
            })
        }

        fn status_text(&self) -> String {
            let st = self.engine.status();
            let warning = self.warning();
            summary::status_line(&StatusInfo {
                game: st.game.as_deref(),
                held_this_session: st.held_this_session,
                paused_for: st.paused_for,
                warning: warning.as_deref(),
            })
        }

        fn refresh_icon(&mut self) {
            let st = self.engine.status();
            let w = self.warning();
            let kind = if w.is_some() {
                IconKind::Warning
            } else if st.paused_for.is_some() {
                IconKind::Paused
            } else if st.game.is_some() {
                IconKind::Gaming
            } else {
                IconKind::Idle
            };
            let line = summary::status_line(&StatusInfo {
                game: st.game.as_deref(),
                held_this_session: st.held_this_session,
                paused_for: st.paused_for,
                warning: w.as_deref(),
            });
            let tip: String = format!("STNU – {line}").chars().take(127).collect();
            if kind != self.shown.0 || tip != self.shown.1 {
                self.tray.update(self.icons.get(kind), &tip);
                self.shown = (kind, tip);
            }
            // Tell the user once per distinct problem (click the icon for the fix).
            if let Some(msg) = &w
                && w != self.warned
            {
                self.tray.balloon(
                    "STNU needs attention",
                    &format!("{msg}. Click the tray icon for the fix."),
                    true,
                    false,
                );
            }
            self.warned = w;
        }

        fn maybe_recheck_access(&mut self) {
            if self.access_warning.is_none() {
                return;
            }
            let now = Instant::now();
            if now < self.next_access_check {
                return;
            }
            self.next_access_check = now + ACCESS_RECHECK;
            if matches!(listener::access_status(), Ok(Access::Allowed)) {
                self.access_warning = None;
                self.filtering_possible = true;
                let evs = self.engine.set_filtering(true);
                self.on_events(evs);
                self.tray.balloon("STNU", "Notification access is now on. Filtering is active.", false, false);
            }
        }

        fn refresh_held(&self) {
            if self.held_win.is_open() {
                self.held_win.set_text(&summary::held_list_text(self.engine.held().items(), &fmt_time));
            }
        }

        fn menu(&self) -> Menu {
            let paused = self.engine.status().paused_for.is_some();
            let app = self.engine.last_app().map(|p| file_name(p).to_owned());
            let mut m: Menu = vec![Some(MenuItem::new(1, self.status_text()).disabled())];
            if let Some(w) = &self.access_warning {
                m.push(Some(MenuItem::new(ID_FIX, format!("Fix: {w} – open Windows settings…"))));
            } else if self.engine.config_error().is_some() {
                m.push(Some(MenuItem::new(ID_FIX, "Fix: the config file has an error – open it…")));
            }
            m.push(None);
            let pause = if paused {
                MenuItem::new(ID_PAUSE, "Resume filtering")
            } else {
                MenuItem::new(ID_PAUSE, "Pause filtering for 1 hour")
            };
            m.push(Some(if self.filtering_possible { pause } else { pause.disabled() }));
            if let Some(a) = &app {
                m.push(Some(MenuItem::new(ID_ADD_GAME, format!("Add \"{a}\" to games"))));
                m.push(Some(MenuItem::new(ID_EXCLUDE, format!("Never treat \"{a}\" as a game"))));
            } else {
                m.push(Some(MenuItem::new(ID_ADD_GAME, "Add current app to games").disabled()));
                m.push(Some(MenuItem::new(ID_EXCLUDE, "Exclude current app").disabled()));
            }
            m.push(None);
            m.push(Some(MenuItem::new(ID_VIEW, format!("View held notifications ({})", self.engine.held().len()))));
            m.push(Some(MenuItem::new(ID_CONFIG, "Open config file")));
            m.push(Some(MenuItem::new(ID_RESCAN, "Rescan game libraries")));
            m.push(Some(startup_item(startup::state())));
            m.push(Some(MenuItem::new(ID_LOGS, "Open log folder")));
            if crate::installer::installed_uninstaller().is_some() {
                m.push(Some(MenuItem::new(ID_UNINSTALL, "Uninstall STNU…")));
            }
            m.push(None);
            m.push(Some(MenuItem::new(ID_QUIT, "Quit")));
            m
        }

        /// Returns false to quit.
        fn on_command(&mut self, cmd: UiCommand) -> bool {
            match cmd {
                UiCommand::Quit => return false,
                UiCommand::ShowMenu => {
                    let chosen = self.tray.show_menu(&self.menu());
                    return self.on_menu(chosen);
                }
                UiCommand::ViewHeld => {
                    let text = summary::held_list_text(self.engine.held().items(), &fmt_time);
                    if let Err(e) = self.held_win.show(&text) {
                        tracing::warn!(error = %e, "could not open the held list");
                    }
                }
                UiCommand::ClearHeld => {
                    self.engine.held_mut().clear();
                    self.refresh_held();
                }
                UiCommand::HeldWindowClosed => self.held_win.closed(),
                UiCommand::ReAddIcon => {
                    if let Err(e) = self.tray.add() {
                        tracing::warn!(error = %e, "could not re-add the tray icon");
                    }
                }
            }
            true
        }

        fn on_menu(&mut self, id: u32) -> bool {
            match id {
                ID_QUIT => return false,
                ID_FIX if self.access_warning.is_some() => {
                    shell_open("ms-settings:privacy-notifications");
                }
                ID_FIX | ID_CONFIG => open_config(self.engine.config_path()),
                ID_PAUSE => {
                    let evs = if self.engine.status().paused_for.is_some() {
                        self.engine.resume()
                    } else {
                        self.engine.pause_for(DEFAULT_PAUSE)
                    };
                    self.on_events(evs);
                }
                ID_ADD_GAME | ID_EXCLUDE => {
                    if let Some(exe) = self.engine.last_app().map(|p| file_name(p).to_owned()) {
                        let (list, done) = if id == ID_ADD_GAME {
                            (GameList::Include, "now counts as a game")
                        } else {
                            (GameList::Exclude, "will never count as a game")
                        };
                        match config_edit::add_exe_to_file(self.engine.config_path(), list, &exe) {
                            Ok(()) => self.tray.balloon("STNU", &format!("{exe} {done}."), false, false),
                            Err(e) => {
                                self.tray.balloon("STNU could not change the config", &format!("{e:#}"), true, false);
                            }
                        }
                    }
                }
                ID_VIEW => return self.on_command(UiCommand::ViewHeld),
                ID_STARTUP => toggle_startup(&self.tray),
                ID_LOGS => {
                    if let Some(d) = crate::logging::default_dir() {
                        let _ = std::fs::create_dir_all(&d);
                        shell_open(&d.to_string_lossy());
                    }
                }
                ID_UNINSTALL => {
                    // uninstall.exe asks first, then stops this tray itself (so if the
                    // user says No, STNU keeps running).
                    let started = crate::installer::installed_uninstaller()
                        .ok_or_else(|| std::io::Error::other("uninstall.exe is missing"))
                        .and_then(|u| std::process::Command::new(u).arg("--uninstall").spawn());
                    if let Err(e) = started {
                        self.tray.balloon("STNU could not start the uninstaller", &e.to_string(), true, false);
                    }
                }
                ID_RESCAN => {
                    self.engine.rescan();
                    self.tray.balloon(
                        "STNU",
                        &format!("Found {} game folder(s).", self.engine.roots().len()),
                        false,
                        false,
                    );
                }
                _ => {}
            }
            true
        }

        fn on_events(&mut self, evs: Vec<EngineEvent>) {
            let state = self.engine.status().state;
            for ev in evs {
                log_event(&ev, state);
                match &ev {
                    EngineEvent::Filter(FilterEvent::Held { .. }) => self.refresh_held(),
                    EngineEvent::SessionSummary(s) => self.on_summary(s),
                    _ => {}
                }
            }
        }

        fn on_summary(&mut self, s: &SessionSummary) {
            let held: usize = s.counts.iter().map(|(_, n)| n).sum();
            self.refresh_held();
            if held == 0 || s.dry_run {
                return;
            }
            match self.engine.config().general.summary {
                SummaryMode::None => {}
                SummaryMode::Toast => {
                    let (headline, breakdown) = summary::summary_text(&s.game, s.played, &s.counts);
                    let posted = self.notifier.as_mut().is_some_and(|n| {
                        n.summary(&headline, &breakdown)
                            .map_err(|e| tracing::warn!(error = %e, "summary toast failed"))
                            .is_ok()
                    });
                    if !posted {
                        self.tray.balloon(&headline, &breakdown, false, true);
                    }
                }
                SummaryMode::Repost => {
                    let items: Vec<_> =
                        self.engine.held().items().iter().filter(|i| i.held_at_ms >= s.since_ms).collect();
                    let posted = self.notifier.as_mut().is_some_and(|n| {
                        n.repost(&items).map_err(|e| tracing::warn!(error = %e, "repost failed")).is_ok()
                    });
                    if !posted {
                        let (headline, breakdown) = summary::summary_text(&s.game, s.played, &s.counts);
                        self.tray.balloon(&headline, &breakdown, false, true);
                    }
                }
            }
        }
    }

    /// Runs the tray app until Quit (or `stop()` returns true).
    ///
    /// # Errors
    /// Fatal UI setup failures (tray icon can't be created).
    pub fn run(config_path: PathBuf, open_held: bool, stop: &dyn Fn() -> bool) -> Result<()> {
        let Some(_guard) = single_instance()? else {
            println!("STNU is already running (asked it to show the held list).");
            return Ok(());
        };
        let (filtering_possible, access_warning) = first_run(&config_path);
        let engine = Engine::new(
            config_path,
            EngineOptions {
                interval: Duration::from_millis(500),
                verbose: false,
                filtering: filtering_possible,
                dry_run: false,
            },
        );
        tracing::info!(
            roots = engine.roots().len(),
            filtering = filtering_possible,
            identity = engine.has_identity(),
            "STNU tray running"
        );
        let notifier = engine.own_aumid().and_then(|a| {
            Notifier::new(a).map_err(|e| tracing::warn!(error = %e, "toasts unavailable; using balloons")).ok()
        });
        let icons = IconSet::new()?;
        let tray = Tray::new(icons.get(IconKind::Idle), "STNU")?;
        let mut app = App {
            engine,
            tray,
            icons,
            held_win: HeldWindow::default(),
            notifier,
            access_warning,
            filtering_possible,
            shown: (IconKind::Idle, String::new()),
            warned: None,
            next_access_check: Instant::now() + ACCESS_RECHECK,
        };
        if open_held {
            shell::push(UiCommand::ViewHeld);
        }

        'outer: loop {
            for cmd in shell::drain() {
                if !app.on_command(cmd) {
                    break 'outer;
                }
            }
            if stop() {
                break;
            }
            app.maybe_recheck_access();
            let evs = app.engine.step();
            app.on_events(evs);
            app.refresh_icon();
            if apartment::pump_until(app.engine.wait_hint(), || shell::has_pending() || stop()) {
                break 'outer;
            }
        }

        let evs = app.engine.shutdown();
        app.on_events(evs);
        app.held_win.close();
        tracing::info!(sessions = app.engine.sessions, held = app.engine.total_held, "STNU tray stopped");
        Ok(())
    }
}
