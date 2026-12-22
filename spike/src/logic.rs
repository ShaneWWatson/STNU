// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Pure, Windows-free logic for the spike: argument parsing, time maths, the
//! "should hush remove this toast?" decision and latency statistics.
//!
//! Everything here is unit-tested on any platform, matching the spec rule that
//! logic is testable without Windows.

use std::time::Duration;

/// Windows `DateTime` / `FILETIME` ticks are 100-nanosecond units.
pub const TICKS_PER_MS: i64 = 10_000;

/// Converts a tick difference (100 ns units) to milliseconds, rounding toward zero.
#[must_use]
pub fn ticks_to_ms(ticks: i64) -> i64 {
    ticks / TICKS_PER_MS
}

/// The spike's subcommands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Print identity + current access status.
    Info,
    /// Call `RequestAccessAsync` (may show the consent prompt).
    Access,
    /// List current toasts.
    List { show_text: bool },
    /// Remove one toast by id.
    Remove { id: u32 },
    /// Observe new toasts via event + polling, without touching them.
    Watch(LoopOptions),
    /// Remove new matching toasts as soon as they are seen, and time it.
    Hush(LoopOptions, HushFilter),
    /// Print usage.
    Help,
}

/// Options shared by `watch` and `hush`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LoopOptions {
    /// How long to run before exiting on its own.
    pub duration: Duration,
    /// Poll interval for `GetNotificationsAsync`.
    pub poll: Duration,
    /// Print notification title/body (off by default for privacy).
    pub show_text: bool,
}

impl Default for LoopOptions {
    fn default() -> Self {
        Self { duration: Duration::from_secs(120), poll: Duration::from_millis(250), show_text: false }
    }
}

/// Which toasts `hush` is allowed to remove.
///
/// Defaults to the test-toast sender (Windows PowerShell) so the spike never
/// deletes real notifications unless the user explicitly passes `--any`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HushFilter {
    /// Remove toasts whose app display name or AUMID contains this text (case-insensitive).
    AppContains(String),
    /// Remove every new toast.
    Any,
}

impl Default for HushFilter {
    fn default() -> Self {
        Self::AppContains("PowerShell".to_owned())
    }
}

impl HushFilter {
    /// Returns true if a toast from this app should be removed.
    #[must_use]
    pub fn matches(&self, app_name: &str, aumid: &str) -> bool {
        match self {
            Self::Any => true,
            Self::AppContains(needle) => {
                let needle = needle.to_lowercase();
                app_name.to_lowercase().contains(&needle) || aumid.to_lowercase().contains(&needle)
            }
        }
    }
}

/// Bounds that stop a typo from creating a 0 ms busy loop or a week-long run.
const MIN_POLL_MS: u64 = 50;
const MAX_POLL_MS: u64 = 10_000;
const MAX_SECS: u64 = 3_600;

/// Parses command-line arguments (excluding the program name).
///
/// # Errors
/// Returns a human-readable message for unknown commands/flags or bad values.
pub fn parse_args<I, S>(args: I) -> Result<Command, String>
where
    I: IntoIterator<Item = S>,
    S: AsRef<str>,
{
    let args: Vec<String> = args.into_iter().map(|s| s.as_ref().to_owned()).collect();
    let Some((cmd, rest)) = args.split_first() else {
        return Ok(Command::Help);
    };

    match cmd.as_str() {
        "info" => no_extra(rest).map(|()| Command::Info),
        "access" => no_extra(rest).map(|()| Command::Access),
        "help" | "-h" | "--help" => Ok(Command::Help),
        "list" => {
            let mut show_text = false;
            for a in rest {
                match a.as_str() {
                    "--show-text" => show_text = true,
                    other => return Err(format!("unknown flag for list: {other}")),
                }
            }
            Ok(Command::List { show_text })
        }
        "remove" => match rest {
            [id] => id.parse::<u32>().map(|id| Command::Remove { id }).map_err(|_| format!("not a valid notification id: {id}")),
            _ => Err("usage: remove <id>".to_owned()),
        },
        "watch" => {
            let (opts, filter) = parse_loop(rest, false)?;
            debug_assert!(filter.is_none());
            Ok(Command::Watch(opts))
        }
        "hush" => {
            let (opts, filter) = parse_loop(rest, true)?;
            Ok(Command::Hush(opts, filter.unwrap_or_default()))
        }
        other => Err(format!("unknown command: {other} (try `help`)")),
    }
}

fn no_extra(rest: &[String]) -> Result<(), String> {
    match rest.first() {
        None => Ok(()),
        Some(extra) => Err(format!("unexpected argument: {extra}")),
    }
}

fn parse_loop(rest: &[String], allow_filter: bool) -> Result<(LoopOptions, Option<HushFilter>), String> {
    let mut opts = LoopOptions::default();
    let mut filter = None;
    let mut it = rest.iter();
    while let Some(flag) = it.next() {
        match flag.as_str() {
            "--secs" => {
                let v = parse_u64(it.next(), "--secs")?;
                if v == 0 || v > MAX_SECS {
                    return Err(format!("--secs must be 1..={MAX_SECS}"));
                }
                opts.duration = Duration::from_secs(v);
            }
            "--poll-ms" => {
                let v = parse_u64(it.next(), "--poll-ms")?;
                if !(MIN_POLL_MS..=MAX_POLL_MS).contains(&v) {
                    return Err(format!("--poll-ms must be {MIN_POLL_MS}..={MAX_POLL_MS}"));
                }
                opts.poll = Duration::from_millis(v);
            }
            "--show-text" => opts.show_text = true,
            "--app" if allow_filter => {
                let v = it.next().ok_or("--app needs a value")?;
                if v.trim().is_empty() {
                    return Err("--app value must not be empty".to_owned());
                }
                filter = Some(HushFilter::AppContains(v.clone()));
            }
            "--any" if allow_filter => filter = Some(HushFilter::Any),
            other => return Err(format!("unknown flag: {other}")),
        }
    }
    Ok((opts, filter))
}

fn parse_u64(v: Option<&String>, flag: &str) -> Result<u64, String> {
    let v = v.ok_or_else(|| format!("{flag} needs a value"))?;
    v.parse::<u64>().map_err(|_| format!("{flag}: not a number: {v}"))
}

/// Running min / max / mean of latency samples in milliseconds.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct LatencyStats {
    count: u64,
    sum: i64,
    min: Option<i64>,
    max: Option<i64>,
}

impl LatencyStats {
    /// Adds one sample.
    pub fn record(&mut self, ms: i64) {
        self.count += 1;
        self.sum += ms;
        self.min = Some(self.min.map_or(ms, |m| m.min(ms)));
        self.max = Some(self.max.map_or(ms, |m| m.max(ms)));
    }

    /// Number of samples.
    #[must_use]
    pub fn count(&self) -> u64 {
        self.count
    }

    /// One-line summary such as `n=3 min=12ms avg=40ms max=90ms`.
    #[must_use]
    pub fn summary(&self) -> String {
        match (self.min, self.max) {
            (Some(min), Some(max)) => {
                #[allow(clippy::cast_possible_wrap)] // count is tiny in practice
                let avg = self.sum / self.count as i64;
                format!("n={} min={min}ms avg={avg}ms max={max}ms", self.count)
            }
            _ => "n=0".to_owned(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ticks_convert_to_ms() {
        assert_eq!(ticks_to_ms(0), 0);
        assert_eq!(ticks_to_ms(10_000), 1);
        assert_eq!(ticks_to_ms(2_559_999), 255);
        assert_eq!(ticks_to_ms(-10_000), -1);
    }

    #[test]
    fn no_args_is_help() {
        assert_eq!(parse_args(Vec::<String>::new()), Ok(Command::Help));
    }

    #[test]
    fn parses_simple_commands() {
        assert_eq!(parse_args(["info"]), Ok(Command::Info));
        assert_eq!(parse_args(["access"]), Ok(Command::Access));
        assert_eq!(parse_args(["list"]), Ok(Command::List { show_text: false }));
        assert_eq!(parse_args(["list", "--show-text"]), Ok(Command::List { show_text: true }));
        assert_eq!(parse_args(["remove", "42"]), Ok(Command::Remove { id: 42 }));
    }

    #[test]
    fn rejects_bad_input() {
        assert!(parse_args(["nope"]).is_err());
        assert!(parse_args(["info", "x"]).is_err());
        assert!(parse_args(["remove"]).is_err());
        assert!(parse_args(["remove", "-1"]).is_err());
        assert!(parse_args(["watch", "--poll-ms", "0"]).is_err());
        assert!(parse_args(["watch", "--secs", "0"]).is_err());
        assert!(parse_args(["watch", "--secs"]).is_err());
        assert!(parse_args(["watch", "--any"]).is_err(), "--any is only for hush");
        assert!(parse_args(["hush", "--app", "  "]).is_err());
    }

    #[test]
    fn parses_loop_options() {
        let cmd = parse_args(["watch", "--secs", "30", "--poll-ms", "500", "--show-text"]).unwrap();
        assert_eq!(
            cmd,
            Command::Watch(LoopOptions { duration: Duration::from_secs(30), poll: Duration::from_millis(500), show_text: true })
        );
    }

    #[test]
    fn hush_defaults_to_powershell_filter() {
        assert_eq!(parse_args(["hush"]), Ok(Command::Hush(LoopOptions::default(), HushFilter::default())));
        assert_eq!(
            parse_args(["hush", "--any"]),
            Ok(Command::Hush(LoopOptions::default(), HushFilter::Any))
        );
    }

    #[test]
    fn filter_matching_is_case_insensitive() {
        let f = HushFilter::AppContains("powershell".into());
        assert!(f.matches("Windows PowerShell", ""));
        assert!(f.matches("", r"{1AC14E77-02E7-4E5D-B744-2EB1AE5198B7}\WindowsPowerShell\v1.0\powershell.exe"));
        assert!(!f.matches("Discord", "com.squirrel.Discord.Discord"));
        assert!(HushFilter::Any.matches("anything", "at all"));
    }

    #[test]
    fn latency_stats_summarise() {
        let mut s = LatencyStats::default();
        assert_eq!(s.summary(), "n=0");
        s.record(10);
        s.record(30);
        s.record(20);
        assert_eq!(s.count(), 3);
        assert_eq!(s.summary(), "n=3 min=10ms avg=20ms max=30ms");
    }
}
