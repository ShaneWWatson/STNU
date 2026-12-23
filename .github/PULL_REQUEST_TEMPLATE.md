## Summary

<!-- Briefly describe what this PR changes and why. -->

## Verification Checklist

- [ ] `cargo fmt --check`
- [ ] `cargo test`
- [ ] `cargo clippy --all-targets -- -D warnings -W clippy::pedantic`
- [ ] `$env:RUSTDOCFLAGS = '-D warnings'; cargo doc --no-deps`
- [ ] `.\scripts\check-repo.ps1`
- [ ] Any new `.rs` or `.ps1` files begin with the `GPL-3.0-only` SPDX header
- [ ] Privacy invariant preserved (no notification titles, bodies, or matched VIP keywords logged)
- [ ] Contributions are licensed under `GPL-3.0-only` (see [CONTRIBUTING.md](CONTRIBUTING.md))
