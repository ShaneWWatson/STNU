// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! User-facing text: post-game summary (spec §8.1), tray status line (§8.2)
//! and the held list (§8.3). Pure, so it is unit-tested.

use std::fmt::Write as _;
use std::time::Duration;

use crate::filter::store::{HeldNotification, format_counts};

/// "1h 12m", "4m 10s", "45s".
#[must_use]
pub fn format_duration(d: Duration) -> String {
    let s = d.as_secs();
    let (h, m, sec) = (s / 3600, (s % 3600) / 60, s % 60);
    if h > 0 {
        format!("{h}h {m}m")
    } else if m > 0 {
        format!("{m}m {sec}s")
    } else {
        format!("{sec}s")
    }
}

/// Two lines: headline and per-app breakdown (empty when nothing was held).
#[must_use]
pub fn summary_text(game: &str, played: Duration, counts: &[(String, usize)]) -> (String, String) {
    let total: usize = counts.iter().map(|(_, n)| n).sum();
    let noun = if total == 1 { "notification" } else { "notifications" };
    let headline = format!("While you played {game} ({}): {total} {noun} held", format_duration(played));
    (headline, format_counts(counts))
}

/// Inputs for the status line.
#[derive(Debug, Clone, Default)]
pub struct StatusInfo<'a> {
    pub game: Option<&'a str>,
    pub held_this_session: usize,
    pub paused_for: Option<Duration>,
    pub warning: Option<&'a str>,
}

/// "Idle", "Gaming: Doom – 4 held", "Paused (52m left) – gaming: Doom", "Warning: ...".
#[must_use]
pub fn status_line(s: &StatusInfo<'_>) -> String {
    let core = match (s.game, s.paused_for) {
        (Some(g), None) => format!("Gaming: {g} – {} held", s.held_this_session),
        (Some(g), Some(p)) => format!("Paused ({} left) – gaming: {g}", format_minutes(p)),
        (None, Some(p)) => format!("Paused ({} left)", format_minutes(p)),
        (None, None) => "Idle".to_owned(),
    };
    match s.warning {
        Some(w) => format!("{core} – ⚠ {w}"),
        None => core,
    }
}

/// "52m", "1h 0m"; rounds up so a fresh 1-hour pause shows "1h 0m", not "59m".
#[must_use]
pub fn format_minutes(d: Duration) -> String {
    let mins = d.as_secs().div_ceil(60);
    if mins >= 60 { format!("{}h {}m", mins / 60, mins % 60) } else { format!("{mins}m") }
}

/// The held list, newest first, as plain text for the held-list window.
/// `fmt_time` turns Unix ms into a display time (injected for testability).
#[must_use]
pub fn held_list_text(items: &[HeldNotification], fmt_time: &dyn Fn(i64) -> String) -> String {
    if items.is_empty() {
        return "Nothing held right now.\r\n\r\nNotifications held during a game appear here (kept for 24 hours).".to_owned();
    }
    let mut out = format!("{} held notification(s), newest first:\r\n", items.len());
    for i in items.iter().rev() {
        let _ = write!(out, "\r\n{}   {}   (during {})\r\n", fmt_time(i.held_at_ms), i.app_name, i.game);
        if !i.title.is_empty() {
            let _ = write!(out, "    {}\r\n", i.title);
        }
        for line in i.body.lines() {
            let _ = write!(out, "    {line}\r\n");
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn status_lines() {
        assert_eq!(status_line(&StatusInfo::default()), "Idle");
        let g = StatusInfo { game: Some("Doom.exe"), held_this_session: 4, ..StatusInfo::default() };
        assert_eq!(status_line(&g), "Gaming: Doom.exe – 4 held");
        let p = StatusInfo { paused_for: Some(Duration::from_hours(1)), ..StatusInfo::default() };
        assert_eq!(status_line(&p), "Paused (1h 0m left)");
        let pg = StatusInfo { game: Some("Doom.exe"), paused_for: Some(Duration::from_secs(61)), ..StatusInfo::default() };
        assert_eq!(status_line(&pg), "Paused (2m left) – gaming: Doom.exe");
        let w = StatusInfo { warning: Some("notification access denied"), ..StatusInfo::default() };
        assert_eq!(status_line(&w), "Idle – ⚠ notification access denied");
    }

    #[test]
    fn held_list() {
        assert!(held_list_text(&[], &|_| String::new()).starts_with("Nothing held"));
        let items = vec![
            HeldNotification::from_texts("Discord", "", &["Alex".into(), "gg".into()], "Doom.exe", 1),
            HeldNotification::from_texts("Mail", "", &["Invoice".into()], "Doom.exe", 2),
        ];
        let t = held_list_text(&items, &|ms| format!("t{ms}"));
        let mail = t.find("Mail").unwrap();
        let discord = t.find("Discord").unwrap();
        assert!(mail < discord, "newest first");
        assert!(t.contains("t2   Mail   (during Doom.exe)\r\n    Invoice\r\n"));
        assert!(t.contains("    Alex\r\n    gg\r\n"));
    }

    #[test]
    fn durations() {
        assert_eq!(format_duration(Duration::from_secs(45)), "45s");
        assert_eq!(format_duration(Duration::from_secs(250)), "4m 10s");
        assert_eq!(format_duration(Duration::from_mins(72)), "1h 12m");
    }

    #[test]
    fn spec_example() {
        let counts = vec![("Discord".into(), 3), ("Outlook".into(), 2), ("Windows Update".into(), 1)];
        let (h, b) = summary_text("Doom", Duration::from_mins(72), &counts);
        assert_eq!(h, "While you played Doom (1h 12m): 6 notifications held");
        assert_eq!(b, "Discord (3) · Outlook (2) · Windows Update (1)");
        let (h, b) = summary_text("Doom", Duration::from_secs(60), &[("Mail".into(), 1)]);
        assert_eq!(h, "While you played Doom (1m 0s): 1 notification held");
        assert_eq!(b, "Mail (1)");
    }
}
