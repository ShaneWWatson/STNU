# STNU running notes

Decisions, surprises, and places where the spec turned out wrong. Newest phase first.

---

## Phase 0: spike (2026-12-21)

### Verdict: **GO** (closed 2026-12-21)

The risky part works: a Rust exe with sparse-package identity can list other
apps' toasts, gets the `NotificationChanged` event within ~4 ms, and removes a
toast about **0.45 s** after it's created. Without identity it still works, but only by
polling (~1.0 s). Removing the toast also removes the on-screen banner (user
visual check).

### Test machine

| | |
|---|---|
| OS | Windows 11 Pro, build **10.0.28000** (newer than the spec's 22H2/23H2 baseline) |
| Rust | 1.100.1 stable, edition 2024, `x86_64-pc-windows-msvc` |
| Crates | `windows` 0.101.0, `anyhow` 1.0.105 |
| MSVC | Build Tools 14.44.35207 (in `D:\VS\BuildTools`) |
| Windows SDK | 10.0.26100 (makeappx / signtool / mt) |
| Inbox size during tests | ~161–165 toasts already in the notification center |

### Results

| Question | Result | Evidence |
|---|---|---|
| Can a Rust exe get listener access? | **Yes, even without package identity** on this build | `info` → identity NO (0x80073D54), access **Allowed**; `list` returned all 161 toasts with app name, AUMID, time, text |
| `RequestAccessAsync` behaviour | Returned `Allowed → Allowed` in 7 ms, no prompt | Global privacy switch `ConsentStore\userNotificationListener = Allow`; no separate `NonPackaged` entry |
| Does `RemoveNotification` work? | **Yes.** Toasts disappear from `GetNotificationsAsync` | 9/9 test toasts removed, 0 failures |
| Does `NotificationChanged` fire? (spec Q2) | **Only with package identity.** Unpackaged: subscribe fails `0x80070490` Element not found. **Sparse-packaged: subscribes OK, `Added` fires 3–7 ms after creation**, `Removed` fires after our removal | Packaged runs: event latency n=14, 3–7 ms |
| Polling detection latency (unpackaged) | **~0.85 s** after creation (805–878 ms, n=4, 250 ms poll) | Wall clock: sent 09:40:16.558 → seen 09:40:17.382 |
| Creation → removed, polling | **~1.0 s** (990–1059 ms, n=4) | `RemoveNotification` itself ≈180 ms |
| Creation → removed, **event-driven** (packaged, poll as 5 s safety net) | **~0.45 s** (410–603 ms, n=5) | Event at ~4 ms, `GetNotification(id)` ≈200 ms, `RemoveNotification` ≈190 ms |
| Sparse package registration | **Works**, but needed the dev cert in `LocalMachine\TrustedPeople` | Per-user `CurrentUser\TrustedPeople` (which the docs say is enough) → `0x800B0109` |
| Cost of one poll | **~440 ms** per `GetNotificationsAsync` (416–479 ms, n=42) with ~165 toasts in the center | Dominates latency; see surprise 3 |
| Does removal hide the on-screen banner? (spec Q1) | **Yes** (user visual check, packaged, event-driven ~0.45 s) | User confirmation after watching the test |

### Surprises / spec corrections

1. **Spec §7.2 is too strong.** "Package identity is required" was not true on
   build 28000: listing and removal work unpackaged, gated only by the global
   "Let apps access your notifications" privacy switch. **Don't rely on this.**
   It may differ on 22H2/23H2/24H2, and Microsoft documents the listener for
   apps with the capability. **Decision:** keep the sparse package as the
   supported path. Treat unpackaged access as a lucky fallback, and detect both
   at startup (`Package::Current()` + `GetAccessStatus()`).
2. **The event works, but only with package identity.** Unpackaged,
   `NotificationChanged` → `0x80070490`. Sparse-packaged, it subscribes and fires
   within ~4 ms. **Decision for Phase 2:** event-driven filtering (look the toast
   up by id with `GetNotification`, then remove it), plus a slow safety-net poll
   (every ~5 s) while GAMING. Fall back to fast polling only if subscription fails
   (for example, when running unpackaged). A fast poll *hurts* event handling: events
   queue up behind the ~500 ms `GetNotificationsAsync` call (measured 260–590 ms
   handling delay with a 250 ms poll versus ~220–400 ms with a 5 s poll).
3. **Re-reading every toast on each poll is very slow.** The first version
   converted all ~165 toasts (app info + text = several cross-process calls each)
   on every poll. Detection took **3.3–5.4 s** even with a 250 ms poll interval.
   Reading only `Id()` for known toasts and full details for new ones
   (`listener::snapshot_new`) cut it to **~0.85 s**. **Design rule for Phase 2:**
   the filter loop must diff by id and only read details for unseen ids.
4. **Poll cost scales with inbox size.** About 440 ms per call with ~165 toasts.
   A user with an empty notification center will see much faster polls. A
   cluttered one will be slower. The 250–500 ms poll interval in the spec is
   effectively a floor of about 0.5 s per cycle on this machine. Idle cost while
   GAMING ≈ one `GetNotificationsAsync` every ~0.7 s; measure CPU in Phase 2.
5. **windows-rs 0.101 API differences** vs older examples: `HSTRING` has no
   `Display` (use `.to_string_lossy()`), `DateTime.UniversalTime` is now
   `universal_time`, event handler args are `Ref<'_, T>`.
6. **Toolchain:** the Build Tools instance installed to `D:\VS\BuildTools` isn't
   listed by `vswhere.exe`, so Rust can't auto-detect `link.exe`. Workaround:
   dot-source `D:\STNU\dev-env.ps1`, which imports `vcvars64.bat` into the session.
7. **STA + blocking waits:** all WinRT async calls go through a message-pumping
   `apartment::wait` instead of `.get()`, so an STA thread never deadlocks.
   Keep this pattern in the tray app (whose UI thread is an STA anyway).
8. Some toasts report `AppInfo` failure (`app="<unknown>"`, empty AUMID). The
   policy (spec §7.4) needs a rule for unknown senders. Suggest treating them
   as non-VIP (hold) but logging the count.
9. **Spec §7.2 / docs correction on signing:** Microsoft's sparse-package doc says
   importing the dev cert into `Cert:\CurrentUser\TrustedPeople` is enough.
   On build 28000 `Add-AppxPackage` still failed with `0x800B0109` until the cert
   was also in `Cert:\LocalMachine\TrustedPeople` (needs admin, one UAC prompt).
   `register-dev.ps1` now does both. `unregister-dev.ps1 -RemoveCert` removes both.
   The unsigned-package alternative (`-AllowUnsigned` + OID publisher) also needs
   admin for packages with executable content, so it isn't easier.
10. **Per-call cost is ~200 ms.** Each cross-process listener call
    (`GetNotification`, `RemoveNotification`) cost ~185–200 ms on this machine.
    That sets the ~0.45 s floor for event-driven removal. Possible Phase 2
    tweak: read only `AppInfo` to decide (allow/hold) and fetch the text only for
    held toasts, saving one or two calls.

### Still open (needed to fully close Phase 0)

- [x] **Banner check (spec Q1 / Q3):** user ran the packaged `hush` test and
  reported "looks good", recorded as: the on-screen banner disappears when the
  toast is removed (~0.45 s flash). Re-check on other Windows builds.
  Original instructions: run `hush` + `send-test-toast.ps1` and
  watch the bottom-right corner. Does the pop-up banner vanish about 0.5 s in, or
  stay its full ~5 s while only the Action Center copy goes?
- [x] **Packaged run (done 09:45):** registered `ShadowHawkX.STNU.Spike_5wz3qmt9vkgtj`.
  Identity YES, access Allowed, event works, event-driven removal ~0.45 s.
- [ ] Spec Q4 (Store vs sparse for public release): still a Phase 4 decision.
  A sparse package needs a real code-signing cert for distribution.

### Decisions made

- Spike lives in `spike/` as its own crate so it can be thrown away. The real
  app will start fresh at the repo root in Phase 1 (spec layout).
- Identity names: package `ShadowHawkX.STNU.Spike`, publisher `CN=STNU Dev`
  (dev only), application id `STNUSpike`.
- Manifest embedding uses MSVC linker flags from `build.rs` (`/MANIFEST:EMBED
  /MANIFESTINPUT:`), so no extra crate is needed.
- `hush` only removes toasts from Windows PowerShell (the test sender) unless
  `--any` is passed, so testing can never eat real notifications.
- Toast text is hidden in output unless `--show-text` (privacy rule §7.5).

---

## Phase 1: Detection (built 2026-12-21)

**Status: built; superseded by Phase 2 below (real-game test still useful).** Console only (`stnu.exe`); no
notifications are touched. Code is in `src/` (the spike in `spike/` is untouched).

### What exists
- **Signals (spec §5.1):** A include list, B game library, C QUNS D3D full screen,
  D window covers its monitor, E QUNS busy, X exclude list (veto). Verdict = any
  strong signal (A/B/C), or D+E together, unless X.
- **Library discovery (spec §5.2):** Steam (`SteamPath` + `libraryfolders.vdf`,
  current and legacy formats), GOG (registry), Epic (`.item` manifests), Xbox
  (`<drive>:\XboxGames`), user `extra_roots`. Drive roots are refused as game
  folders. Malformed files are logged and skipped, never fatal. Rescanned every 10 min.
- **State machine (spec §6):** IDLE → ENTERING (debounce) → GAMING ⇄ GRACE → IDLE.
  Process exit ends a session at once. Switching straight to another game keeps
  the session. **Watchdogs:** a >30 s gap between ticks (sleep/resume) ends the
  session; no session lasts more than 12 h without re-detection.
- **Config (spec §10):** `%APPDATA%\STNU\config.toml`. Every field defaults,
  unknown keys are errors (typos get reported), out-of-range values are errors.
  Hot reload every 2 s; an invalid edit is rejected and the last good config stays.
  A missing file means defaults.
- **Commands:** `detect`, `probe`, `roots`, `config [--init]`.

### Results so far (this PC)
| Check | Result |
|---|---|
| Unit tests | **45 pass** (config 9, VDF/Epic/roots 9, scoring 8, state 11, CLI 3, rules 3, QUNS mapping 1, monitor-cover geometry 1) |
| `clippy -W pedantic` | clean |
| Library discovery | 4 roots: Steam `C:\Program Files (x86)\Steam`, Steam `D:\SteamLibrary`, `C:\XboxGames`, `D:\XboxGames`. No GOG/Epic installed |
| Live run (include rule on claude.exe as a stand-in game) | ENTERING at t=0, **SESSION STARTED at exactly 2.0 s** (debounce 2), clean end on stop |
| Tick cost | **~0.37 ms** per 500 ms tick (foreground + QUNS + rules), i.e. negligible CPU |
| Real game, full screen / borderless / alt-tab / quit | **not yet**: needs you (see below) |

### Decisions and spec notes
1. **Sessions follow the process id**, not the exe name. Relaunching a game is a
   new session (it goes through the debounce again).
2. **Unreadable process (elevated/anti-cheat):** the exe path is unknown, so only
   C/D/E apply (no include/library/veto). An elevated full-screen game still
   counts via D+E or C. Logged as `pid N`.
3. **Process liveness "unknown" counts as alive**: grace and the 12 h watchdog
   still end it, so nothing can get stuck.
4. **Shell windows** (desktop, taskbar, `Progman`/`WorkerW`) are never games,
   even if QUNS says D3D full screen.
5. The default exclude list (browsers, video players, Teams/Zoom, PowerPoint,
   RDP, shell hosts) is written into the config so you can see and edit it.
   Writing your own `exclude = [...]` **replaces** the defaults.
6. Per-monitor-v2 DPI awareness is embedded (`app.manifest`) so window and
   monitor rectangles are in the same physical pixels on scaled displays.
7. Overrides (`[[games.override]]`) are parsed and validated now but only used
   in Phase 2 (they choose the notification policy).

### How to test Phase 1 (needs you)
1. `.\target\release\stnu.exe detect --verbose` in a terminal.
2. Launch a Steam game. Expect `game in focus` then `SESSION STARTED` 3 s later.
3. Alt-tab out for under 15 s and back: `lost focus; grace timer started`, then
   `back in focus; session continues`.
4. Alt-tab out for over 15 s: `SESSION ENDED ... (grace period expired)`.
5. Quit the game: `SESSION ENDED ... (game process exited)` right away.
6. Watch a full-screen YouTube video in Chrome: no session (X veto).
7. Optional: a non-Steam game windowed: no session until you add it to `include`.
If something is misdetected, `stnu probe --delay 5` shows which signals fired.

---

## Phase 2: Filtering (built 2026-12-21)

**Status: built and verified with test toasts; awaiting your real-game test.**
Exit criteria (spec §9): non-VIP toasts held during a game ✅, VIP toasts pass ✅,
filtering stops on exit ✅ (all with test toasts; see below).

### What exists
- `stnu run`: detection + filtering. `stnu detect` stays detection-only.
  Also `run --dry-run`, `access`, `held`.
- **Policy (spec §7.4, `filter/policy.rs`):** own app → VIP apps (AUMID or display
  name, case-insensitive, exact) → VIP keywords (substring of title + body) →
  per-game override (`allow_apps`, then its mode) → default mode.
- **Filter loop (spec §7.3, `filter/mod.rs`):** created on SessionStarted,
  dropped on SessionEnded, so the listener is **idle while IDLE** (no polling, no
  subscription). Baseline ids at start: existing toasts are never touched.
  Event-first via `GetNotification(id)`, 5 s safety-net poll. Without identity,
  500 ms polling. Holding continues during GRACE (still the same session).
- **Store (spec §7.5, `filter/store.rs`):** memory; with `persist_held = true` also
  `%LOCALAPPDATA%\STNU\held.json` (temp file + rename; a corrupt file is moved to
  `held.json.bad`). 24 h purge. A toast is stored only **after** a successful
  removal.
- **Fail open:** access denied/unavailable → detection only, warning logged.
  Baseline failure → that session is unfiltered. 5 consecutive listener errors →
  filtering suspended for the rest of the session.
- **Privacy:** logs contain app names, decisions and counts only. Never
  notification text, and never which VIP keyword matched.
- **Identity for stnu.exe:** `packaging/` (sparse package `ShadowHawkX.STNU`,
  app id `STNU`), `<msix>` element in `app.manifest`. Registered on this PC as
  `ShadowHawkX.STNU_5wz3qmt9vkgtj`, external location `D:\STNU\target\release`.
  The spike package is still registered too (harmless; remove with the spike's
  `unregister-dev.ps1`).

### Results (this PC, packaged, test toasts from Windows PowerShell)
| Check | Result |
|---|---|
| Unit tests | **63 pass** (+18: policy 5, filter loop 7, store 4, summary 2; CLI tests updated) |
| `clippy -W pedantic` | clean |
| Identity / access | YES / Allowed; `NotificationChanged` subscribed (event-driven mode) |
| Baseline | 159–160 existing toasts left alone |
| Non-VIP toast during session | **held**, sent→removed **~0.42–0.47 s** |
| Toast containing VIP keyword "Sam" | **let through** |
| `persist_held` + `stnu held` | both held toasts listed with title/body/game |
| Session ended (grace expired after live config edit), then a new toast | **not touched** ✅ |
| Filter start delay | ~0.5 s after SessionStarted (reading the 160-toast baseline) |
| Detector tick cost with filtering | ~0.65 ms avg |

### Decisions and notes
1. **Hold during GRACE.** GRACE is part of the session (spec §6), so a toast that
   arrives while you alt-tab for a moment is still held. If you'd rather see
   toasts while tabbed out, that's a one-line change: filter only in GAMING.
2. **Unknown senders** (`AppInfo` unreadable, `<unknown>`) fall through to the
   default mode, so they're held under `hold_all` (NOTES Phase 0 item 8).
3. **VIP app matching is exact** (case-insensitive) on the display name or AUMID,
   per spec. "Discord" matches "Discord" but not "Discord PTB".
4. **Summary is console-only** in Phase 2; the toast, tray icon, held-list window
   and pause-for-1-hour are Phase 3. `general.summary` is parsed but not yet used.
5. Held toasts are removed from the Action Center too (that's how removal
   works), so the held copy in STNU is the only copy. Without `persist_held`,
   a crash loses them; that's the spec's default trade-off.

### How to test Phase 2 (needs you)
1. Add a VIP to `%APPDATA%\STNU\config.toml` (`stnu config --init` first), e.g.
   `apps = ["Phone Link"]` or a keyword like a person's name.
2. `.\target\release\stnu.exe run --verbose`, then start a game.
3. While playing, get a non-VIP notification (or run
   `powershell -File D:\STNU\spike\packaging\send-test-toast.ps1 -Title "test"`
   from another window): it should flash for under half a second at most and vanish.
4. A VIP notification should stay.
5. Quit the game: a SESSION SUMMARY lists what was held. Notifications after
   that behave normally.

## Phase 3: Tray app (built 2026-12-21)

`stnu.exe` with no arguments (or `stnu tray`) is now the tray app. The console
commands still work and share the same engine.

### What exists

- `engine.rs`: the Phase 2 loop moved out of `app.rs` into an `Engine` with
  `step()` / `wait_hint()` / `pause_for()` / `resume()` / `shutdown()`. It returns
  `EngineEvent`s; the console prints them, the tray shows them.
- Tray icon (`Shell_NotifyIconW`, `NOTIFYICON_VERSION_4`) on a hidden window.
  Four icons drawn in code (`tray/art.rs`, no image files): grey = idle,
  accent blue = gaming, grey with bars = paused, amber "!" = needs attention.
  Tooltip = the status line. The icon is re-added if Explorer restarts
  (`TaskbarCreated`).
- Menu (left or right click): status line (`Idle` / `Gaming: Doom.exe – 4 held` /
  `Paused (52m left)` / `… – ⚠ problem`), a **Fix** entry when there's a problem,
  Pause for 1 hour / Resume, Add "<app>" to games, Never treat "<app>" as a game,
  View held notifications (n), Open config file, Rescan game libraries,
  Start with Windows (greyed out, Phase 4), Quit.
- Summary toast from STNU's own AUMID (`<PFN>!STNU`) with [View] [Dismiss];
  clicking the toast or View opens the held list. `summary = "repost"` re-posts
  up to 10 held notifications, then one "…and N more". `summary = "none"` posts
  nothing. Without package identity the summary falls back to a tray balloon.
- Held-list window: native window, read-only text box, newest first
  (time, app, game, title, body), "Clear all" button. Updates live while open.
- Pause for 1 hour: stops the active filter at once (unsubscribes: fail open).
  On resume (manual or after the hour) filtering restarts with a fresh baseline,
  so toasts that arrived during the pause are never touched later.
- Single instance: a named mutex. Starting a second copy asks the running one to
  open the held list, then exits.
- Bad config: the last good config stays in use (as before), the icon turns
  amber, a balloon says so once, and the menu offers "Fix: … open it".

### Results (this PC, packaged, test toasts from Windows PowerShell)

- 80 unit tests pass; clippy pedantic clean; release build OK.
- Tray started, found 4 library roots, identity yes, filtering on.
- Session (include `claude.exe`, debounce 1 s, grace 3 s): "Raid invite" held,
  "Sam: dinner at 7?" let through (VIP keyword), "Weekly newsletter" held.
- Session ended → summary toast posted **~10 ms** later (spec: within 20 s).
  Checked in Windows' notification history for `ShadowHawkX.STNU_…!STNU`:
  "While you played claude.exe (19s): 2 notifications held / Windows PowerShell 5.1 (2)"
  with View and Dismiss buttons.
- Second instance → "already running", and the first one opened the held list
  with both items, newest first.
- Invalid TOML written while running → "config change rejected; keeping the
  previous settings" (icon goes amber).
- Quit (WM_CLOSE to the tray window, same path as the menu) → icon removed,
  "STNU tray stopped sessions=1 held=2", process exited.
- Not yet tested by hand (needs your eyes and mouse): the icon colours, the menu
  itself, Pause/Resume, Add/Exclude current app, clicking View on the toast.

### Decisions and notes

- **Raw Win32 instead of a tray crate.** `Shell_NotifyIconW`, `TrackPopupMenuEx`
  and a plain window with an EDIT control cover §8.2–8.4 with no new
  dependency beyond `windows`. Only new crate: `toml_edit` 0.25.22
  (MIT OR Apache-2.0), so "Add/Exclude current app" keeps the user's comments.
- **"Current foreground app"** = the last non-shell window that wasn't STNU
  itself, because opening the tray menu makes the taskbar the foreground window.
- Adding the first entry to `exclude` writes the built-in default list first, so
  the user doesn't lose the defaults (an explicit list replaces them).
- The popup menu is modal, so it closes itself after 20 s; otherwise the state
  machine's stall watchdog (30 s) would end the session while the menu sat open.
- The first `ShowWindow` in a process can be overridden by how it was launched
  (seen when started hidden); the held window calls it twice.
- Toast activation (View) works while STNU is running (in-process `Activated`
  event). If STNU isn't running, Windows starts `stnu.exe` with no arguments,
  which opens the tray but not the held list. A full COM activator is Phase 4
  material if needed.
- `stnu.exe` is still a console-subsystem exe. Started from Explorer it frees
  its console straight away (a brief flash); started from a terminal it keeps
  logging there. Switching to the Windows subsystem plus a log file is Phase 4.
- Start with Windows is shown but greyed out: it belongs with installer work
  (Phase 4).

### How to test Phase 3 (needs you)

1. `. D:\STNU\dev-env.ps1`, then
   `powershell -ExecutionPolicy Bypass -File D:\STNU\packaging\register-dev.ps1`
   (rebuilds and re-registers; no UAC prompt).
2. Double-click `D:\STNU\target\release\stnu.exe`. A grey circle appears in the
   notification area (it may be under the ^ overflow arrow).
3. Click it: check the menu. Choose **Open config file**, add a VIP keyword or app,
   save. The tray picks it up within 2 s.
4. Start a game. After ~3 s the icon turns blue and the tooltip reads
   `Gaming: <game> – 0 held`. Have a friend message you (or run
   `D:\STNU\spike\packaging\send-test-toast.ps1 -Title "test" -Count 2`).
5. Quit the game. Within a few seconds a toast says what was held. Click **View**:
   the held list opens. Try **Clear all**.
6. Try **Pause filtering for 1 hour** during a game: the icon shows pause bars and
   toasts appear normally. **Resume filtering** brings holding back.
7. With a non-game app in front, open the menu and try **Never treat "<app>" as a
   game**; check `config.toml` keeps your comments.
8. Break the config on purpose (e.g. `grace_seconds = "x"`): the icon turns amber
   and a balloon explains. Fix it and it goes back to grey.

## Phase 4: Packaging + polish (built 2026-12-21)

### What exists

- **Two executables, one library.** `src/lib.rs` holds everything.
  `stnu.exe` (`src/main.rs`) is the tray app, built for the Windows GUI
  subsystem, so no console window ever appears (Explorer, Start menu, startup
  task). `stnu-cli.exe` (`src/bin/stnu-cli.rs`) has the console tools. Each exe
  embeds its own manifest (`app.manifest` / `cli.manifest`) linking it to its
  own `<Application>` in the identity package (`STNU` / `STNUCli`), so both
  have identity and notification access.
- **Start with Windows**: a `uap5:StartupTask` (`TaskId="STNUStartup"`,
  `Enabled="false"`) on the `STNU` application, driven through
  `Windows.ApplicationModel.StartupTask` (`startup.rs`). Tray menu checkbox;
  `stnu-cli startup [--on|--off]`. If the user turned it off in Settings >
  Apps > Startup, Windows doesn't let apps undo that, so STNU opens that
  settings page instead.
- **First run** (`firstrun.rs`, `%LOCALAPPDATA%\STNU\state.json`): a welcome
  with a privacy note, then Windows' notification-permission prompt (only if
  Windows has never asked), a default `config.toml`, and "Start STNU
  automatically when you sign in?" (Yes/No). Shown once per `WELCOME_VERSION`.
- **Logging with rotation** (`logging.rs`, `tracing-appender` 0.2.6, MIT): the
  tray app writes `%LOCALAPPDATA%\STNU\logs\stnu.YYYY-MM-DD.log`, daily
  rotation, newest 7 files kept. Panics are logged too. Tray menu: "Open log
  folder". The CLI logs to stderr. Still no notification text at any level.
- **Signed package build** (`packaging\build-package.ps1`): release build →
  Authenticode-sign both exes → pack + sign `STNU.identity.msix` → lay out
  `dist\STNU-<version>\` with `install.ps1`, `uninstall.ps1`, `README.txt`,
  `LICENSE.txt` (+ `STNU-Dev.cer` for dev-signed builds) → zip + SHA-256 list.
  Takes `-CertThumbprint` or `-PfxPath/-PfxPassword`, optional `-TimestampUrl`
  (off by default: it contacts a server). Checks that the cert subject equals
  the manifests' Publisher.
- `install.ps1` copies to `%LOCALAPPDATA%\Programs\STNU`, trusts the dev cert
  if present (one UAC prompt), registers the identity package against that
  folder, adds a Start menu shortcut and starts STNU. `uninstall.ps1` reverses
  it (`-RemoveData`, `-RemoveCert` optional).
- Shared script helpers in `packaging\common.ps1`; `register-dev.ps1` uses them
  and now also stops a running `stnu.exe` before re-registering.
- Version is now 0.2.0 (crate, manifests, package).

### Results (this PC)

- 82 unit tests pass; clippy pedantic clean; release build OK.
- `makeappx` accepted the manifest with the startup task and the second app;
  `register-dev.ps1` registered `ShadowHawkX.STNU_0.2.0.0_neutral__5wz3qmt9vkgtj`.
- `stnu-cli access`: identity YES, access Allowed (the CLI's own app entry works).
- `stnu-cli startup`: off → `--on` → ON → `--off` → off (left off).
- First run (fresh state): welcome → startup question (answered No by script)
  → `state.json` = `{"welcome_shown": 1}`, config created, log file written.
  Second start: no welcome, straight to the tray.
- `build-package.ps1`: zip built; `stnu.exe` and the msix signatures `Valid`
  (CN=STNU Dev).
- Zip test: extracted, `install.ps1 -NoLaunch` → package registered against
  `%LOCALAPPDATA%\Programs\STNU`, installed `stnu-cli access` = identity YES /
  Allowed, Start menu shortcut present; `uninstall.ps1` removed folder, package
  and shortcut. Dev registration restored afterwards.
- Test state (`%LOCALAPPDATA%\STNU`) deleted afterwards so you get the real first run.

### Surprises / decisions

- **Startup tasks belong to one application.** `StartupTask.GetAsync` (and even
  `GetForCurrentPackageAsync`) called from `stnu-cli.exe` (app `STNUCli`) can't
  see the task declared on app `STNU` (E_INVALIDARG / empty list). So
  `stnu-cli startup` runs `stnu.exe --startup status|on|off` (a hidden option
  that does only that and exits) and reads the result from its exit code.
- **Test binaries and the identity manifest.** `cargo test` builds a test exe for
  each bin with that bin's manifest; the `stnu-cli` one wouldn't start ("file
  not found") until its app entry was registered. The bins have no tests, so
  they're marked `test = false`; all tests live in the library.
- Two exes instead of one console exe with `FreeConsole`: no console flash at
  sign-in, and the CLI keeps normal console behaviour in PowerShell.
- Still dev-signed (`CN=STNU Dev`). A public release needs a real code-signing
  certificate; change Publisher in `AppxManifest.xml`, `app.manifest` and
  `cli.manifest` to its subject and pass it to `build-package.ps1`.

### Held notifications don't pop up again after the game (your question)

By design (spec §8.1, default `summary = "toast"`): held toasts are removed from
the screen and Action Center, STNU keeps a copy (tray → View held
notifications), and after the game posts one summary toast. Set
`summary = "repost"` to have the held ones posted again when the game ends (up
to 10, then "…and N more"). Windows has no documented way for one app to
re-raise another app's toast, so reposts come from STNU, as "Discord: <title>".

### How to test Phase 4 (needs you)

1. `. D:\STNU\dev-env.ps1`, then
   `powershell -ExecutionPolicy Bypass -File D:\STNU\packaging\register-dev.ps1`.
2. Double-click `D:\STNU\target\release\stnu.exe`: no console window; the welcome
   appears, then the startup question. Try Yes this time.
3. Tray menu: "Start with Windows" is ticked. Sign out and back in: STNU starts
   by itself. Untick it to turn it off again.
4. Tray menu → "Open log folder": today's `stnu.YYYY-MM-DD.log` is there.
5. `powershell -ExecutionPolicy Bypass -File D:\STNU\packaging\build-package.ps1`
   → `D:\STNU\dist\STNU-0.2.0-x64.zip`. Optionally try `install.ps1` from the
   extracted zip (then `uninstall.ps1` and re-run `register-dev.ps1` to get
   back to the dev setup).
6. Optional: set `summary = "repost"` in config and play a short session.

### Change after Phase 4: `summary = "repost"` is the default (2026-12-21)

At your request the default moved from the spec's `toast` (one summary) to
`repost`: when a game ends, the held notifications are posted again (up to 10,
then one "…and N more"), from STNU's own identity. `toast` and `none` still
work. Code: `SummaryMode::Repost` is `#[default]`; the written template says
`summary = "repost"`; a unit test pins it. Your existing
`%APPDATA%\STNU\config.toml` said `summary = "toast"` explicitly, so that one
line was changed too (backup: `config.toml.bak`).

## 0.3.0: one double-click setup file, no PowerShell (2026-12-21)

You asked for STNU to be "just an icon for an exe" instead of something you run
from PowerShell. Done:

- **The exe has STNU's icon** (blue disc with a white "no" sign, `IconKind::App`
  in `tray/art.rs`). `build.rs` includes `art.rs`, renders 16–256 px images and
  writes a compiled resource file (`.res`: `RT_ICON` + `RT_GROUP_ICON`) that the
  linker embeds into every exe. No resource compiler, no image files.
- **`stnu-setup.exe`** (new third program, `src/bin/stnu-setup.rs` +
  `src/installer.rs`), shipped as `dist\STNU-Setup-<version>.exe`. It carries the
  signed `stnu.exe`, the signed identity package and the dev certificate inside
  itself (`include_bytes!`, enabled by `STNU_PAYLOAD_DIR` / `cfg(stnu_payload)`).
  Double-click → "Install STNU?" → (first time: one UAC prompt to trust the dev
  cert, via `ShellExecuteExW "runas"` on itself with `--trust-cert`, which adds
  only its built-in cert with `CertAddEncodedCertificateToStore`) → stops a
  running tray (`WM_CLOSE`) → writes `stnu.exe`, `uninstall.exe` (a copy of
  itself) and the package logos (drawn by `png.rs`, a 120-line PNG writer) to
  `%LOCALAPPDATA%\Programs\STNU` → registers the package with
  `PackageManager.AddPackageByUriAsync` + `ExternalLocationUri` → Start menu and
  desktop shortcuts (`IShellLinkW`) → `HKCU\...\Uninstall\ShadowHawkX.STNU`
  (Settings > Apps entry) → starts the installed tray.
- **Uninstall**: Settings > Apps, or the new tray item "Uninstall STNU…" (shown
  only for the installed copy). `uninstall.exe` copies itself to `%TEMP%` and
  runs from there (a running exe can't delete its own folder), asks, asks
  separately whether to delete settings/logs (default No), removes shortcuts,
  registry entry, install folder, then the package, and deletes its temp copy
  two seconds after exiting (hidden `cmd /c ping … & del`).
- `packaging\build-package.ps1` now makes only the setup exe. `install.ps1`,
  `uninstall.ps1` and the zip are gone.
- New `windows` features: `Management_Deployment`, `Win32_Security_Cryptography`,
  `Win32_System_Com`. No new crates. Version 0.3.0 everywhere.

### Surprise: package identity is not tied to the folder

The docs say a sparse package's identity is only given to exes inside its
external location. On this PC (build 28000) that isn't enforced: **every** copy
of `stnu.exe` gets the identity once the package is registered, wherever it is.
(`target\release\stnu-cli.exe` had identity while the dev package pointed at the
deleted `D:\STNU\target\release`.) Two consequences:

1. My first design (one `stnu.exe` that installs itself when it has no identity)
   never installed: the downloaded exe already had identity and just ran the
   tray. That run is the welcome you clicked through at 17:35. (Its "Start with
   Windows: Yes" belonged to the old package, which is gone now.)
2. Windows won't update or remove a package while a process with its identity
   runs: the add failed with 0x80073D02 "apps need to be closed" (the setup
   itself), and the fallback removal then terminated the setup. Hence the
   separate `stnu-setup.exe`, whose `setup.manifest` has **no** `<msix>`
   element, so it never has the identity and can manage the package.

`setup.manifest` also says `requestedExecutionLevel asInvoker`; without it,
Windows' installer detection would demand admin rights because the file names
contain "setup"/"uninstall".

The dev registration (`register-dev.ps1`) and an installed copy share one
package name, so use one or the other on a machine.

### Results (this PC)

- 90 unit tests pass (new: PNG checksums/blocks, file URIs, path checks, logo
  sizes, icon colours); clippy pedantic clean.
- Exe icon verified by extracting it from `stnu.exe`.
- `build-package.ps1` → `STNU-Setup-0.3.0.exe` (4.2 MB), signature Valid.
- Fresh install (dialogs answered by a test script): package
  `ShadowHawkX.STNU_0.3.0.0_neutral__5wz3qmt9vkgtj` registered; installed
  `stnu.exe` running with identity, filtering on; `stnu.exe` and
  `uninstall.exe` signatures Valid; both shortcuts point at the installed exe
  (desktop is the OneDrive one); Settings entry correct.
- Install over an existing install: old tray stopped, new one started, no error.
- Uninstall via `uninstall.exe --uninstall` (answered No to deleting data):
  package, folder, shortcuts, registry entry and temp copy all gone; your
  `config.toml` unchanged (hash compared with a backup).
- **Not tested:** the UAC path (the cert was already trusted here, and the
  administrator prompt is yours to answer), and the tray's "Uninstall STNU…"
  click (same code path as Settings > Apps, started from the tray).
- One Outlook notification was held by a test copy and lost when I stopped that
  copy (held items are only kept in memory unless `persist_held = true`).
- Machine left with STNU **not installed** and `state.json` deleted, so your own
  install shows the real first run.

### How to test (needs you)

1. Double-click `D:\ClaudeCode\STNU\dist\STNU-Setup-0.3.0.exe` → **Yes**.
2. STNU starts: welcome, then "Start with Windows?". The tray icon appears, and
   there's an STNU icon on the desktop and in Start.
3. Settings > Apps > Installed apps: "STNU (Shut the Notifications Up)" is there.
4. Optional: tray menu → "Uninstall STNU…" (answer No when it asks about
   deleting your settings, to keep them), then install again.

## Licence changed to GPL-3.0-only (2026-12-22)

- Owner's request, so the repo (ShaneWWatson/STNU, private for now) can be
  made public. Matches the project CLAUDE.md ("The license is GPL3").
- `LICENSE` is the verbatim text from https://www.gnu.org/licenses/gpl-3.0.txt
  (35,149 bytes, SHA-256 3972dc97…6986). The crate table moved to
  `THIRD-PARTY-NOTICES.md`.
- SPDX id `GPL-3.0-only` in both `Cargo.toml`s, and an SPDX + copyright header
  at the top of every `.rs` and `.ps1` file.
- "Only" rather than "or-later": the request said GPLv3; "or-later" would also
  grant future GPL versions. Easy to widen later; impossible to narrow for
  copies already released.
- Dependency check (`cargo metadata`, 96 crates): MIT / Apache-2.0 /
  Unlicense / Unicode-3.0 only, all GPLv3-compatible. No copyleft or
  incompatible licences.
