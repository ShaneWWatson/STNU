# Changelog

All notable changes to STNU are documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

### Security
- Hardened uninstaller self-deletion (`src/installer.rs`) against CWD binary hijacking and `cmd.exe` interpolation by resolving `cmd.exe` and `ping.exe` from `System32`, setting CWD to `System32`, and passing paths via environment variables.
- Verified temp-copy uninstaller path is inside `%TEMP%`, used a non-predictable filename with `create_new(true)`, and cleaned up on spawn failure.
- Zeroed unmanaged PFX password BSTR memory (`ZeroFreeBSTR`) and disposed `X509Certificate2`, `Font`, and `StringFormat` handles in packaging scripts.
- Switched elevated PowerShell certificate import/removal calls in packaging and spike scripts to `-EncodedCommand`.
- Added recursion depth limit (`MAX_VDF_DEPTH = 32`) to Steam `libraryfolders.vdf` parsing to prevent stack overflow DoS.
- Added `MAX_ITEMS` cap (`500`) to `HeldStore`, deleted `held.json` when `persist_held` is switched off, and merged existing disk items when switched on.
- Restricted `open_config` shell execution to `.toml` files and resolved `notepad.exe` from `System32`.
- Filtered out empty trimmed VIP keywords/apps defensively in `Policy::new` and validated `games.override[].allow_apps` for empty entries.
- Made `config::ensure_exists` use `create_new(true)` and `config_edit::add_exe_to_file` write atomically via temp file + rename.
- Stripped XML 1.0 illegal noncharacters (`U+FFFE`, `U+FFFF`) in `notify::xml_escape`.

### Fixed
- Fixed `stnu.exe --open-held` CLI argument parsing.
- Passed an explicit zeroed monochrome AND-mask buffer to `CreateBitmap`, checked `CreateDIBSection` bits for null and mask validity, and wrapped tray `HICON`s in RAII `OwnedIcon` to prevent leaks on partial initialization.
- Added `apartment::pump_until` so queued UI commands wake the message loop immediately and `WM_QUIT` is handled; clamped wait timeout below `INFINITE`.
- Filtered `fixed_drive_letters()` with `GetDriveTypeW` (`DRIVE_FIXED`) to avoid stalling on disconnected network shares.
- Checked `wparam != 0` on `WM_ENDSESSION`, `BN_CLICKED` on `WM_COMMAND`, and `ERROR_CLASS_ALREADY_EXISTS` on window-class registration; unregistered the tray window class on drop; cleaned up `HeldWindow` handles on child creation failure.
- Prevented `copy_wide` from splitting UTF-16 surrogate pairs on truncation.
- Tracked whether the active tray balloon should open the held list on click.
- Registered the Ctrl+C handler for `stnu-cli tray` using an RAII `CtrlHandler` guard.
- Re-checked notification access every 5 seconds while denied/unavailable and enabled filtering automatically via `Engine::set_filtering` once granted.
- Continued reposting remaining held notifications on individual toast errors instead of aborting early.
- Stopped the filter event batch immediately when suspended and removed failed `get()` IDs from `seen` so the safety-net poll retries transient errors.
- Checked `WaitForSingleObject` result in `stop_running_tray`, guarded invalid handles and pumped messages while waiting in `elevate_trust`, and removed the MSIX package before deleting the install folder and Uninstall registry entry.
- Added dimension/overflow assertions in `png::encode_rgba`.
- Stopped both dev and installed `stnu`/`stnu-cli` processes in `register-dev.ps1`, and validated manifest version and publisher alignment in `build-package.ps1`.
- Fixed `stnu config --init` typo in `app.rs`, `cli.manifest` comment, `installer.rs` doc/message strings, and all clippy pedantic and rustdoc warnings.

### Added
- Added `.github/workflows/ci.yml`, `SECURITY.md`, `CONTRIBUTING.md`, `CHANGELOG.md`, and expanded `Cargo.toml` metadata (`repository`, `readme`, `rust-version`, `keywords`, `categories`).
- Updated `.gitignore` to ignore `.vs/`, `*.cer`, `*.msix`, and `*.user`.
- Added unit tests for `--open-held`, VDF depth limiting, `HeldStore` capping and `set_path` toggling, surrogate-pair truncation, XML noncharacters, transient `get()` retry, mid-batch suspension, and empty `allow_apps` validation.

## [0.3.0] - 2026-12-21

### Added
- Single-file installer/uninstaller (`stnu-setup.exe` / `STNU-Setup-0.3.0.exe`) with embedded payload (`stnu.exe`, `STNU.identity.msix`, and optional `STNU.cer`).
- Procedural app icon resource embedded via `build.rs` and tiny stored-deflate PNG encoder (`src/png.rs`) for package logos.
- Start menu / desktop shortcuts, `HKCU\...\Uninstall` entry, and "Uninstall STNU…" tray menu item.
- `GPL-3.0-only` license headers, `LICENSE`, and `THIRD-PARTY-NOTICES.md`.

## [0.2.0] - 2026-12-21

### Added
- Separate GUI tray executable (`stnu.exe`) and console tools (`stnu-cli.exe`).
- `Start with Windows` via `Windows.ApplicationModel.StartupTask`.
- First-run welcome flow (`state.json`) and daily-rotated file logging (`tracing-appender`).
- `summary = "repost"` changed to default post-game behavior.

## [0.1.0] - 2026-12-21

### Added
- Phase 0 notification-listener spike (`spike/`).
- Game detector (signals A–E + X veto, Steam/GOG/Epic/Xbox library discovery).
- Session state machine with debounce, grace period, and watchdogs.
- Event-driven notification filtering, VIP policy, held store, tray UI, and summary toasts.
