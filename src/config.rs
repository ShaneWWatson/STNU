// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Configuration: load, validate and hot-reload `config.toml`.
//!
//! * Every field has a default, so a partial (or empty) file is valid.
//! * Unknown keys are rejected (`deny_unknown_fields`) so a typo like
//!   `grace_secs` is reported instead of silently ignored.
//! * [`ConfigStore`] keeps the **last good** config: an invalid edit produces a
//!   warning and leaves the running config untouched (spec: "Bad config → keep
//!   last good config").

use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use serde::{Deserialize, Serialize};
use thiserror::Error;

/// Folder name used under `%APPDATA%`.
pub const APP_DIR: &str = "STNU";

/// Upper bounds that catch nonsense values.
const MAX_GRACE_SECONDS: u32 = 600;
const MAX_DEBOUNCE_SECONDS: u32 = 60;

/// Full-screen apps that are not games (signal X veto).
pub const DEFAULT_EXCLUDES: &[&str] = &[
    // Browsers
    "chrome.exe",
    "msedge.exe",
    "firefox.exe",
    "brave.exe",
    "opera.exe",
    "vivaldi.exe",
    // Video players
    "vlc.exe",
    "mpv.exe",
    "mpc-hc64.exe",
    "PotPlayerMini64.exe",
    "Video.UI.exe",
    "Microsoft.Media.Player.exe",
    // Meetings / presenting / remote desktop
    "ms-teams.exe",
    "Teams.exe",
    "Zoom.exe",
    "POWERPNT.EXE",
    "mstsc.exe",
    "msrdc.exe",
    // Shell
    "explorer.exe",
    "ShellExperienceHost.exe",
    "StartMenuExperienceHost.exe",
    "SearchHost.exe",
    "LockApp.exe",
    "ScreenClippingHost.exe",
];

/// How notifications are treated while gaming.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Mode {
    /// Hold everything that is not VIP.
    #[default]
    HoldAll,
    /// Let everything through.
    AllowAll,
    /// Same behaviour as `HoldAll`, stated plainly.
    VipOnly,
}

/// What happens to held notifications when a session ends.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SummaryMode {
    /// One summary toast.
    Toast,
    /// No summary.
    None,
    /// Re-post the held notifications when the game ends (default; the
    /// user chose this over the spec's summary-only default).
    #[default]
    Repost,
}

/// `[general]`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct General {
    pub default_mode: Mode,
    pub grace_seconds: u32,
    pub enter_debounce_seconds: u32,
    pub persist_held: bool,
    pub summary: SummaryMode,
}

impl Default for General {
    fn default() -> Self {
        Self {
            default_mode: Mode::HoldAll,
            grace_seconds: 15,
            enter_debounce_seconds: 3,
            persist_held: false,
            summary: SummaryMode::Repost,
        }
    }
}

/// `[vip]`
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Vip {
    pub apps: Vec<String>,
    pub keywords: Vec<String>,
}

/// One `[[games.override]]` entry.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct GameOverride {
    pub exe: String,
    pub mode: Mode,
    #[serde(default)]
    pub allow_apps: Vec<String>,
}

/// `[games]`
#[derive(Debug, Clone, PartialEq, Eq, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Games {
    /// Exe names or full paths that always count as games (signal A).
    pub include: Vec<String>,
    /// Exe names or full paths that never count (veto, signal X).
    pub exclude: Vec<String>,
    /// Extra folders treated as game libraries (signal B).
    pub extra_roots: Vec<PathBuf>,
    #[serde(rename = "override")]
    pub overrides: Vec<GameOverride>,
}

impl Default for Games {
    fn default() -> Self {
        Self {
            include: Vec::new(),
            exclude: DEFAULT_EXCLUDES.iter().map(|s| (*s).to_owned()).collect(),
            extra_roots: Vec::new(),
            overrides: Vec::new(),
        }
    }
}

/// The whole configuration file.
#[derive(Debug, Clone, PartialEq, Eq, Default, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Config {
    pub general: General,
    pub vip: Vip,
    pub games: Games,
}

/// Why a config could not be used.
#[derive(Debug, Error)]
pub enum ConfigError {
    #[error("cannot read {path}: {source}")]
    Io { path: PathBuf, source: std::io::Error },
    #[error("invalid TOML: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("invalid settings:\n  - {}", .0.join("\n  - "))]
    Invalid(Vec<String>),
}

impl Config {
    /// Parses and validates TOML text.
    ///
    /// # Errors
    /// [`ConfigError::Parse`] for syntax/type/unknown-key errors,
    /// [`ConfigError::Invalid`] for out-of-range values.
    pub fn from_toml_str(text: &str) -> Result<Self, ConfigError> {
        let cfg: Self = toml::from_str(text)?;
        cfg.validate()?;
        Ok(cfg)
    }

    /// Reads, parses and validates a file.
    ///
    /// # Errors
    /// See [`Config::from_toml_str`]; plus [`ConfigError::Io`].
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path).map_err(|source| ConfigError::Io { path: path.to_owned(), source })?;
        Self::from_toml_str(&text)
    }

    /// Checks value ranges and obviously broken entries.
    ///
    /// # Errors
    /// [`ConfigError::Invalid`] listing every problem found.
    pub fn validate(&self) -> Result<(), ConfigError> {
        let mut problems = Vec::new();
        let g = &self.general;
        if g.grace_seconds > MAX_GRACE_SECONDS {
            problems.push(format!("general.grace_seconds must be 0..={MAX_GRACE_SECONDS} (got {})", g.grace_seconds));
        }
        if g.enter_debounce_seconds > MAX_DEBOUNCE_SECONDS {
            problems.push(format!(
                "general.enter_debounce_seconds must be 0..={MAX_DEBOUNCE_SECONDS} (got {})",
                g.enter_debounce_seconds
            ));
        }
        for (list, name) in [(&self.games.include, "games.include"), (&self.games.exclude, "games.exclude")] {
            if list.iter().any(|s| s.trim().is_empty()) {
                problems.push(format!("{name} contains an empty entry"));
            }
        }
        for root in &self.games.extra_roots {
            if !root.is_absolute() {
                problems.push(format!("games.extra_roots entry must be an absolute path: {}", root.display()));
            }
        }
        let mut seen = std::collections::HashSet::new();
        for o in &self.games.overrides {
            if o.exe.trim().is_empty() {
                problems.push("games.override entry has an empty exe".to_owned());
            } else if !seen.insert(o.exe.to_lowercase()) {
                problems.push(format!("games.override has a duplicate entry for {}", o.exe));
            }
            if o.allow_apps.iter().any(|s| s.trim().is_empty()) {
                problems.push(format!("games.override ({}) allow_apps contains an empty entry", o.exe));
            }
        }
        for (list, name) in [(&self.vip.apps, "vip.apps"), (&self.vip.keywords, "vip.keywords")] {
            if list.iter().any(|s| s.trim().is_empty()) {
                problems.push(format!("{name} contains an empty entry"));
            }
        }
        if problems.is_empty() { Ok(()) } else { Err(ConfigError::Invalid(problems)) }
    }
}

/// `%APPDATA%\STNU\config.toml`, if `APPDATA` is set.
#[must_use]
pub fn default_path() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|d| PathBuf::from(d).join(APP_DIR).join("config.toml"))
}

/// A commented config file equal to [`Config::default()`], written on first run.
#[must_use]
pub fn default_toml() -> String {
    let mut s = String::from(
        "# STNU (Shut the Notifications Up) configuration.\n\
         # Saved changes are picked up automatically while STNU is running.\n\n\
         [general]\n\
         default_mode = \"hold_all\"       # hold_all | allow_all | vip_only\n\
         grace_seconds = 15               # alt-tab allowance before a session ends\n\
         enter_debounce_seconds = 3       # a game must hold focus this long to count\n\
         persist_held = false\n\
         summary = \"repost\"               # repost | toast | none\n\n\
         [vip]\n\
         apps = []                        # e.g. [\"Phone Link\"]\n\
         keywords = []                    # e.g. a person's name\n\n\
         [games]\n\
         include = []                     # exe names or full paths that are always games\n\
         extra_roots = []                 # extra game folders, e.g. ['D:\\Games']\n\
         # Full-screen apps that are never games:\n\
         exclude = [\n",
    );
    for e in DEFAULT_EXCLUDES {
        let _ = writeln!(s, "  \"{e}\",");
    }
    s.push_str(
        "]\n\n\
         # Per-game rules, for example:\n\
         # [[games.override]]\n\
         # exe = \"SkyrimSE.exe\"\n\
         # mode = \"vip_only\"\n\
         # allow_apps = [\"Discord\"]\n",
    );
    s
}

/// Writes [`default_toml`] to `path` if no file exists. Returns true if written.
///
/// Uses `create_new(true)` so concurrent calls cannot clobber an existing file.
///
/// # Errors
/// I/O errors creating the folder or file.
pub fn ensure_exists(path: &Path) -> std::io::Result<bool> {
    use std::io::Write as _;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    match std::fs::OpenOptions::new().write(true).create_new(true).open(path) {
        Ok(mut f) => {
            f.write_all(default_toml().as_bytes())?;
            Ok(true)
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(false),
        Err(e) => Err(e),
    }
}

/// Result of [`ConfigStore::poll`].
#[derive(Debug)]
pub enum ReloadOutcome {
    /// File unchanged since last check.
    Unchanged,
    /// File changed and the new config is now active.
    Reloaded,
    /// File changed but is invalid; the previous config stays active.
    Rejected(ConfigError),
}

/// Holds the active config and reloads it when the file's modified time changes.
#[derive(Debug)]
pub struct ConfigStore {
    path: PathBuf,
    modified: Option<SystemTime>,
    current: Config,
}

impl ConfigStore {
    /// Loads `path`. If the file is missing or invalid, starts from defaults and
    /// returns the error alongside so the caller can warn (fail open).
    #[must_use]
    pub fn open(path: PathBuf) -> (Self, Option<ConfigError>) {
        let modified = mtime(&path);
        let (current, err) = match Config::load(&path) {
            Ok(c) => (c, None),
            Err(e) => (Config::default(), Some(e)),
        };
        (Self { path, modified, current }, err)
    }

    /// The active configuration.
    #[must_use]
    pub fn config(&self) -> &Config {
        &self.current
    }

    /// Path being watched.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Re-reads the file if its modified time changed.
    pub fn poll(&mut self) -> ReloadOutcome {
        let now = mtime(&self.path);
        if now == self.modified {
            return ReloadOutcome::Unchanged;
        }
        self.modified = now;
        match Config::load(&self.path) {
            Ok(c) => {
                self.current = c;
                ReloadOutcome::Reloaded
            }
            Err(e) => ReloadOutcome::Rejected(e),
        }
    }
}

fn mtime(path: &Path) -> Option<SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn empty_file_gives_defaults() {
        let c = Config::from_toml_str("").unwrap();
        assert_eq!(c, Config::default());
        assert_eq!(c.general.grace_seconds, 15);
        assert_eq!(c.general.enter_debounce_seconds, 3);
        assert_eq!(c.general.summary, SummaryMode::Repost, "held notifications come back after the game by default");
        assert!(c.games.exclude.iter().any(|e| e == "chrome.exe"));
    }

    #[test]
    fn default_template_round_trips() {
        assert_eq!(Config::from_toml_str(&default_toml()).unwrap(), Config::default());
    }

    #[test]
    fn spec_example_parses() {
        let text = r#"
            [general]
            default_mode = "hold_all"
            grace_seconds = 15
            enter_debounce_seconds = 3
            persist_held = false
            summary = "toast"

            [vip]
            apps = ["Health portal", "Pharmacy", "Phone Link"]
            keywords = ["Sam", "Dr. Lee"]

            [games]
            include = []
            exclude = ["chrome.exe", "msedge.exe", "firefox.exe", "vlc.exe", "mstsc.exe"]
            extra_roots = ['D:\Games']

            [[games.override]]
            exe = "Phasmophobia.exe"
            mode = "hold_all"

            [[games.override]]
            exe = "SkyrimSE.exe"
            mode = "vip_only"
            allow_apps = ["Discord"]
        "#;
        let c = Config::from_toml_str(text).unwrap();
        assert_eq!(c.vip.apps.len(), 3);
        assert_eq!(c.games.exclude.len(), 5, "an explicit list replaces the defaults");
        assert_eq!(c.games.overrides[1].mode, Mode::VipOnly);
        assert_eq!(c.games.overrides[1].allow_apps, vec!["Discord".to_owned()]);
        assert_eq!(c.games.overrides[0].allow_apps, Vec::<String>::new());
    }

    #[test]
    fn missing_fields_use_defaults() {
        let c = Config::from_toml_str("[general]\ngrace_seconds = 30\n").unwrap();
        assert_eq!(c.general.grace_seconds, 30);
        assert_eq!(c.general.enter_debounce_seconds, 3);
        assert_eq!(c.general.summary, SummaryMode::Repost, "held notifications come back after the game by default");
        assert_eq!(c.general.default_mode, Mode::HoldAll);
    }

    #[test]
    fn rejects_unknown_keys_and_bad_types() {
        assert!(matches!(Config::from_toml_str("[general]\ngrace_secs = 3\n"), Err(ConfigError::Parse(_))));
        assert!(matches!(Config::from_toml_str("[general]\ngrace_seconds = \"x\"\n"), Err(ConfigError::Parse(_))));
        assert!(matches!(Config::from_toml_str("[general]\ndefault_mode = \"loud\"\n"), Err(ConfigError::Parse(_))));
        assert!(matches!(Config::from_toml_str("this is not toml"), Err(ConfigError::Parse(_))));
    }

    #[test]
    fn rejects_out_of_range_values() {
        let err = Config::from_toml_str(
            "[general]\ngrace_seconds = 9999\nenter_debounce_seconds = 61\n[games]\ninclude = [\" \"]\nextra_roots = ['relative\\dir']\n",
        )
        .unwrap_err();
        let ConfigError::Invalid(problems) = err else { panic!("expected Invalid, got {err:?}") };
        assert_eq!(problems.len(), 4, "{problems:?}");
    }

    #[test]
    fn rejects_duplicate_overrides() {
        let text = "[[games.override]]\nexe = \"a.exe\"\nmode = \"hold_all\"\n[[games.override]]\nexe = \"A.EXE\"\nmode = \"allow_all\"\n";
        assert!(matches!(Config::from_toml_str(text), Err(ConfigError::Invalid(_))));
        let empty_allow = "[[games.override]]\nexe = \"a.exe\"\nmode = \"vip_only\"\nallow_apps = [\"  \"]\n";
        assert!(matches!(Config::from_toml_str(empty_allow), Err(ConfigError::Invalid(_))));
    }

    #[test]
    fn store_keeps_last_good_config() {
        let dir = std::env::temp_dir().join(format!("stnu-cfg-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("config.toml");
        std::fs::write(&path, "[general]\ngrace_seconds = 20\n").unwrap();

        let (mut store, err) = ConfigStore::open(path.clone());
        assert!(err.is_none());
        assert_eq!(store.config().general.grace_seconds, 20);
        assert!(matches!(store.poll(), ReloadOutcome::Unchanged));

        // Invalid edit: rejected, old value kept. (Sleep so the mtime changes on coarse filesystems.)
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&path, "[general]\ngrace_seconds = 99999\n").unwrap();
        bump_mtime(&path);
        assert!(matches!(store.poll(), ReloadOutcome::Rejected(_)));
        assert_eq!(store.config().general.grace_seconds, 20);

        // Valid edit: applied.
        std::fs::write(&path, "[general]\ngrace_seconds = 40\n").unwrap();
        bump_mtime(&path);
        assert!(matches!(store.poll(), ReloadOutcome::Reloaded));
        assert_eq!(store.config().general.grace_seconds, 40);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn missing_file_falls_back_to_defaults() {
        let (store, err) = ConfigStore::open(PathBuf::from(r"Z:\definitely\not\here\config.toml"));
        assert!(matches!(err, Some(ConfigError::Io { .. })));
        assert_eq!(store.config(), &Config::default());
    }

    /// Forces a distinct modified time so `poll` sees the change even when two
    /// writes land in the same filesystem timestamp tick.
    fn bump_mtime(path: &Path) {
        let f = std::fs::File::options().write(true).open(path).unwrap();
        let t = SystemTime::now() + std::time::Duration::from_secs(1 + u64::from(rand_tick()));
        f.set_modified(t).unwrap();
    }

    fn rand_tick() -> u8 {
        // Distinct per call without a rand dependency.
        use std::sync::atomic::{AtomicU8, Ordering};
        static N: AtomicU8 = AtomicU8::new(0);
        N.fetch_add(1, Ordering::Relaxed)
    }
}
