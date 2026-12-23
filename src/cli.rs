// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Command-line parsing (pure, unit-tested).

use std::path::PathBuf;
use std::time::Duration;

/// Usage text.
pub const USAGE: &str = "\
STNU (Shut the Notifications Up): console tools (stnu-cli.exe)
The tray app itself is stnu.exe.

USAGE:
    stnu-cli <COMMAND> [OPTIONS]

COMMANDS:
    tray     Run the tray app here, logging to this console (handy for testing).
               --open-held       also open the held-notifications window
    run      Detect games AND hold back non-VIP notifications while you play.
             Prints a summary when each game session ends. Ctrl+C to stop.
               --dry-run         decide but don't remove anything (shows what would be held)
    detect   Detection only: print every state change, never touch notifications.
             Options for run and detect:
               --secs N          stop after N seconds (default: run until Ctrl+C)
               --interval-ms N   detector tick interval, 100..=5000 (default 500)
               --verbose         also print every foreground change and its signals
    startup  Show whether STNU starts with Windows.
               --on | --off      turn it on or off
    access   Show notification access + package identity; asks for access if never asked.
    held     List notifications saved by persist_held = true (newest first).
    probe    Print what the detector sees right now, then exit.
               --delay N         wait N seconds first (time to switch to a game)
    roots    List the game library folders that were discovered.
    config   Show the config path and check it.
               --init            write the default config if none exists

GLOBAL OPTIONS:
    --config PATH    use this config file instead of %APPDATA%\\STNU\\config.toml
    -h, --help       show this help
";

/// Options shared by `run` and `detect`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LoopOptions {
    pub duration: Option<Duration>,
    pub interval: Duration,
    pub verbose: bool,
}

/// Parsed command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// The tray app (`stnu.exe` with no command, or `stnu-cli tray`).
    Tray {
        open_held: bool,
    },
    /// Detection + filtering (console).
    Run {
        opts: LoopOptions,
        dry_run: bool,
    },
    /// Detection only.
    Detect {
        opts: LoopOptions,
    },
    Access,
    /// Show or change "start with Windows" (`Some(true)` = on).
    Startup {
        set: Option<bool>,
    },
    Held,
    Probe {
        delay: Duration,
    },
    Roots,
    Config {
        init: bool,
    },
    Help,
}

/// Full parsed invocation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cli {
    pub command: Command,
    pub config_path: Option<PathBuf>,
}

/// Parses arguments (without the program name).
///
/// # Errors
/// A human-readable message for unknown commands/flags or bad values.
pub fn parse<I, S>(args: I) -> Result<Cli, String>
where
    I: IntoIterator<Item = S>,
    S: Into<String>,
{
    let mut args: Vec<String> = args.into_iter().map(Into::into).collect();

    let mut config_path = None;
    if let Some(i) = args.iter().position(|a| a == "--config") {
        if i + 1 >= args.len() {
            return Err("--config needs a path".into());
        }
        config_path = Some(PathBuf::from(args.remove(i + 1)));
        args.remove(i);
    }
    if args.iter().any(|a| a == "-h" || a == "--help") {
        return Ok(Cli { command: Command::Help, config_path });
    }

    let mut it = args.into_iter();
    let Some(cmd) = it.next() else {
        return Ok(Cli { command: Command::Tray { open_held: false }, config_path });
    };
    let rest: Vec<String> = it.collect();

    let command = match cmd.as_str() {
        "help" => Command::Help,
        "--open-held" => {
            no_extra(&rest, "--open-held")?;
            Command::Tray { open_held: true }
        }
        "tray" => {
            let mut open_held = false;
            for a in &rest {
                match a.as_str() {
                    "--open-held" => open_held = true,
                    other => return Err(format!("unknown option for tray: {other}")),
                }
            }
            Command::Tray { open_held }
        }
        "run" => {
            let (opts, dry_run) = loop_options(&rest, "run", true)?;
            Command::Run { opts, dry_run }
        }
        "detect" => Command::Detect { opts: loop_options(&rest, "detect", false)?.0 },
        "access" => {
            no_extra(&rest, "access")?;
            Command::Access
        }
        "startup" => match rest.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
            [] => Command::Startup { set: None },
            ["--on"] => Command::Startup { set: Some(true) },
            ["--off"] => Command::Startup { set: Some(false) },
            _ => return Err("startup takes --on or --off".into()),
        },
        "held" => {
            no_extra(&rest, "held")?;
            Command::Held
        }
        "probe" => {
            let mut delay = Duration::ZERO;
            let mut i = 0;
            while i < rest.len() {
                match rest[i].as_str() {
                    "--delay" => {
                        delay = Duration::from_secs(num(&rest, i, "--delay", 0, 600)?);
                        i += 1;
                    }
                    other => return Err(format!("unknown option for probe: {other}")),
                }
                i += 1;
            }
            Command::Probe { delay }
        }
        "roots" => {
            no_extra(&rest, "roots")?;
            Command::Roots
        }
        "config" => {
            let mut init = false;
            for a in &rest {
                match a.as_str() {
                    "--init" => init = true,
                    other => return Err(format!("unknown option for config: {other}")),
                }
            }
            Command::Config { init }
        }
        other => return Err(format!("unknown command: {other} (try --help)")),
    };
    Ok(Cli { command, config_path })
}

fn loop_options(rest: &[String], cmd: &str, allow_dry_run: bool) -> Result<(LoopOptions, bool), String> {
    let mut opts = LoopOptions { duration: None, interval: Duration::from_millis(500), verbose: false };
    let mut dry_run = false;
    let mut i = 0;
    while i < rest.len() {
        match rest[i].as_str() {
            "--secs" => {
                opts.duration = Some(Duration::from_secs(num(rest, i, "--secs", 1, 86_400)?));
                i += 1;
            }
            "--interval-ms" => {
                opts.interval = Duration::from_millis(num(rest, i, "--interval-ms", 100, 5_000)?);
                i += 1;
            }
            "--verbose" | "-v" => opts.verbose = true,
            "--dry-run" if allow_dry_run => dry_run = true,
            other => return Err(format!("unknown option for {cmd}: {other}")),
        }
        i += 1;
    }
    Ok((opts, dry_run))
}

fn num(args: &[String], i: usize, flag: &str, min: u64, max: u64) -> Result<u64, String> {
    let v = args.get(i + 1).ok_or_else(|| format!("{flag} needs a number"))?;
    let n: u64 = v.parse().map_err(|_| format!("{flag}: {v:?} is not a whole number"))?;
    if (min..=max).contains(&n) { Ok(n) } else { Err(format!("{flag} must be {min}..={max} (got {n})")) }
}

fn no_extra(rest: &[String], cmd: &str) -> Result<(), String> {
    rest.first().map_or(Ok(()), |a| Err(format!("unknown option for {cmd}: {a}")))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(args: &[&str]) -> Result<Cli, String> {
        parse(args.iter().copied())
    }

    const DEFAULT_OPTS: LoopOptions =
        LoopOptions { duration: None, interval: Duration::from_millis(500), verbose: false };

    #[test]
    fn defaults() {
        assert_eq!(p(&[]).unwrap().command, Command::Tray { open_held: false });
        assert_eq!(p(&["--open-held"]).unwrap().command, Command::Tray { open_held: true });
        assert_eq!(
            p(&["--open-held", "--config", r"C:\x\c.toml"]).unwrap(),
            Cli { command: Command::Tray { open_held: true }, config_path: Some(PathBuf::from(r"C:\x\c.toml")) }
        );
        assert_eq!(p(&["tray", "--open-held"]).unwrap().command, Command::Tray { open_held: true });
        assert_eq!(p(&["detect"]).unwrap().command, Command::Detect { opts: DEFAULT_OPTS });
        assert_eq!(p(&["run"]).unwrap().command, Command::Run { opts: DEFAULT_OPTS, dry_run: false });
        assert_eq!(p(&["probe"]).unwrap().command, Command::Probe { delay: Duration::ZERO });
        assert_eq!(p(&["access"]).unwrap().command, Command::Access);
        assert_eq!(p(&["held"]).unwrap().command, Command::Held);
        assert_eq!(p(&["startup"]).unwrap().command, Command::Startup { set: None });
        assert_eq!(p(&["startup", "--off"]).unwrap().command, Command::Startup { set: Some(false) });
    }

    #[test]
    fn options() {
        let c =
            p(&["run", "--secs", "60", "--interval-ms", "250", "-v", "--dry-run", "--config", r"C:\x\c.toml"]).unwrap();
        assert_eq!(
            c.command,
            Command::Run {
                opts: LoopOptions {
                    duration: Some(Duration::from_secs(60)),
                    interval: Duration::from_millis(250),
                    verbose: true
                },
                dry_run: true
            }
        );
        assert_eq!(c.config_path, Some(PathBuf::from(r"C:\x\c.toml")));
        assert_eq!(p(&["config", "--init"]).unwrap().command, Command::Config { init: true });
        assert_eq!(p(&["probe", "--delay", "5"]).unwrap().command, Command::Probe { delay: Duration::from_secs(5) });
        assert_eq!(p(&["detect", "--help"]).unwrap().command, Command::Help);
    }

    #[test]
    fn errors() {
        assert!(p(&["dance"]).is_err());
        assert!(p(&["detect", "--secs"]).is_err());
        assert!(p(&["detect", "--secs", "abc"]).is_err());
        assert!(p(&["detect", "--interval-ms", "10"]).is_err());
        assert!(p(&["detect", "--dry-run"]).is_err(), "dry-run only makes sense with run");
        assert!(p(&["roots", "--x"]).is_err());
        assert!(p(&["held", "x"]).is_err());
        assert!(p(&["tray", "--x"]).is_err());
        assert!(p(&["--open-held", "--x"]).is_err());
        assert!(p(&["startup", "--on", "--off"]).is_err());
        assert!(p(&["--config"]).is_err());
    }
}
