// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Entry points for the tray and console executables.
//!
//! * [`run_tray_exe`]: `stnu.exe` (tray app, file logging, errors in a message box).
//! * [`run`]: `stnu-cli.exe` (console commands, console logging).
//! * The third executable, `stnu-setup.exe`, enters at [`crate::installer::setup_main`].
//!
//! Everything runs on one STA thread. The [`Engine`] does the work; this file
//! only decides how to show it (console lines, or the tray via [`crate::tray`]).

use std::path::{Path, PathBuf};
use std::process::ExitCode;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, anyhow};
use windows::Win32::Foundation::TRUE;
use windows::Win32::System::Console::SetConsoleCtrlHandler;
use windows::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_ICONINFORMATION, MB_OK, MESSAGEBOX_STYLE};
use windows::core::BOOL;

use crate::apartment::{self, Sta};
use crate::cli::{Cli, Command, LoopOptions};
use crate::config::{self, Config, ConfigStore};
use crate::detector::library::{self, GameRoots, WindowsLibraryEnv};
use crate::detector::rules::ExeRules;
use crate::detector::{Detector, Evaluation, WindowsProbe};
use crate::engine::{Engine, EngineEvent, EngineOptions, SessionSummary, log_event};
use crate::filter::listener::{self, Access};
use crate::filter::store::{self, HeldStore};
use crate::startup::{self, Startup};
use crate::summary;

static STOP: AtomicBool = AtomicBool::new(false);

extern "system" fn on_ctrl(_ctrl_type: u32) -> BOOL {
    STOP.store(true, Ordering::SeqCst);
    TRUE // handled: let the loop exit cleanly
}

/// RAII guard for the console Ctrl+C handler so it is always unregistered.
struct CtrlHandler;

impl CtrlHandler {
    fn install() -> Result<Self> {
        STOP.store(false, Ordering::SeqCst);
        // SAFETY: registers a plain extern "system" fn; removed in Drop.
        unsafe { SetConsoleCtrlHandler(Some(on_ctrl), true) }.context("SetConsoleCtrlHandler")?;
        Ok(Self)
    }
}

impl Drop for CtrlHandler {
    fn drop(&mut self) {
        // SAFETY: unregister the handler registered in `install`.
        let _ = unsafe { SetConsoleCtrlHandler(Some(on_ctrl), false) };
    }
}

/// Runs a parsed command.
///
/// # Errors
/// Config or OS failures that prevent the command from running.
pub fn run(cli: &Cli) -> Result<()> {
    let verbose = matches!(
        cli.command,
        Command::Detect { opts: LoopOptions { verbose: true, .. } }
            | Command::Run { opts: LoopOptions { verbose: true, .. }, .. }
    );
    crate::logging::init_console(verbose);
    let path = config_path(cli)?;

    // WinRT (listener, toasts, access prompt) needs an STA; harmless for the other commands.
    let _sta = Sta::init()?;

    match cli.command.clone() {
        Command::Help => Ok(()),
        Command::Tray { open_held } => {
            let _ctrl = CtrlHandler::install()?;
            crate::tray::run(path, open_held, &|| STOP.load(Ordering::SeqCst))
        }
        Command::Config { init } => cmd_config(&path, init),
        Command::Roots => {
            cmd_roots(&path);
            Ok(())
        }
        Command::Probe { delay } => {
            cmd_probe(&path, delay);
            Ok(())
        }
        Command::Access => cmd_access(),
        Command::Startup { set } => cmd_startup(set),
        Command::Held => {
            cmd_held();
            Ok(())
        }
        Command::Detect { opts } => cmd_loop(path, opts, None),
        Command::Run { opts, dry_run } => cmd_loop(path, opts, Some(dry_run)),
    }
}

fn config_path(cli: &Cli) -> Result<PathBuf> {
    cli.config_path
        .clone()
        .or_else(config::default_path)
        .ok_or_else(|| anyhow!("APPDATA is not set; pass --config PATH"))
}

fn message_box(text: &str, style: MESSAGEBOX_STYLE) {
    crate::platform::message_box("STNU", text, MB_OK | style);
}

/// `stnu.exe` entry point: the tray app. No console exists, so problems are
/// shown in a message box and written to the log file.
pub fn run_tray_exe(args: impl Iterator<Item = String>) -> ExitCode {
    let args: Vec<String> = args.collect();
    // Hidden helper for `stnu-cli startup`: the startup task belongs to this exe.
    if args.first().map(String::as_str) == Some("--startup") {
        return startup_helper(args.get(1).map(String::as_str));
    }
    let cli = match crate::cli::parse(args) {
        Ok(c) => c,
        Err(e) => {
            message_box(
                &format!("{e}\n\nstnu.exe options: --open-held, --config PATH.\nConsole commands are in stnu-cli.exe."),
                MB_ICONERROR,
            );
            return ExitCode::from(2);
        }
    };
    let open_held = match cli.command {
        Command::Tray { open_held } => open_held,
        Command::Help => {
            message_box(
                "stnu.exe starts the STNU tray app.\n\nOptions:\n  --open-held   open the held-notifications window\n  --config PATH use another config file\n\nConsole commands (run, detect, probe, ...) are in stnu-cli.exe.",
                MB_ICONINFORMATION,
            );
            return ExitCode::SUCCESS;
        }
        _ => {
            message_box("That is a console command. Run it with stnu-cli.exe instead.", MB_ICONERROR);
            return ExitCode::from(2);
        }
    };

    // Keep the guard alive until exit so the log is flushed.
    let _log_guard = crate::logging::default_dir().and_then(|d| crate::logging::init_file(&d).ok());
    crate::logging::install_panic_hook();

    let result = config_path(&cli).and_then(|path| {
        let _sta = Sta::init()?;
        crate::tray::run(path, open_held, &|| false)
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            tracing::error!("STNU stopped: {e:#}");
            message_box(&format!("STNU could not start:\n\n{e:#}"), MB_ICONERROR);
            ExitCode::FAILURE
        }
    }
}

/// Loads config for one-shot commands, falling back to defaults (fail open).
fn load_store(path: &Path) -> ConfigStore {
    let (store, err) = ConfigStore::open(path.to_owned());
    match err {
        None => {}
        Some(config::ConfigError::Io { source, .. }) if source.kind() == std::io::ErrorKind::NotFound => {}
        Some(e) => tracing::warn!(path = %store.path().display(), error = %e, "using default settings"),
    }
    store
}

// ---------------------------------------------------------------------------
// Small commands
// ---------------------------------------------------------------------------

fn cmd_config(path: &Path, init: bool) -> Result<()> {
    println!("config file: {}", path.display());
    if init {
        if config::ensure_exists(path).with_context(|| format!("writing {}", path.display()))? {
            println!("wrote the default config.");
        } else {
            println!("a config already exists; left it unchanged.");
        }
    }
    if !path.exists() {
        println!("(no file yet: defaults are used. Run `stnu-cli config --init` to create one.)");
        return Ok(());
    }
    match Config::load(path) {
        Ok(c) => {
            println!("OK: config is valid.");
            println!(
                "  mode {:?}, summary {:?}, grace {} s, debounce {} s, {} VIP apps, {} VIP keywords, {} include, {} exclude, {} extra roots, {} overrides",
                c.general.default_mode,
                c.general.summary,
                c.general.grace_seconds,
                c.general.enter_debounce_seconds,
                c.vip.apps.len(),
                c.vip.keywords.len(),
                c.games.include.len(),
                c.games.exclude.len(),
                c.games.extra_roots.len(),
                c.games.overrides.len()
            );
            Ok(())
        }
        Err(e) => Err(anyhow!("config is invalid: {e}")),
    }
}

fn cmd_roots(path: &Path) {
    let store = load_store(path);
    print_roots(&library::discover(&WindowsLibraryEnv, &store.config().games.extra_roots));
}

fn print_roots(roots: &GameRoots) {
    if roots.is_empty() {
        println!("No game library folders found. Add some under [games] extra_roots.");
    }
    for r in roots.roots() {
        let exists = if r.path.is_dir() { "" } else { "  (missing)" };
        println!("{:<6} {}{exists}", format!("{:?}", r.source), r.path.display());
    }
}

fn cmd_probe(path: &Path, delay: Duration) {
    let store = load_store(path);
    let c = store.config();
    let detector = Detector::new(
        ExeRules::new(&c.games.include, &c.games.exclude),
        library::discover(&WindowsLibraryEnv, &c.games.extra_roots),
    );
    if !delay.is_zero() {
        println!("Waiting {} s: switch to the window you want to test...", delay.as_secs());
        std::thread::sleep(delay);
    }
    print_eval(&detector.evaluate(&WindowsProbe));
}

fn print_eval(e: &Evaluation) {
    match &e.foreground {
        None => println!("foreground : (none)"),
        Some(f) => {
            println!(
                "foreground : pid {}  class {:?}{}",
                f.pid,
                f.class_name,
                if f.is_shell { "  [shell]" } else { "" }
            );
            println!("exe        : {}", f.exe_path.as_deref().unwrap_or("<unreadable: elevated or protected process>"));
            println!("covers mon.: {}", f.covers_monitor);
        }
    }
    println!("QUNS       : {:?}", e.notification_state);
    println!("signals    : {}", e.signals);
    match &e.game {
        Some(g) => println!("verdict    : GAME  {g}"),
        None => println!("verdict    : not a game"),
    }
}

fn cmd_access() -> Result<()> {
    match listener::package_family_name() {
        Some(pfn) => println!("package identity : YES ({pfn})"),
        None => println!(
            "package identity : NO  (register with packaging\\register-dev.ps1 for instant event-driven filtering)"
        ),
    }
    let status = listener::access_status()?;
    println!("notification access: {status:?}");
    if status == Access::Unspecified {
        println!("\n{}\n", listener::ACCESS_EXPLANATION);
        let after = listener::request_access()?;
        println!("notification access is now: {after:?}");
    } else if status == Access::Denied {
        println!(
            "Turn it on in Settings > Privacy & security > Notifications (\"Let apps access your notifications\")."
        );
    }
    Ok(())
}

/// `stnu.exe --startup [status|on|off]`: reports the result as an exit code.
fn startup_helper(arg: Option<&str>) -> ExitCode {
    let Ok(_sta) = Sta::init() else { return ExitCode::FAILURE };
    let result = match arg {
        None | Some("status") => Ok(startup::state()),
        Some("on") => startup::set(true),
        Some("off") => startup::set(false),
        Some(_) => return ExitCode::from(2),
    };
    result.map_or(ExitCode::FAILURE, |s| ExitCode::from(startup::exit_code(s)))
}

/// Runs `stnu.exe --startup <arg>` (next to this exe) and decodes its answer.
fn ask_tray_exe_startup(arg: &str) -> Result<Startup> {
    let exe = std::env::current_exe()?.with_file_name("stnu.exe");
    let status = std::process::Command::new(&exe)
        .args(["--startup", arg])
        .status()
        .with_context(|| format!("running {}", exe.display()))?;
    status
        .code()
        .and_then(startup::from_exit_code)
        .ok_or_else(|| anyhow!("stnu.exe could not {arg} the startup task (exit {status})"))
}

fn cmd_startup(set: Option<bool>) -> Result<()> {
    let describe = |s: Startup| match s {
        Startup::On => "ON (STNU starts when you sign in)",
        Startup::Off => "off",
        Startup::OffByUser => {
            "off, turned off by you in Settings > Apps > Startup (only you can turn it back on there)"
        }
        Startup::ByPolicy { on: true } => "ON (set by your organization)",
        Startup::ByPolicy { on: false } => "off (set by your organization)",
        Startup::Unavailable => "unavailable (needs package identity: run packaging\\register-dev.ps1)",
    };
    match set {
        None => println!("start with Windows: {}", describe(ask_tray_exe_startup("status")?)),
        Some(on) => {
            println!("start with Windows is now: {}", describe(ask_tray_exe_startup(if on { "on" } else { "off" })?));
        }
    }
    Ok(())
}

fn cmd_held() {
    let Some(path) = store::default_path().filter(|p| p.exists()) else {
        println!("No saved held notifications. (Saving is off unless persist_held = true.)");
        return;
    };
    let mut held = HeldStore::persistent(path.clone());
    held.purge(store::now_ms(), store::MAX_AGE);
    println!("{}", path.display());
    let text = summary::held_list_text(held.items(), &|ms| {
        chrono::DateTime::from_timestamp_millis(ms)
            .map_or_default(|t| t.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M").to_string())
    });
    print!("{}", text.replace("\r\n", "\n"));
}

// ---------------------------------------------------------------------------
// Console loop: detection, plus filtering when `filter` is Some(dry_run)
// ---------------------------------------------------------------------------

/// Checks access once at startup; asks if never asked. `false` = run without filtering.
fn ensure_access() -> bool {
    match listener::access_status() {
        Ok(Access::Allowed) => true,
        Ok(Access::Unspecified) => {
            println!("{}\n", listener::ACCESS_EXPLANATION);
            let ok = matches!(listener::request_access(), Ok(Access::Allowed));
            if !ok {
                tracing::warn!("notification access not granted; detection only (notifications behave normally)");
            }
            ok
        }
        Ok(Access::Denied) => {
            tracing::warn!(
                "notification access is denied: Settings > Privacy & security > Notifications. Detection only"
            );
            false
        }
        Err(e) => {
            tracing::warn!(error = %e, "notification listener unavailable; detection only");
            false
        }
    }
}

fn cmd_loop(path: std::path::PathBuf, opts: LoopOptions, filter: Option<bool>) -> Result<()> {
    let _ctrl = CtrlHandler::install()?;

    let filtering = filter.is_some() && ensure_access();
    let mut engine = Engine::new(
        path,
        EngineOptions { interval: opts.interval, verbose: opts.verbose, filtering, dry_run: filter.unwrap_or(false) },
    );
    let c = engine.config();
    tracing::info!(
        roots = engine.roots().len(),
        grace_s = c.general.grace_seconds,
        debounce_s = c.general.enter_debounce_seconds,
        filtering,
        identity = engine.has_identity(),
        vip_apps = c.vip.apps.len(),
        vip_keywords = c.vip.keywords.len(),
        "running. Ctrl+C to stop"
    );

    let start = Instant::now();
    while !STOP.load(Ordering::SeqCst) && opts.duration.is_none_or(|d| start.elapsed() < d) {
        let evs = engine.step();
        show_console(&engine, evs);
        apartment::pump_for(engine.wait_hint());
    }
    let evs = engine.shutdown();
    show_console(&engine, evs);

    let avg_us = if engine.ticks == 0 { 0 } else { engine.tick_cost.as_micros() / u128::from(engine.ticks) };
    println!(
        "\nran {:.0} s: {} detector ticks (avg {avg_us} us), {} session(s), {} notification(s) held",
        start.elapsed().as_secs_f64(),
        engine.ticks,
        engine.sessions,
        engine.total_held
    );
    Ok(())
}

fn show_console(engine: &Engine, evs: Vec<EngineEvent>) {
    let state = engine.status().state;
    for ev in evs {
        log_event(&ev, state);
        if let EngineEvent::SessionSummary(s) = &ev
            && s.filtered
        {
            print_session_summary(s);
        }
    }
}

fn print_session_summary(s: &SessionSummary) {
    let (headline, breakdown) = summary::summary_text(&s.game, s.played, &s.counts);
    println!("\n==================== SESSION SUMMARY ====================");
    println!("{headline}");
    if !breakdown.is_empty() {
        println!("{breakdown}");
    }
    println!(
        "let through: {}   errors: {}{}",
        s.stats.allowed,
        s.stats.errors,
        if s.dry_run { "   (dry run: nothing removed)" } else { "" }
    );
    if s.suspended {
        println!("note: filtering was suspended after repeated listener errors (notifications flowed normally)");
    }
    println!("=========================================================\n");
}
