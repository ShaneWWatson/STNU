// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! # STNU Phase 0 spike
//!
//! A console tool that answers the spike's open questions:
//!
//! 1. Can a sparse-packaged Rust exe get `UserNotificationListener` access?
//! 2. Does the `NotificationChanged` event fire for it, or must we poll?
//! 3. How long after a toast appears can we see it and remove it (the "flash")?
//! 4. Does `RemoveNotification` also hide the on-screen banner?
//!
//! Run `stnu-spike help` for commands. The spike holds nothing in memory or on
//! disk: if it crashes or is killed, Windows notifications simply keep working
//! (fail open).

mod apartment;
mod listener;
mod logic;

use std::collections::HashSet;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow};
use windows::Foundation::TypedEventHandler;
use windows::UI::Notifications::Management::UserNotificationListener;
use windows::UI::Notifications::{UserNotificationChangedEventArgs, UserNotificationChangedKind};

use crate::listener::{Toast, now_ticks};
use crate::logic::{Command, HushFilter, LatencyStats, LoopOptions, ticks_to_ms};

const USAGE: &str = "\
stnu-spike - STNU Phase 0 notification-listener spike

USAGE:
  stnu-spike info                      Show package identity and listener access status
  stnu-spike access                    Request listener access (may show a consent prompt)
  stnu-spike list [--show-text]        List current toasts
  stnu-spike remove <id>               Remove one toast by id
  stnu-spike watch [opts]              Report new toasts (event + polling); touches nothing
  stnu-spike hush  [opts] [filter]     Remove NEW matching toasts as soon as they are seen

OPTIONS (watch / hush):
  --secs <n>        Run time in seconds (default 120, max 3600)
  --poll-ms <n>     Poll interval in ms (default 250, range 50-10000)
  --show-text       Print toast title/body (hidden by default for privacy)

FILTER (hush only; default --app PowerShell, i.e. only the test-toast script):
  --app <text>      Remove toasts whose app name or AUMID contains <text>
  --any             Remove every new toast (careful: they are gone, not held)

Toasts already present when watch/hush starts are never touched.
Send test toasts with: powershell -File packaging\\send-test-toast.ps1
";

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e:#}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<()> {
    let cmd = logic::parse_args(std::env::args().skip(1)).map_err(|e| anyhow!("{e}\n\n{USAGE}"))?;
    if cmd == Command::Help {
        print!("{USAGE}");
        return Ok(());
    }

    // All WinRT work happens on this one STA thread (required for RequestAccessAsync,
    // and lets NotificationChanged events arrive through our message pump).
    let _sta = apartment::Sta::init()?;

    match cmd {
        Command::Help => unreachable!("handled above"),
        Command::Info => cmd_info(),
        Command::Access => cmd_access(),
        Command::List { show_text } => cmd_list(show_text),
        Command::Remove { id } => cmd_remove(id),
        Command::Watch(opts) => run_loop(&opts, None),
        Command::Hush(opts, filter) => run_loop(&opts, Some(&filter)),
    }
}

fn cmd_info() -> Result<()> {
    match listener::package_family_name() {
        Ok(pfn) => println!("package identity : YES  ({pfn})"),
        Err(e) => println!("package identity : NO   ({e:#})"),
    }
    let l = listener::current()?;
    let status = listener::access_status(&l)?;
    println!("listener access  : {}", listener::describe_status(status));
    Ok(())
}

fn cmd_access() -> Result<()> {
    println!("This lets STNU hold back notifications while you play. Nothing leaves your PC.");
    println!("Requesting notification access... (answer the Windows prompt if one appears)");
    let l = listener::current()?;
    let before = listener::access_status(&l)?;
    let t0 = Instant::now();
    let after = listener::request_access(&l)?;
    println!(
        "access: {} -> {}  (RequestAccessAsync took {} ms)",
        listener::describe_status(before),
        listener::describe_status(after),
        t0.elapsed().as_millis()
    );
    Ok(())
}

fn cmd_list(show_text: bool) -> Result<()> {
    let l = listener::current()?;
    listener::ensure_allowed(&l)?;
    let toasts = listener::snapshot(&l)?;
    let now = now_ticks();
    println!("{} toast(s) in the notification center", toasts.len());
    for t in &toasts {
        print_toast("  ", t, now, show_text);
    }
    Ok(())
}

fn cmd_remove(id: u32) -> Result<()> {
    let l = listener::current()?;
    listener::ensure_allowed(&l)?;
    listener::remove(&l, id)?;
    let still_there = listener::snapshot(&l)?.iter().any(|t| t.id == id);
    if still_there {
        println!("RemoveNotification({id}) returned OK, but the toast is STILL listed");
    } else {
        println!("removed toast {id} (confirmed gone from GetNotificationsAsync)");
    }
    Ok(())
}

fn print_toast(prefix: &str, t: &Toast, now: i64, show_text: bool) {
    let age_ms = ticks_to_ms(now - t.created_ticks);
    let text = if show_text { format!(" | {}", t.texts.join(" / ")) } else { format!(" | {} text element(s)", t.texts.len()) };
    println!("{prefix}id={:<10} app={:?} aumid={:?} age={}ms{text}", t.id, t.app_name, t.aumid, age_ms);
}

/// What the event handler saw, in arrival order.
#[derive(Debug)]
struct EventRecord {
    id: u32,
    kind: UserNotificationChangedKind,
    at_ticks: i64,
}

/// Shared `watch` / `hush` loop.
///
/// Subscribes to `NotificationChanged` (and reports whether that works), then
/// polls `GetNotificationsAsync`. For each toast that was not present at start it
/// reports detection latency (creation -> seen). In hush mode it also removes
/// matching toasts and reports creation -> removed latency.
fn run_loop(opts: &LoopOptions, hush: Option<&HushFilter>) -> Result<()> {
    let l = listener::current()?;
    listener::ensure_allowed(&l)?;

    let baseline: HashSet<u32> = listener::snapshot(&l)?.into_iter().map(|t| t.id).collect();
    println!("baseline: {} existing toast(s) will be left alone", baseline.len());

    let events: Arc<Mutex<Vec<EventRecord>>> = Arc::default();
    let token = subscribe(&l, &events);

    match hush {
        Some(HushFilter::Any) => println!("mode: HUSH - removing EVERY new toast"),
        Some(HushFilter::AppContains(s)) => println!("mode: HUSH - removing new toasts whose app contains {s:?}"),
        None => println!("mode: WATCH - observing only"),
    }
    println!(
        "polling every {} ms for {} s. Send test toasts now (packaging\\send-test-toast.ps1). Ctrl+C to stop.\n",
        opts.poll.as_millis(),
        opts.duration.as_secs()
    );

    let mut seen: HashSet<u32> = baseline.clone();
    let mut stats = Stats::default();
    let started = Instant::now();
    let mut next_poll = Instant::now();

    while started.elapsed() < opts.duration {
        // Pump in short slices so events are handled within ~20 ms,
        // while the (expensive) full poll only runs every `opts.poll`.
        apartment::pump_for(Duration::from_millis(20));

        // 1. Event path: look the new toast up by id (cheap) and act at once.
        let drained: Vec<EventRecord> = events.lock().map_or_default(|mut v| v.drain(..).collect());
        for ev in drained {
            if ev.kind != UserNotificationChangedKind::Added || seen.contains(&ev.id) {
                continue;
            }
            match listener::get(&l, ev.id) {
                Ok(Some(t)) => {
                    seen.insert(t.id);
                    stats.event_latency.record(ticks_to_ms(ev.at_ticks - t.created_ticks));
                    handle_new(&l, &t, "event", opts, hush, &mut stats);
                }
                Ok(None) => {} // already gone; nothing to do
                Err(e) => eprintln!("warn: event lookup of id {} failed: {e:#}", ev.id),
            }
        }

        // 2. Poll path: safety net for anything the event missed (or when events fail).
        if Instant::now() < next_poll {
            continue;
        }
        next_poll = Instant::now() + opts.poll;
        let poll_started = Instant::now();
        let (present, fresh) = match listener::snapshot_new(&l, &seen) {
            Ok(r) => r,
            Err(e) => {
                stats.poll_errors += 1;
                eprintln!("warn: poll failed ({}): {e:#}", stats.poll_errors);
                continue;
            }
        };
        #[allow(clippy::cast_possible_truncation)] // a poll never takes 292 million years
        stats.poll_cost.record(poll_started.elapsed().as_millis() as i64);
        // Forget ids that left the center so the set does not grow forever.
        seen.retain(|id| present.contains(id));

        for t in &fresh {
            seen.insert(t.id);
            handle_new(&l, t, "poll", opts, hush, &mut stats);
        }
    }

    if let Some(tok) = token
        && let Err(e) = l.RemoveNotificationChanged(tok) {
            eprintln!("warn: could not unsubscribe NotificationChanged: {e}");
        }

    println!("\n===== SUMMARY =====");
    println!("event subscription : {}", if token.is_some() { "succeeded" } else { "FAILED" });
    println!("first seen by event: {}  (event latency {})", stats.seen_by_event.summary(), stats.event_latency.summary());
    println!("first seen by poll : {}", stats.seen_by_poll.summary());
    if hush.is_some() {
        println!("created -> removed : {}", stats.remove_latency.summary());
    }
    println!("poll call duration : {}", stats.poll_cost.summary());
    println!("poll errors        : {}", stats.poll_errors);
    if stats.seen_by_event.count() + stats.seen_by_poll.count() == 0 {
        println!("(no new toasts arrived - send some with packaging\\send-test-toast.ps1 while this runs)");
    }
    Ok(())
}

/// Measurements collected by [`run_loop`].
#[derive(Default)]
struct Stats {
    /// Creation -> handled, for toasts first found through the event path.
    seen_by_event: LatencyStats,
    /// Creation -> handled, for toasts first found by polling.
    seen_by_poll: LatencyStats,
    /// Creation -> event callback ran.
    event_latency: LatencyStats,
    /// Creation -> `RemoveNotification` returned (hush only).
    remove_latency: LatencyStats,
    /// Duration of each `GetNotificationsAsync` poll.
    poll_cost: LatencyStats,
    poll_errors: u32,
}

/// Reports a newly found toast and, in hush mode, removes it if it matches.
fn handle_new(
    l: &UserNotificationListener,
    t: &Toast,
    source: &str,
    opts: &LoopOptions,
    hush: Option<&HushFilter>,
    stats: &mut Stats,
) {
    let now = now_ticks();
    let seen_ms = ticks_to_ms(now - t.created_ticks);
    if source == "event" {
        stats.seen_by_event.record(seen_ms);
    } else {
        stats.seen_by_poll.record(seen_ms);
    }
    print!("[{}] NEW   ", listener::local_clock());
    print_toast("", t, now, opts.show_text);
    println!("           found via {source} {seen_ms} ms after creation");

    let Some(filter) = hush else { return };
    if !filter.matches(&t.app_name, &t.aumid) {
        println!("           (left alone: app does not match filter)");
        return;
    }
    match listener::remove(l, t.id) {
        Ok(()) => {
            let ms = ticks_to_ms(now_ticks() - t.created_ticks);
            stats.remove_latency.record(ms);
            println!("           REMOVED {ms} ms after creation  <-- did the banner vanish just now?");
        }
        Err(e) => println!("           remove FAILED: {e:#}"),
    }
}

/// Tries to subscribe to `NotificationChanged`; returns the token on success.
fn subscribe(l: &UserNotificationListener, events: &Arc<Mutex<Vec<EventRecord>>>) -> Option<i64> {
    let sink = Arc::clone(events);
    let handler = TypedEventHandler::<UserNotificationListener, UserNotificationChangedEventArgs>::new(move |_sender, args| {
        let at_ticks = now_ticks();
        if let Some(args) = args.as_ref() {
            let rec = EventRecord { id: args.UserNotificationId()?, kind: args.ChangeKind()?, at_ticks };
            if let Ok(mut v) = sink.lock() {
                v.push(rec);
            }
        }
        Ok(())
    });
    match l.NotificationChanged(&handler) {
        Ok(token) => {
            println!("NotificationChanged subscription: OK");
            Some(token)
        }
        Err(e) => {
            println!("NotificationChanged subscription: FAILED ({e}, HRESULT {:#010X}) - falling back to polling only", e.code().0);
            None
        }
    }
}
