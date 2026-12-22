# STNU explained like you're in high school

*"Shut the Notifications Up". A plain-English walkthrough covering Phases 0–4 and v0.3.0.*

## The big idea

You're playing a game and Windows keeps popping up little boxes in the corner
("Discord: hey!", "Outlook: meeting in 5 min"). Those boxes are called **toasts**,
because they pop up like bread from a toaster. STNU's job is to notice you're
gaming, quietly hide the toasts that aren't important, and afterward tell you
what you missed.

Before building any of that, we have to answer one scary question:

> **Is Windows even going to let our program read and delete other apps' notifications?**

If the answer is no, the whole project doesn't work. So Phase 0 is a
**spike**: a small, throwaway program built only to answer that question,
the way you'd poke a frozen lake with a stick before walking on it.

## Why this is tricky: "package identity"

Windows has a feature called the **User Notification Listener**. It's the
official, documented way for an app to read the notification center. But
Windows only lets *trusted, identified* apps use it, because reading everyone's
notifications is sensitive (they can contain private messages).

Store apps get an ID badge automatically. A plain `.exe` that you build
yourself doesn't. To give our exe a badge without turning it into a full Store
app, we use a trick Microsoft supports called a **sparse package**:

1. We write a small **ID card** file (`spike/packaging/AppxManifest.xml`). It says:
   "My name is `ShadowHawkX.STNU.Spike`, I'm published by `CN=STNU Dev`, and I'd
   like permission to read notifications (`userNotificationListener`)."
2. We **sign** the ID card with a certificate, which works like a wax seal
   proving who made it. For testing we make our own seal (a *self-signed
   certificate*) and tell *your* Windows account to trust it.
3. We **register** the ID card and point it at the folder where our `.exe` lives.
4. Inside the `.exe` we embed a matching note (`stnu-spike.exe.manifest`) that
   says "I'm the program that ID card is talking about." Windows checks that the
   names match exactly. If even one letter differs, there's no badge.

Now when the exe starts, Windows sees the badge and lets it ask for notification
access.

## What the spike program does

`stnu-spike.exe` is a command-line tool. You type a command and it reports back:

| Command | What it does |
|---|---|
| `info` | "Do I have my ID badge? Do I have permission yet?" |
| `access` | Asks Windows for permission (Windows may pop up a yes/no prompt) |
| `list` | Lists every toast currently in the notification center |
| `remove <id>` | Deletes one toast by its number |
| `watch` | Waits and reports each *new* toast, and how fast we noticed it |
| `hush` | Like watch, but deletes new test toasts right away and times how fast. If the doorbell works, it acts the moment it rings and polls only as a backup (pick a slow backup, like `--poll-ms 5000`) |

`send-test-toast.ps1` is a helper that makes Windows PowerShell send a toast, so
we have something safe to practice on. By default, `hush` only deletes toasts
from PowerShell, so it can never eat your real messages by accident.

## The four questions the spike answers

1. **Can we get access at all?** (`info` and `access`)
2. **Does Windows *tell* us when a toast arrives?** There's an "event" called
   `NotificationChanged`, which is like a doorbell. It's known to be unreliable
   for non-Store apps. `watch` tries to subscribe to it and reports whether the
   doorbell ever rings.
3. **If not, how fast can we notice by checking?** Checking over and over is
   called **polling**, like opening the front door every quarter-second to see
   if someone's there. `watch` measures the delay between "toast created" and
   "we saw it".
4. **When we delete a toast, does the pop-up on screen disappear too, or only
   the copy in the notification center?** No API can report this, so a human has
   to watch the screen while `hush` runs.

## What we actually found (first run, December 21, 2026)

- **Access: yes.** On this PC, Windows let the program read and delete
  notifications even *without* the ID badge, because the system-wide
  "Let apps access your notifications" switch is on. We're keeping the ID badge
  plan anyway, because older Windows versions may be stricter.
- **The doorbell only works if you wear the badge.** Without the ID badge,
  subscribing to `NotificationChanged` fails with error `0x80070490`
  ("Element not found"). *With* the badge registered, it rings within about 4
  thousandths of a second of a toast appearing.
- **Speed.** Polling only: noticed after ~0.85 s, deleted at ~1.0 s.
  Doorbell + badge: deleted at ~0.45 s. Each "ask Windows something" call takes
  about 0.2 s on this PC, and that's most of the remaining delay.
- **A surprise about trust.** Microsoft's docs say trusting our homemade seal
  for just your user account is enough. It wasn't: Windows wanted it trusted for
  the whole computer, which takes one admin (UAC) click. The scripts now do that.
- **A lesson about speed.** The first version re-read *every* toast (165 of
  them!) on every check, which made detection take 3 to 5 seconds. The fix:
  every toast has an ID number, so we only look at the ID of toasts we already
  know about and only read the details of brand-new ones (`snapshot_new` in
  `listener.rs`). Like a teacher taking attendance who only reads the whole
  file on new students.
- **Still unknown:** whether deleting the toast also makes the pop-up on
  screen disappear. A human has to watch for that.

The full numbers are in `NOTES.md`.

## How the code is organized (`spike/src/`)

- **`main.rs`**: the "front desk". Reads your command and runs the matching function.
  The `watch`/`hush` loop lives here: take a "baseline" list of toasts that
  already exist (we never touch those), then every 250 ms ask "anything new?",
  print timing, and in hush mode delete it.
- **`listener.rs`**: the "translator". Windows hands back complicated COM/WinRT
  objects. This file turns each one into a simple `Toast` struct (id, app name,
  app ID, creation time, text) so the rest of the code stays simple.
- **`apartment.rs`**: the "traffic cop". Windows' asking-for-permission
  function must run on a special kind of thread called a *single-threaded
  apartment* (STA). On that kind of thread you can't just sit and wait for an
  answer, or everything freezes (a **deadlock**). So while we wait, we keep
  processing Windows "messages", the same way a window keeps redrawing. That's
  what `pump_for` and `wait` do.
- **`logic.rs`**: the "brain" with no Windows code at all: reading your
  command-line flags, converting time units, deciding whether `hush` should delete
  a toast, and computing min/avg/max timings. Because it has no Windows code,
  it's covered by **unit tests** (small automatic checks) that run with
  `cargo test`.
- **`dev-env.ps1`** (repo root): Rust and the Microsoft C++ tools are installed on
  drive D:, where Rust can't find the linker on its own. Running
  `. D:\STNU\dev-env.ps1` (with the leading dot) tells this PowerShell window
  where everything is before you build (pass `-VcVars` / `-RustRoot` if yours
  live elsewhere).
- **`build.rs`**: runs *before* compiling. It tells the Microsoft linker
  (the tool that glues compiled code into an `.exe`) to staple the identity
  note (`stnu-spike.exe.manifest`) inside the exe.

## Time units, quickly

Windows measures time in **ticks** of 100 nanoseconds (10,000 ticks = 1
millisecond), counted from January 1, 1601. Each toast has a `CreationTime` in
ticks, and we read "now" in ticks with `GetSystemTimePreciseAsFileTime`.
Subtract, divide by 10,000, and you get "milliseconds after the toast was
created". That number is the **flash time**: how long a toast might be visible
before we remove it.

## Safety rules we followed

- **Only documented Windows APIs.** No hacking other programs, no secret
  switches.
- **Fail open.** The spike stores nothing. If it crashes or you close it,
  notifications work exactly like normal.
- **Privacy.** Toast text is hidden unless you add `--show-text`. Nothing is
  sent anywhere.
- **Never touch old toasts.** Only toasts that arrive *after* the program starts
  are candidates.

## Languages, versions and libraries used

| Thing | Version | Why |
|---|---|---|
| Rust | 1.100.1 (stable), **2024 edition** | The language. The edition is like a "dialect year" that sets which syntax rules apply. |
| Target | `x86_64-pc-windows-msvc` | 64-bit Windows, using Microsoft's C++ linker (needed to embed the manifest) |
| `windows` crate | 0.101.0 | Microsoft's official Rust bindings for Win32 and WinRT. We turn on only the "features" (API groups) we need, which keeps builds smaller and faster. |
| `anyhow` crate | 1.0.105 | Easy error handling: `?` passes errors up, and `.context("...")` adds a human explanation |
| Windows SDK | 10.0.26100 | Provides `makeappx.exe` (packs the ID card) and `signtool.exe` (applies the seal) |

Both crates use the MIT OR Apache-2.0 licenses, which let their code be used
inside STNU (a GPLv3 program) as long as their license notices are kept.

### Rust features worth knowing in this code

- **`Result<T>` and `?`**: a function returns either a value or an error. The
  `?` means "if this failed, stop and hand the error to whoever called me."
- **`match`**: like a super-powered `switch` statement. Rust forces you to
  handle every case, so you can't forget one.
- **`unsafe { ... }`**: calling raw Windows C functions is something the Rust
  compiler can't check for you, so you have to mark it. We keep those blocks
  tiny and add a `// SAFETY:` comment explaining why each one is fine.
- **RAII / `Drop`**: `Sta` sets up the thread when created and automatically
  cleans up when it goes out of scope, like a library book that returns itself.
- **`Arc<Mutex<...>>`**: the event "doorbell" may ring on a different thread,
  so the list of events is wrapped so two threads can share it without
  clobbering each other.

---

# Phase 1: How STNU figures out "you're gaming"

Phase 0 proved we *can* delete notifications. Phase 1 answers the other half:
**when should we?** This is the main crate in `src/` (originally `stnu.exe`; now
built as `stnu.exe`, `stnu-cli.exe`, and `stnu-setup.exe`). In Phase 1 it only
*printed* its decisions without touching notifications.

## The clues (we call them "signals")

Like a detective, STNU never trusts one clue alone unless it's a strong one.

| Clue | Strength | Plain English |
|---|---|---|
| **A** include list | strong | You told STNU "this exe is a game." |
| **B** game library | strong | The program lives inside a Steam/GOG/Epic/Xbox game folder. |
| **C** D3D full screen | strong | Windows itself says "a game owns the whole screen" (exclusive full screen). |
| **D** covers the monitor | weak | The window is as big as the whole screen (borderless full screen). |
| **E** busy | weak | Windows says "something full screen is running." |
| **X** exclude list | **veto** | You (or our defaults) said "never a game": Chrome, VLC, Zoom, PowerPoint... |

**Rule:** one strong clue, *or* both weak clues, means "gaming", unless the
veto says no. So full-screen YouTube in Chrome has D+E, but X vetoes it.

## Finding your game folders

`library.rs` reads where launchers install games:
- **Steam:** the registry says where Steam is. Steam's `libraryfolders.vdf`
  lists every library (you have `C:\...\Steam` and `D:\SteamLibrary`). VDF is
  Valve's own text format, like JSON with no colons or commas, so we wrote a
  tiny parser for it: a *tokenizer* chops the text into words and braces, then a
  *recursive parser* builds the nested blocks.
- **GOG:** the registry lists each game's folder.
- **Epic:** one small JSON file per game, with an `InstallLocation`.
- **Xbox / Game Pass:** `C:\XboxGames`, `D:\XboxGames`, etc.

A broken file just gets skipped with a log line. It never crashes the app.
We also refuse a whole drive (`C:\`) as a "game folder", which would make
*everything* look like a game.

**Folder matching gotcha:** `D:\Games\Doom\doom.exe` is inside `D:\Games`, but
`D:\GamesX\evil.exe` is *not*, even though the text starts the same. We check
that the next character is a `\`.

## The state machine (the "mood" STNU is in)

```
   IDLE ──game in focus──▶ ENTERING ──3 s later, still there──▶ GAMING
     ▲                        │ focus left early                  │  ▲
     │                        ▼                                   │  │ back within 15 s
     └────────────────────── IDLE                    lost focus ──▼  │
     ◀─────────── 15 s passed / game closed ─────────────────── GRACE
```

- **ENTERING (debounce):** a game must stay in front for 3 seconds. That stops a
  launcher splash screen from flipping STNU on and off.
- **GRACE:** alt-tabbing to answer Discord shouldn't end your session. You get 15
  seconds to come back.
- **Game closed:** ends the session immediately, no waiting.
- **Watchdogs (the "never get stuck" rule):** if the computer slept (a big gap
  between checks), or a session somehow lasted 12 hours, STNU drops back to
  IDLE and starts fresh. In Phase 2 that means notifications flow again (*fail
  open*).

The state machine is **pure**: it doesn't ask Windows for the time. Instead,
whoever calls it passes in "now". That's why the tests can pretend 10 minutes
passed in a microsecond. `state.rs` has 11 of those time-travel tests.

## Settings file

`%APPDATA%\STNU\config.toml` (`stnu-cli config --init` creates it). TOML is a
simple settings format: `grace_seconds = 15`. STNU:
- fills in a default for anything you leave out,
- reports typos (`grace_secs` is an error, not silently ignored),
- re-reads the file every 2 seconds while running, and
- **keeps the last good settings** if you save a broken file.

## Talking to Windows (and keeping that code fenced off)

Rule 5 of the spec says Windows calls live behind a "trait", which is Rust's
word for a *job description*. `SystemProbe` says "you must be able to tell me
the foreground window, the notification state and whether a process is alive."
`WindowsProbe` does that job for real. The tests use pretend versions. The
Windows functions we call are all documented:
`GetForegroundWindow`, `GetWindowThreadProcessId`, `OpenProcess`
(with the weakest "may I just read your name?" permission),
`QueryFullProcessImageNameW`, `GetWindowRect`, `GetMonitorInfoW`,
`SHQueryUserNotificationState`, `RegGetValueW`.

Games with anti-cheat often run "elevated", so we're not allowed to read their
exe path. Then STNU falls back on clues C, D and E, and logs the game as `pid 1234`.

## Phase 1 libraries (all MIT and/or Apache-2.0, OK for commercial use)

| Crate | Version | What it does here |
|---|---|---|
| `serde` | 1.0.230 | Turns the TOML text into Rust structs automatically (`#[derive(Deserialize)]`) |
| `toml` | 1.2.3 | The TOML reader |
| `serde_json` | 1.0.157 | Reads Epic's JSON manifests |
| `thiserror` | 2.0.21 | Makes neat error types (`ConfigError`) with readable messages |
| `tracing` + `tracing-subscriber` | 0.1.45 / 0.3.24 | Timestamped log lines (`STNU_LOG=debug` for more) |
| `chrono` | 0.4.46 | Local clock for those timestamps |

New Rust ideas in Phase 1:
- **`enum` with data:** `State::Grace { game, started, left }` means each state
  carries exactly the facts it needs, and nothing else.
- **`#[derive(...)]`:** asks the compiler to write boring code for you (comparing,
  copying, reading from TOML).
- **`let ... else` and `if let ... &&` chains** (2024 edition): concise "if this
  matches, use it, otherwise bail" checks.
- **`#[cfg(windows)]`:** "only compile this on Windows", so the logic and its
  tests stay portable.

---

# Phase 2: Holding notifications back while you play

Phase 1 knew *when* you were gaming. Phase 2 does something about it. Run
`stnu-cli run`, start a game, and STNU quietly catches notifications, keeps a copy,
and tells you what you missed when you stop.

## The bouncer analogy

Think of STNU as a bouncer at a door during your game:
- When the **session starts**, the bouncer arrives, writes down everyone
  *already inside* (the existing notifications) and leaves them alone.
- For each **new arrival**, the bouncer checks the guest list (the *policy*):
  1. Is it STNU itself? Let it in.
  2. Is the app on your **VIP apps** list ("Phone Link")? Let it in.
  3. Does the message mention a **VIP keyword** (like your partner's name)? Let it in.
  4. Does this particular game have its own rule? For example, Skyrim may allow Discord.
  5. Otherwise use the default: **hold**.
- **Held** means: copy the app name, title and text into STNU's notebook (the
  *store*), then remove the notification from Windows. Removing it also makes
  the pop-up disappear (we checked that in Phase 0).
- When the **session ends**, the bouncer leaves. Nothing is checked anymore,
  and you get a summary: "While you played Doom (1h 12m): 6 notifications held.
  Discord (3) · Outlook (2) · Windows Update (1)".

## How it hears about new notifications

With the "ID badge" (package identity, set up by `packaging\register-dev.ps1`),
Windows rings a doorbell (the `NotificationChanged` event) the moment a
notification arrives. STNU asks for that one notification by its number, decides,
and removes it, about **0.45 seconds** after it appeared. Every 5 seconds it
also does a quick headcount in case it missed a doorbell. Without the badge
there's no doorbell, so STNU does a headcount every half second instead.

STNU only listens **during a game**. While idle it doesn't watch notifications at all.

## Never making things worse ("fail open")

If something goes wrong, STNU gets out of the way rather than eating your notifications:
- No permission to read notifications → it only does detection and logs a warning.
- Windows keeps giving errors → after 5 in a row, it stops filtering for that session.
- If it can't remove a notification, it does *not* pretend it held it.
- When the game ends (or the watchdog fires), filtering stops immediately.

## Privacy

Notification text never leaves your PC and never goes in the log. The log only
says things like "held a notification from Discord". The notebook lives in
memory, or in `%LOCALAPPDATA%\STNU\held.json` only if you turn on
`persist_held`. Anything older than 24 hours is thrown away.

## How the code is tested without real notifications

The filter loop talks to a **trait** called `NotificationSource` (a job
description: list notifications, get one, remove one, report doorbell rings).
The real version (`listener.rs`) talks to Windows. The tests use a fake
notification center that lives in a list in memory, so they can check
"existing ones untouched", "VIP let through", "a missed doorbell is caught by the
headcount" and "5 errors means stop" in a fraction of a second.

## New pieces in Phase 2

| File | Job |
|---|---|
| `filter/policy.rs` | The guest list rules (pure logic, table-tested) |
| `filter/store.rs` | The notebook: save, count per app, purge after 24 h, safe file writes |
| `filter/mod.rs` | The bouncer loop (`FilterSession`) |
| `filter/listener.rs` | Talks to Windows' `UserNotificationListener` |
| `apartment.rs` | Keeps the Windows Runtime happy on our thread (copied from the spike) |
| `summary.rs` | Builds the "While you played..." text |
| `packaging/` | The ID badge for `stnu.exe` |

**Safe file writing:** STNU writes `held.json.tmp` first, then renames it over
`held.json`. A rename is all-or-nothing, so a crash mid-save can't leave a
half-written file.

No new libraries were needed: Phase 2 uses the same crates as Phase 1, plus
more "features" (API groups) of the `windows` crate: `UI_Notifications`,
`UI_Notifications_Management`, `Foundation`, `ApplicationModel` and `Win32_System_WinRT`.

# Phase 3: The tray icon, the summary and the held list

Up to Phase 2, STNU was a program you ran in a black console window. Phase 3
turns it into a normal Windows "tray app": a little icon next to the clock that
quietly does its job and shows you what it's up to.

## One engine, two faces

All the real work (spotting games, the state machine, holding notifications)
used to live inside one long loop in `app.rs`. We moved it into `engine.rs` as
an `Engine` with a `step()` method: "do whatever is due right now, and tell me
what happened". It hands back a list of `EngineEvent`s, like "session started"
or "held a notification from Discord".

Now there are two "faces" that drive the same engine:

- the **console** (`stnu-cli run`) prints each event as a line of text;
- the **tray app** (`stnu`, no arguments) changes the icon, updates the menu and
  posts toasts.

Think of the engine as a car's engine and the two faces as two different
dashboards. Same motor, different dials.

## The tray icon, from scratch

Windows lets a program put an icon in the notification area with one function,
`Shell_NotifyIconW`. You give it a small picture, a tooltip, and a hidden window
that should get a message when someone clicks the icon. That hidden window never
appears on screen; it is just a mailbox for messages.

We don't ship any image files. `tray/art.rs` draws each icon pixel by pixel: it
works out for every pixel whether it's inside a circle (with a soft edge so it
doesn't look jagged), colours it grey, blue or amber, and draws a white mark on
top (a hole, pause bars, or "!"). Because this is plain maths, it's unit-tested:
the corners must be see-through, the middle must be solid, and the colours must
differ. `tray/icons.rs` then hands those pixels to Windows to make real icons.

| Icon | Meaning |
|------|---------|
| grey ring | idle, nothing happening |
| solid blue | a game is running and notifications are being held |
| grey with two bars | you paused filtering |
| amber "!" | something needs fixing (no notification access, broken config file) |

## The menu

Clicking the icon shows a popup menu (`TrackPopupMenuEx`). The top line is the
status, for example `Gaming: Doom.exe – 4 held`. The rest are actions: pause for
an hour, add or exclude the app you were just using, view what's been held,
open the settings file, rescan your game folders, quit.

A popup menu is "modal": while it is open, our program is stuck waiting for you
to pick something. That matters, because the state machine has a safety rule
that says "if I haven't been checked for 30 seconds, something is wrong, end the
session". So the menu closes itself after 20 seconds, well before that rule
would kick in.

"Add the current app" is trickier than it sounds: the moment you click the tray
icon, the *taskbar* becomes the foreground window, not your game. So the engine
remembers the last real app that was in front (ignoring the taskbar and STNU
itself) and offers that one.

## Editing your settings without wrecking them

When you click "Add Doom.exe to games", STNU edits `config.toml` for you. A naive
approach would read the file, change it, and write it back out, but that throws
away your comments and blank lines. Instead we use the `toml_edit` library, which
understands the file's layout and changes only the one list. Afterwards STNU
checks that the edited file is still valid before saving it. The running app
then notices the file changed (it checks every 2 seconds) and reloads it, the
same way it does when you edit it by hand.

## The summary toast

When a game ends and something was held, STNU posts its own notification:
"While you played Doom (1h 12m): 6 notifications held / Discord (3) · Outlook (2)",
with **View** and **Dismiss** buttons. A toast is described in a small piece of
XML (a structured text format). `notify.rs` builds that XML, and carefully
"escapes" any text that goes into it: if a game were called `Tom & Jerry`, the
`&` has to be written as `&amp;` or the XML would be broken. Tests check this.

The toast comes from STNU's own identity (the one we set up in Phase 0). That is
also why our own filter never holds it: the policy always lets STNU's own app ID
through.

If you set `summary = "repost"` in the config, STNU instead re-posts the held
notifications themselves (up to 10, then one "…and N more"). With
`summary = "none"` it stays silent.

## The held list window

"View held notifications" opens a plain Windows window with a read-only text box
and a "Clear all" button. It's built with the classic `CreateWindowExW` calls:
a parent window, an `EDIT` control for the text, a `BUTTON` control. The text
itself is made by a pure function (`summary::held_list_text`) so it's tested
without any windows: newest first, time, app, which game, title and body.

## Pause for 1 hour

`pause.rs` is a tiny timer: "paused until 3:45 pm". When you pause, the engine
immediately stops filtering and unsubscribes from notifications (so if anything
went wrong, notifications just behave normally: fail open). When the hour is up,
or you click Resume, filtering starts again but takes a fresh "baseline", so any
notification that arrived during the pause is left alone forever.

## Only one STNU at a time

STNU creates a named "mutex" (a Windows object that only one program can own,
like a single bathroom key). If you start STNU again while it's running, the new
copy sees the key is taken, sends the running copy a message saying "show the
held list", and exits.

## New pieces in Phase 3

| File | What it does |
|------|--------------|
| `engine.rs` | the shared engine: detector + state machine + filter + config reloads |
| `pause.rs` | the 1-hour pause timer |
| `config_edit.rs` | comment-preserving edits to `config.toml` |
| `notify.rs` | STNU's own toasts (summary, repost) and safe XML building |
| `tray/mod.rs` | the tray app loop and what each menu item does |
| `tray/shell.rs` | hidden window, tray icon, popup menu, message queue |
| `tray/held_window.rs` | the held-list window |
| `tray/art.rs`, `tray/icons.rs` | drawing the icons |

## Phase 3 libraries and language features

- Still **Rust 1.100.1, edition 2024**.
- New library: **`toml_edit` 0.25.22** (MIT OR Apache-2.0, fine for commercial use)
  for layout-preserving config edits.
- New `windows` 0.101 features: `Data_Xml_Dom` (toast XML), `Win32_Security`
  (the mutex), `Win32_System_LibraryLoader`, `Win32_UI_HiDpi` (sizing the held
  window for your screen's scaling).
- `extern "system" fn`: a Rust function Windows can call directly (our window
  procedures, which receive clicks and other messages).
- `static Mutex<Vec<UiCommand>>`: a thread-safe queue. Window procedures and toast
  click handlers drop commands in; the main loop takes them out. This keeps all
  real work on one thread.
- `#[cfg(windows)]`: code that only compiles on Windows, so the pure parts (icon
  drawing, text, config edits) can be tested anywhere.

# Phase 4: Making it a real, installable app

## Two programs instead of one

Windows decides, when a program starts, whether it gets a black console window.
That choice is baked into the .exe (its "subsystem"). A tray app should never
flash a console, but the test commands (`run`, `probe`, ...) need one to print to.
So STNU is now **two programs built from the same code**:

- `stnu.exe`: the tray app, marked as a "GUI" program, so no console ever.
- `stnu-cli.exe`: the console tools.

All the real code moved into a **library** (`src/lib.rs`); each program is just a
few lines that call into it. Like two remote controls for the same TV.

Both programs need package identity (so Windows lets them read notifications),
so the identity package now lists two "applications", and each exe carries a
small manifest saying which one it is.

## Starting with Windows

Packaged apps declare a **startup task** in their package manifest: "this
program may start when the user signs in", switched off by default. STNU flips
it with the documented `StartupTask` API. Windows keeps the final say: if *you*
turn STNU off in Settings > Apps > Startup, no app is allowed to switch itself
back on, so STNU opens that settings page for you instead.

A surprise: a startup task belongs to one specific application in the package
(the tray app). The console tool can't even see it. So `stnu-cli startup` quietly
runs `stnu.exe --startup on` and reads the answer from its **exit code** (the
number every program hands back when it finishes): 10 means "on", 11 "off", and
so on.

## The first run

The first time STNU starts, it explains itself (including the privacy promise),
then lets Windows ask for notification permission, creates a settings file, and
asks whether to start with Windows. It writes `state.json` so this only happens
once. If that file is lost or broken, the worst case is seeing the welcome again.

## Log files that clean up after themselves

The tray app has no console, so it writes its log to files, one per day
(`stnu.2026-12-21.log`), and keeps only the newest 7. That's "log rotation". The
`tracing-appender` library does the rotating and writes on a background thread,
so logging never slows the app down. If STNU ever crashes, a "panic hook" writes
the crash message into the log first.

## Building a signed package

`packaging\build-package.ps1` does the whole release in one go:

1. builds `stnu.exe` (and then `stnu-setup.exe` with the signed payload embedded);
2. **signs** them: a digital signature proves who made the file and that nobody
   changed it afterwards;
3. builds and signs the tiny identity package;
4. packs all of that into one setup program (see the next section) and prints a
   SHA-256 "fingerprint" of it so downloads can be checked.

(Before version 0.3.0 this made a zip with PowerShell install scripts.)

For now it signs with a home-made test certificate, which is why the installer
asks once for admin permission to trust it. A public release would use a
certificate bought from a certificate authority, which Windows already trusts.

## Phase 4 libraries and tools

- Still **Rust 1.100.1, edition 2024**.
- New library: **`tracing-appender` 0.2.6** (MIT, fine for commercial use).
- `#![windows_subsystem = "windows"]`: the one line that makes `stnu.exe` a GUI
  program.
- Cargo `[lib]` + two `[[bin]]` targets: one library, two executables.
- Windows SDK tools: `makeappx.exe` (builds the package) and `signtool.exe`
  (signs files), driven from PowerShell scripts.

## Update: held notifications now come back by default

After Phase 4 the default `summary` setting changed to `"repost"`. When your game
ends, STNU posts the notifications it held back again, so you see them as
pop-ups (up to 10, then one "…and N more"). They come from STNU rather than from
the original app, because Windows doesn't let one app re-show another app's
notification. Set `summary = "toast"` for a single summary instead, or
`"none"` for silence.

## Version 0.3.0: one file you double-click

You asked for STNU to be "just an icon for an exe". Now a release is a single
file, `STNU-Setup-0.3.0.exe`. Double-click it, say Yes, and STNU is installed,
with its own icon on the desktop and in the Start menu, and an entry in
Settings > Apps to remove it. No PowerShell anywhere.

### The icon, drawn by code

The tray icons were already drawn by code (`tray/art.rs`: for every pixel, "am I
inside the circle? inside the white mark?"). A new kind, `IconKind::App`, draws a
blue disc with a white "no" sign. To put it *inside* the exe, Windows expects an
icon "resource": a small block of data with a fixed layout that the linker glues
into the file. `build.rs` (the script Cargo runs before compiling) borrows
`art.rs`, draws the icon at six sizes from 16 to 256 pixels, writes them in that
layout byte by byte (a `.res` file), and tells the linker to include it. Explorer
then picks the size it needs.

### A tiny PNG writer

The package also wants logo pictures in PNG format. Instead of adding an image
library, `png.rs` writes PNGs itself in about 120 lines. A PNG is: an 8-byte
signature, a header chunk (width, height, colour type), a data chunk, and an end
chunk. Each chunk ends with a CRC-32 checksum. The picture data has to be wrapped
in "zlib" format, which normally means compressing it, but zlib also allows
"stored" blocks that aren't compressed at all. So the files are a bit bigger
(90 KB for the largest logo) but the code is tiny and easy to check. Tests
compare the checksums with known correct values.

### The setup program carries everything inside it

`stnu-setup.exe` is a third small program. When `build-package.ps1` builds it,
it first builds and signs the real `stnu.exe`, then hands that file, the identity
package and the certificate to the compiler. Rust's `include_bytes!` copies a
file's bytes straight into the program, so the setup exe literally contains
them. When you double-click it, the setup:

1. asks "Install STNU?";
2. the first time only, asks Windows (one administrator prompt) to trust STNU's
   home-made certificate. It does that by starting a second copy of itself
   "as administrator" that does exactly one thing: add the certificate built
   into it, nothing a caller could swap;
3. politely closes a running STNU (it sends the tray window a "close" message,
   just like clicking X);
4. writes `stnu.exe`, a copy of itself named `uninstall.exe`, and the logos
   into `%LOCALAPPDATA%\Programs\STNU` (your own folder: no admin needed);
5. tells Windows about the identity package using `PackageManager`, the official
   programming interface behind the `Add-AppxPackage` PowerShell command;
6. makes the shortcuts (`IShellLinkW` is the Windows object that *is* a
   shortcut) and the Settings > Apps entry (a few values in the registry);
7. starts the installed STNU.

### Why setup is a separate program (a lesson from testing)

The first version was cleverer: `stnu.exe` itself would notice "I have no
package identity, so I'm not installed yet" and install itself. Testing showed
two things the documentation doesn't say:

- On this Windows build, *every* copy of `stnu.exe` gets the identity as soon as
  the package is registered, no matter which folder it's in. So "no identity"
  never happened, and the downloaded file just ran as STNU.
- Windows refuses to update a package while a program using its identity is
  running ("apps need to be closed"), and when the package is removed it shuts
  those programs down. The installer *was* such a program, so it was refusing
  and then stopping itself.

The fix is the classic one: the setup is a different program whose manifest
(the label inside an exe that tells Windows about it) does *not* mention the
package. It never has the identity, so it can install, update and remove the
package safely. Its manifest also says "run as the normal user", because
Windows would otherwise ask for admin rights just because the file name contains
"setup".

### Uninstalling

Settings > Apps (or "Uninstall STNU…" in the tray menu) runs `uninstall.exe`.
A running program can't delete the folder it's running from, so it copies itself
to your temp folder and runs that copy. The copy asks if you're sure, asks
separately whether to delete your settings and logs (No keeps them for later),
removes the shortcuts, the Settings entry, the program folder and the package,
and finally starts a hidden command that waits two seconds and deletes the temp
copy, once it has exited.

### 0.3.0 libraries and tools

- Still **Rust 1.100.1, edition 2024**. No new libraries.
- More parts of the `windows` crate (0.101, MIT/Apache-2.0):
  `Management_Deployment` (PackageManager), `Win32_Security_Cryptography`
  (certificate store), `Win32_System_Com` (shortcuts).
- `include_bytes!` and `cfg(...)` switches: the setup only contains the payload
  when `build-package.ps1` provides one; a normal `cargo build` makes a setup
  that just says "developer build, nothing to install".
## The license: GPLv3

STNU's code is now released under the **GNU General Public License, version 3**
(the full legal text is in `LICENSE`). In plain terms:

- **Anyone may use, study, change and share STNU**, for free or for money.
- **If they share it, they must share the source too**, including their own
  changes, under the same GPLv3 license. That's called "copyleft": the code
  stays open no matter how many hands it passes through. You can't take STNU,
  close it up and sell it as your own secret product.
- **No warranty**: it's provided "as is".

You (Shane Watson) still own the copyright. The license is permission you give
everyone else; it doesn't give your ownership away. As the owner you could
still release a future version under different terms.

We chose `GPL-3.0-only` rather than "GPL-3.0-or-later". "Only" means people
get exactly the version 3 terms; "or later" would also let them pick any
future GPL version the Free Software Foundation writes. "Only" keeps that
choice in your hands.

**How it's marked in the code:**

- `LICENSE` holds the official text, copied unchanged from gnu.org.
- `Cargo.toml` says `license = "GPL-3.0-only"`. That's an **SPDX identifier**,
  a standard short name for a license that tools can read automatically.
- Every `.rs` and `.ps1` file starts with two comment lines: the SPDX
  identifier and the copyright notice. That way a file copied out of the
  project on its own still says whose it is and under what terms.

**Can we use the libraries?** A GPL program can only include code whose license
allows it. Every crate STNU uses is under MIT, Apache-2.0, Unlicense or
Unicode-3.0. All of these are "permissive" licenses that say "do what you like,
just keep our notice", so they're fine inside a GPLv3 program.
`THIRD-PARTY-NOTICES.md` lists them.
