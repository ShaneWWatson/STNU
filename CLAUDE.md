# STNU Repository Guidelines

- **Language & edition:** Rust, edition 2024, Windows target (`x86_64-pc-windows-msvc`).
- **License:** `GPL-3.0-only`. Every `.rs` and `.ps1` file starts with the SPDX identifier and copyright header.
- **Repository:** Public GitHub repository (`https://github.com/ShaneWWatson/STNU`). Do not commit machine-specific paths, credentials, certificates, or build artifacts.
- **Core invariants:**
  - **Privacy:** Never log notification text (title/body) or matched VIP keywords at any log level.
  - **Fail open:** On listener, config, or OS errors, allow notifications to flow normally rather than suppressing or losing them.
  - **Documented APIs only:** Keep Win32/WinRT calls behind traits (`SystemProbe`, `LibraryEnv`, `NotificationSource`) with concise `// SAFETY:` comments on every `unsafe` block.
- **Verification before committing:**
  - `cargo test`
  - `cargo clippy --all-targets -- -D warnings -W clippy::pedantic`
  - `$env:RUSTDOCFLAGS='-D warnings'; cargo doc --no-deps`
  - `Push-Location spike; cargo test; cargo clippy --all-targets -- -D warnings -W clippy::pedantic; Pop-Location`
