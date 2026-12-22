# Third-party notices

STNU is licensed under the GNU General Public License, version 3 only
(`GPL-3.0-only`); see [LICENSE](LICENSE).

STNU is built with the open-source Rust crates below. Their licences (MIT,
Apache-2.0, Unlicense, Unicode-3.0) are all compatible with GPLv3: they allow
their code to be combined into a GPLv3 program, provided their copyright and
licence notices are kept.

## Direct dependencies

| Crate              | Version  | Licence           | Source                                  |
|--------------------|----------|-------------------|-----------------------------------------|
| windows            | 0.101.0  | MIT OR Apache-2.0 | https://github.com/microsoft/windows-rs |
| anyhow             | 1.0.105  | MIT OR Apache-2.0 | https://github.com/dtolnay/anyhow       |
| thiserror          | 2.0.21   | MIT OR Apache-2.0 | https://github.com/dtolnay/thiserror    |
| serde              | 1.0.230  | MIT OR Apache-2.0 | https://github.com/serde-rs/serde       |
| serde_json         | 1.0.157  | MIT OR Apache-2.0 | https://github.com/serde-rs/json        |
| toml               | 1.2.3    | MIT OR Apache-2.0 | https://github.com/toml-rs/toml         |
| toml_edit          | 0.25.22  | MIT OR Apache-2.0 | https://github.com/toml-rs/toml         |
| tracing            | 0.1.45   | MIT               | https://github.com/tokio-rs/tracing     |
| tracing-subscriber | 0.3.24   | MIT               | https://github.com/tokio-rs/tracing     |
| tracing-appender   | 0.2.6    | MIT               | https://github.com/tokio-rs/tracing     |
| chrono             | 0.4.46   | MIT OR Apache-2.0 | https://github.com/chronotope/chrono    |

## All crates in the build (checked 2026-12-22 with `cargo metadata`)

| Licence                              | Crates |
|--------------------------------------|-------:|
| MIT OR Apache-2.0 (any wording)      | 80     |
| MIT                                  | 13     |
| Unlicense OR MIT                     | 2      |
| (MIT OR Apache-2.0) AND Unicode-3.0  | 1      |

The full list, with exact versions, is in `Cargo.lock` (and `spike/Cargo.lock`
for the Phase 0 spike). Before publishing a binary release, generate a notice
file containing each crate's licence text (for example with `cargo about`) and
ship it alongside the executables.
