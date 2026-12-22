# STNU: Shut the Notifications Up

A small, game-aware notification layer for Windows 11, written in Rust. It holds
back non-VIP Windows notifications while you play, lets VIP ones through, and
shows a summary of what you missed when the game ends.

> **Status: 0.3.0, MVP complete, shipped as one double-click setup file.**
> Three programs: `stnu.exe` is the tray app (no console window; logs to
> rotating files), `stnu-cli.exe` holds the console tools (developers only), and
> `stnu-setup.exe` is the installer/uninstaller. `packaging\build-package.ps1`
> produces `dist\STNU-Setup-<version>.exe`: users double-click it and STNU is
> installed, with its own icon, Start menu and desktop shortcuts and a
> Settings > Apps entry; no PowerShell needed. See [`NOTES.md`](NOTES.md) for
> results and decisions. See [`EXPLAINED.md`](EXPLAINED.md) for a plain-English
> walkthrough of how the codebase works.

## Installing (users)

1. Double-click `STNU-Setup-<version>.exe` and choose **Yes**.
   (Windows SmartScreen may warn about an unknown publisher while STNU is signed
   with its own self-signed certificate: **More info > Run anyway**.)
2. The first time only, Windows asks for administrator permission once, to
   trust STNU's certificate (needed for the notification permission).
3. STNU starts in the notification area and shows a short welcome.

It installs for you only, in `%LOCALAPPDATA%\Programs\STNU`. Remove it from
**Settings > Apps > Installed apps > STNU**, or **Uninstall STNU…** in the tray
menu. Your settings (`%APPDATA%\STNU`) are kept unless you choose to delete them.

## Repository layout

```
STNU/
  README.md        this file
  NOTES.md         running log: decisions, surprises, spec corrections, Phase 0 results
  EXPLAINED.md     plain-English walkthrough of how everything works
  LICENSE          GNU GPL v3 (the licence STNU is released under)
  THIRD-PARTY-NOTICES.md  licences of the crates STNU uses
  Cargo.toml       the real app (crate `stnu`)
  build.rs         embeds the manifests and the icon; embeds the setup payload
  app.manifest     identity + DPI manifest for stnu.exe (package app "STNU")
  cli.manifest     same for stnu-cli.exe (package app "STNUCli")
  setup.manifest   stnu-setup.exe: no identity on purpose, asInvoker
  src/
    lib.rs         the library all three programs use
    main.rs        stnu.exe: tray app (Windows GUI subsystem)
    bin/stnu-cli.rs  stnu-cli.exe: console tools
    bin/stnu-setup.rs  stnu-setup.exe: installer / uninstaller
    installer.rs   install, uninstall, package registration, shortcuts
    png.rs         tiny PNG writer (package logos)
    cli.rs         argument parsing
    logging.rs     console logging / rotating log files, panic logging
    firstrun.rs    first-run state (welcome shown once)
    startup.rs     Start with Windows (StartupTask)
    app.rs         entry points for stnu.exe and stnu-cli.exe
    engine.rs      detector + state machine + filter, stepped by tray or console
    pause.rs       "pause filtering for 1 hour"
    config_edit.rs comment-preserving edits for "add/exclude current app"
    notify.rs      STNU's own toasts: summary (View/Dismiss) and repost
    config.rs      config.toml: defaults, validation, hot reload, keep-last-good
    platform.rs    OS abstraction: SystemProbe trait, registry, process liveness
    state.rs       IDLE -> ENTERING -> GAMING <-> GRACE -> IDLE, plus watchdogs
    apartment.rs   STA + message-pumping waits for WinRT
    summary.rs     user-facing text: summary, tray status line, held list
    tray/
      mod.rs       tray app loop, menu actions, single instance
      shell.rs     hidden window, Shell_NotifyIconW icon, popup menu, UI queue
      held_window.rs  held-list window (newest first, Clear all)
      icons.rs     HICONs from art.rs pixels
      art.rs       icon artwork drawn in code (pure, tested)
    filter/
      mod.rs       FilterSession: event-first loop, poll fallback, fail-open suspension
      policy.rs    VIP apps / keywords / per-game overrides / default mode
      store.rs     held notifications (memory, optional held.json, 24 h purge)
      listener.rs  UserNotificationListener (WinRT) behind the NotificationSource trait
    detector/
      mod.rs       signals A-E + X veto, scoring, Detector
      rules.rs     include/exclude lists
      library.rs   Steam (VDF) / GOG / Epic / Xbox / user library discovery
      foreground.rs  foreground window, exe path, covers-monitor check (Win32)
      quns.rs      SHQueryUserNotificationState
  packaging/       sparse identity package + scripts
    AppxManifest.xml  identity, notification capability, startup task, two apps
    common.ps1        shared helpers (SDK tools, cert, pack, sign)
    register-dev.ps1  dev loop: build, sign, register against target\release
    build-package.ps1 signed release: dist\STNU-Setup-<version>.exe
  spike/           Phase 0: throwaway proof of UserNotificationListener access
    Cargo.toml
    build.rs       embeds the identity manifest into the exe
    src/           main.rs, listener.rs, apartment.rs, logic.rs
    packaging/     sparse package manifest + register/unregister/test-toast scripts
```

## Prerequisites

- Windows 11 (Windows 10 22H2 should work)
- Rust stable (1.100+, edition 2024), MSVC target (`x86_64-pc-windows-msvc`)
- Visual Studio C++ Build Tools
- Windows SDK 10.0.26100+ (for `makeappx.exe` and `signtool.exe`)

## Quick start

```powershell
# Optional, if Rust/MSVC are in custom locations (see dev-env.ps1 parameters):
# . .\dev-env.ps1
cargo test
powershell -ExecutionPolicy Bypass -File .\packaging\register-dev.ps1   # build + identity
.\target\release\stnu.exe                # the tray app (first run shows a welcome)
.\target\release\stnu-cli.exe --help     # console tools
```

Console tools: `run` (detect + filter, prints a summary), `detect`, `run --dry-run`,
`held`, `access`, `startup [--on|--off]`, `probe`, `roots`, `config`, `tray`
(tray app with console logging).

## Making a release

```powershell
powershell -ExecutionPolicy Bypass -File .\packaging\build-package.ps1
# -> dist\STNU-Setup-<version>.exe: one signed file carrying the signed stnu.exe,
#    the signed identity package and (self-signed builds) the certificate.
#    Use -CertThumbprint or -PfxPath for a real cert.
```

Don't run the setup on a machine where `register-dev.ps1` registered the
package: both use the same package name, and setup replaces the dev
registration (and vice versa).

## Phase 0 quick start

```powershell
# Optional: . .\dev-env.ps1
Push-Location spike
cargo test                                                     # unit tests (no Windows APIs)
powershell -ExecutionPolicy Bypass -File .\packaging\register-dev.ps1   # build + sign + register
.\target\release\stnu-spike.exe info
.\target\release\stnu-spike.exe access
.\target\release\stnu-spike.exe watch --secs 60
# in a second window:
powershell -File .\packaging\send-test-toast.ps1 -Count 5 -IntervalSeconds 4
Pop-Location
```

See [`spike/packaging/README.md`](spike/packaging/README.md) for what registration
changes on your machine and how to undo it.

## Documentation & Governance

- [EXPLAINED.md](EXPLAINED.md) — plain-English walkthrough of the architecture
- [NOTES.md](NOTES.md) — engineering log, measurements, and design decisions
- [SECURITY.md](SECURITY.md) — security reporting, privacy guarantees, and signing notes
- [CONTRIBUTING.md](CONTRIBUTING.md) — building, testing, and contribution guidelines
- [CHANGELOG.md](CHANGELOG.md) — release history
- [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) — dependency licences

## License

Copyright (C) 2026 Shane Watson.

STNU is free software: you can redistribute it and/or modify it under the
terms of the GNU General Public License, version 3, as published by the Free
Software Foundation (`GPL-3.0-only`). It is distributed in the hope that it
will be useful, but WITHOUT ANY WARRANTY; without even the implied warranty
of MERCHANTABILITY or FITNESS FOR A PARTICULAR PURPOSE. See [LICENSE](LICENSE)
for the full text, and [THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) for
the licences of the libraries STNU uses.
