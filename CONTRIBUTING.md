# Contributing to STNU

Thank you for contributing to STNU!

## Prerequisites

- Windows 11 (Windows 10 22H2 should also work)
- Rust stable 1.100+ (edition 2024), target `x86_64-pc-windows-msvc`
- Visual Studio C++ Build Tools
- Windows SDK 10.0.26100+ (for `makeappx.exe` and `signtool.exe`, only needed when packaging)

If Rust or MSVC are installed in non-standard locations, you can dot-source
`.\dev-env.ps1` (passing `-RustRoot` and `-VcVars` as needed).

## Checks to Run Before Opening a PR

```powershell
cargo test
cargo clippy --all-targets -- -D warnings -W clippy::pedantic
$env:RUSTDOCFLAGS = '-D warnings'; cargo doc --no-deps

Push-Location spike
cargo test
cargo clippy --all-targets -- -D warnings -W clippy::pedantic
Pop-Location
```

## Coding Conventions

- **License headers:** Every `.rs` and `.ps1` file must start with:
  ```rust
  // SPDX-License-Identifier: GPL-3.0-only
  // Copyright (C) 2026 <Your Name or Project Copyright>
  ```
- **Platform isolation:** Keep Win32 and WinRT calls behind traits
  (`SystemProbe`, `LibraryEnv`, `NotificationSource`) so core logic stays pure
  and unit-testable.
- **`unsafe` blocks:** Keep them minimal and include a `// SAFETY:` comment
  explaining why the invariants hold.
- **Privacy:** Never log notification titles, bodies, or matched VIP keywords at
  any log level.
- **Fail open:** Errors in configuration, game detection, or the notification
  listener must never leave notifications silently swallowed.
- **Formatting:** Match the surrounding file's style (avoid unrelated
  reformatting diffs).
- **PowerShell scripts:** Use `Set-StrictMode -Version Latest` and dispose of
  IDisposable objects (`Font`, `StringFormat`, `X509Certificate2`, unmanaged
  BSTR memory).

## Packaging & Releases

See [`packaging/README.md`](packaging/README.md) for registering a dev sparse
identity package and building a signed single-file setup (`packaging/build-package.ps1`).

## Licensing

By contributing to STNU, you agree that your contributions will be licensed
under the **GNU General Public License, version 3 only (`GPL-3.0-only`)**.
