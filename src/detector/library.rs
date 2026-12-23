// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Game library discovery (signal B).
//!
//! Builds a list of folders that contain installed games (Steam, GOG, Epic,
//! Xbox, user-configured). An exe inside any of them counts as a game.
//!
//! All parsing is pure and unit-tested. Reading the registry and file system
//! goes through the [`LibraryEnv`] trait; [`WindowsLibraryEnv`] is the real
//! implementation. A missing or malformed launcher is logged and skipped.

use std::io;
use std::path::{Path, PathBuf};

use super::rules::normalize_path;

/// Where discovery reads from. Implemented for real Windows and for tests.
pub trait LibraryEnv {
    /// `HKCU\Software\Valve\Steam\SteamPath`.
    fn steam_path(&self) -> Option<PathBuf>;
    /// `path` values under `HKLM\SOFTWARE\WOW6432Node\GOG.com\Games\*`.
    fn gog_game_paths(&self) -> Vec<PathBuf>;
    /// `%ProgramData%\Epic\EpicGamesLauncher\Data\Manifests`.
    fn epic_manifest_dir(&self) -> Option<PathBuf>;
    /// Candidate Xbox / Game Pass roots (e.g. `C:\XboxGames`) that exist.
    fn xbox_roots(&self) -> Vec<PathBuf>;
    /// Reads a text file.
    ///
    /// # Errors
    /// I/O errors.
    fn read_to_string(&self, path: &Path) -> io::Result<String>;
    /// Lists files in `dir` with the given extension (no dot, case-insensitive).
    ///
    /// # Errors
    /// I/O errors.
    fn list_files(&self, dir: &Path, ext: &str) -> io::Result<Vec<PathBuf>>;
}

/// Which launcher a root came from (for logs and the `roots` command).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    Steam,
    Gog,
    Epic,
    Xbox,
    User,
}

/// One game root folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GameRoot {
    pub source: Source,
    pub path: PathBuf,
    normalized: String,
}

/// The set of discovered roots, with a prefix matcher.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct GameRoots {
    roots: Vec<GameRoot>,
}

impl GameRoots {
    /// Adds a root (duplicates are ignored).
    pub fn add(&mut self, source: Source, path: PathBuf) {
        let normalized = normalize_path(&path.to_string_lossy());
        if normalized.len() <= 3 {
            // Never treat a whole drive (e.g. "c:\") as a game library.
            tracing::warn!(path = %path.display(), "ignoring game root that is a drive root");
            return;
        }
        if !self.roots.iter().any(|r| r.normalized == normalized) {
            self.roots.push(GameRoot { source, path, normalized });
        }
    }

    /// Signal B: is this exe inside any root? (component-aware prefix match)
    #[must_use]
    pub fn contains(&self, exe_path: &str) -> bool {
        let exe = normalize_path(exe_path);
        self.roots.iter().any(|r| {
            exe.len() > r.normalized.len()
                && exe.starts_with(&r.normalized)
                && exe.as_bytes()[r.normalized.len()] == b'\\'
        })
    }

    /// All roots.
    #[must_use]
    pub fn roots(&self) -> &[GameRoot] {
        &self.roots
    }

    /// Number of roots.
    #[must_use]
    pub fn len(&self) -> usize {
        self.roots.len()
    }

    /// True if no roots were found.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.roots.is_empty()
    }
}

/// Discovers every root. Never fails: problems are logged and skipped.
pub fn discover(env: &dyn LibraryEnv, extra_roots: &[PathBuf]) -> GameRoots {
    let mut roots = GameRoots::default();

    // Steam
    match env.steam_path() {
        None => tracing::info!("Steam not found (no SteamPath registry value)"),
        Some(steam) => {
            let mut libraries = vec![steam.clone()];
            let vdf = steam.join("steamapps").join("libraryfolders.vdf");
            match env.read_to_string(&vdf) {
                Ok(text) => match parse_libraryfolders(&text) {
                    Ok(paths) => libraries.extend(paths),
                    Err(e) => {
                        tracing::warn!(file = %vdf.display(), error = %e, "malformed libraryfolders.vdf; using Steam folder only");
                    }
                },
                Err(e) => {
                    tracing::warn!(file = %vdf.display(), error = %e, "cannot read libraryfolders.vdf; using Steam folder only");
                }
            }
            for lib in libraries {
                roots.add(Source::Steam, lib.join("steamapps").join("common"));
            }
        }
    }

    // GOG
    for p in env.gog_game_paths() {
        roots.add(Source::Gog, p);
    }

    // Epic
    if let Some(dir) = env.epic_manifest_dir() {
        match env.list_files(&dir, "item") {
            Ok(files) => {
                for f in files {
                    match env.read_to_string(&f).map_err(|e| e.to_string()).and_then(|t| parse_epic_item(&t)) {
                        Ok(Some(p)) => roots.add(Source::Epic, p),
                        Ok(None) => tracing::debug!(file = %f.display(), "Epic manifest has no InstallLocation"),
                        Err(e) => tracing::warn!(file = %f.display(), error = %e, "skipping malformed Epic manifest"),
                    }
                }
            }
            Err(e) => tracing::info!(dir = %dir.display(), error = %e, "Epic manifests not available"),
        }
    }

    // Xbox / Game Pass
    for p in env.xbox_roots() {
        roots.add(Source::Xbox, p);
    }

    // User
    for p in extra_roots {
        roots.add(Source::User, p.clone());
    }

    tracing::info!(count = roots.len(), "game library roots discovered");
    roots
}

// ---------------------------------------------------------------------------
// Steam VDF (KeyValues) parsing
// ---------------------------------------------------------------------------

/// A parsed VDF value: either a string or a nested block of key/value pairs.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Vdf {
    Str(String),
    Block(Vec<(String, Vdf)>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Tok {
    Str(String),
    Open,
    Close,
}

fn tokenize(text: &str) -> Result<Vec<Tok>, String> {
    let mut toks = Vec::new();
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            c if c.is_whitespace() => {}
            '{' => toks.push(Tok::Open),
            '}' => toks.push(Tok::Close),
            '/' if chars.peek() == Some(&'/') => {
                // line comment
                for c in chars.by_ref() {
                    if c == '\n' {
                        break;
                    }
                }
            }
            '"' => {
                let mut s = String::new();
                loop {
                    match chars.next() {
                        None => return Err("unterminated string".into()),
                        Some('"') => break,
                        Some('\\') => match chars.next() {
                            Some('n') => s.push('\n'),
                            Some('t') => s.push('\t'),
                            Some(other) => s.push(other), // \\ and \" and anything else
                            None => return Err("unterminated escape".into()),
                        },
                        Some(other) => s.push(other),
                    }
                }
                toks.push(Tok::Str(s));
            }
            other => {
                // Unquoted token (allowed by KeyValues); read until whitespace/brace.
                let mut s = String::from(other);
                while let Some(&n) = chars.peek() {
                    if n.is_whitespace() || n == '{' || n == '}' || n == '"' {
                        break;
                    }
                    s.push(n);
                    chars.next();
                }
                toks.push(Tok::Str(s));
            }
        }
    }
    Ok(toks)
}

/// Maximum nesting depth allowed in a VDF file (guards against stack overflow).
const MAX_VDF_DEPTH: usize = 32;

fn parse_block(toks: &[Tok], pos: &mut usize, top_level: bool, depth: usize) -> Result<Vec<(String, Vdf)>, String> {
    if depth > MAX_VDF_DEPTH {
        return Err("VDF nesting too deep".into());
    }
    let mut items = Vec::new();
    loop {
        match toks.get(*pos) {
            None if top_level => return Ok(items),
            None => return Err("missing '}'".into()),
            Some(Tok::Close) if !top_level => {
                *pos += 1;
                return Ok(items);
            }
            Some(Tok::Close) => return Err("unexpected '}'".into()),
            Some(Tok::Open) => return Err("unexpected '{' (expected a key)".into()),
            Some(Tok::Str(key)) => {
                let key = key.clone();
                *pos += 1;
                match toks.get(*pos) {
                    Some(Tok::Str(v)) => {
                        items.push((key, Vdf::Str(v.clone())));
                        *pos += 1;
                    }
                    Some(Tok::Open) => {
                        *pos += 1;
                        let block = parse_block(toks, pos, false, depth + 1)?;
                        items.push((key, Vdf::Block(block)));
                    }
                    _ => return Err(format!("key {key:?} has no value")),
                }
            }
        }
    }
}

fn parse_vdf(text: &str) -> Result<Vec<(String, Vdf)>, String> {
    let toks = tokenize(text)?;
    let mut pos = 0;
    parse_block(&toks, &mut pos, true, 0)
}

/// Extracts library folder paths from `libraryfolders.vdf`.
///
/// Supports the current format (`"0" { "path" "..." }`) and the legacy one
/// (`"1" "D:\\SteamLibrary"`).
///
/// # Errors
/// A message if the text is not valid VDF or has no `libraryfolders` block.
pub fn parse_libraryfolders(text: &str) -> Result<Vec<PathBuf>, String> {
    let root = parse_vdf(text)?;
    let folders =
        root.iter().find(|(k, _)| k.eq_ignore_ascii_case("libraryfolders")).ok_or("no \"libraryfolders\" block")?;
    let Vdf::Block(entries) = &folders.1 else {
        return Err("\"libraryfolders\" is not a block".into());
    };
    let mut out = Vec::new();
    for (key, value) in entries {
        // Library entries have numeric keys; skip metadata like "contentstatsid".
        if !key.chars().all(|c| c.is_ascii_digit()) {
            continue;
        }
        match value {
            Vdf::Str(path) => out.push(PathBuf::from(path)),
            Vdf::Block(fields) => {
                if let Some((_, Vdf::Str(path))) = fields.iter().find(|(k, _)| k.eq_ignore_ascii_case("path")) {
                    out.push(PathBuf::from(path));
                }
            }
        }
    }
    Ok(out)
}

/// Reads `InstallLocation` from an Epic `.item` manifest (JSON).
///
/// # Errors
/// A message if the JSON is malformed.
pub fn parse_epic_item(text: &str) -> Result<Option<PathBuf>, String> {
    let v: serde_json::Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    Ok(v.get("InstallLocation").and_then(|x| x.as_str()).filter(|s| !s.trim().is_empty()).map(PathBuf::from))
}

// ---------------------------------------------------------------------------
// Real Windows environment
// ---------------------------------------------------------------------------

/// Reads the real registry and file system.
#[cfg(windows)]
#[derive(Debug, Default, Clone, Copy)]
pub struct WindowsLibraryEnv;

#[cfg(windows)]
impl LibraryEnv for WindowsLibraryEnv {
    fn steam_path(&self) -> Option<PathBuf> {
        // Steam stores this with forward slashes ("c:/program files (x86)/steam").
        crate::platform::registry::read_string(
            crate::platform::registry::Hive::CurrentUser,
            r"Software\Valve\Steam",
            "SteamPath",
        )
        .map(|p| PathBuf::from(p.replace('/', "\\")))
    }

    fn gog_game_paths(&self) -> Vec<PathBuf> {
        use crate::platform::registry::{Hive, read_string, subkeys};
        let base = r"SOFTWARE\WOW6432Node\GOG.com\Games";
        subkeys(Hive::LocalMachine, base)
            .into_iter()
            .filter_map(|k| read_string(Hive::LocalMachine, &format!(r"{base}\{k}"), "path"))
            .map(PathBuf::from)
            .collect()
    }

    fn epic_manifest_dir(&self) -> Option<PathBuf> {
        let pd = std::env::var_os("ProgramData")?;
        Some(PathBuf::from(pd).join(r"Epic\EpicGamesLauncher\Data\Manifests"))
    }

    fn xbox_roots(&self) -> Vec<PathBuf> {
        crate::platform::fixed_drive_letters()
            .into_iter()
            .map(|d| PathBuf::from(format!(r"{d}:\XboxGames")))
            .filter(|p| p.is_dir())
            .collect()
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        std::fs::read_to_string(path)
    }

    fn list_files(&self, dir: &Path, ext: &str) -> io::Result<Vec<PathBuf>> {
        let mut out = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let p = entry?.path();
            if p.is_file() && p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)) {
                out.push(p);
            }
        }
        Ok(out)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    const VDF_NEW: &str = r#"
"libraryfolders"
{
	"contentstatsid"		"-123456789"
	"0"
	{
		"path"		"C:\\Program Files (x86)\\Steam"
		"label"		""
		"apps"
		{
			"228980"		"441256128"
		}
	}
	"1"
	{
		"path"		"D:\\SteamLibrary"
		"apps" { "1172470" "1234" }
	}
}
"#;

    const VDF_OLD: &str = r#"
"LibraryFolders"
{
	"TimeNextStatsReport"		"1600000000"
	"ContentStatsID"		"-42"
	"1"		"E:\\Games\\Steam"
}
"#;

    #[test]
    fn parses_current_vdf_format() {
        let p = parse_libraryfolders(VDF_NEW).unwrap();
        assert_eq!(p, vec![PathBuf::from(r"C:\Program Files (x86)\Steam"), PathBuf::from(r"D:\SteamLibrary")]);
    }

    #[test]
    fn parses_legacy_vdf_format() {
        assert_eq!(parse_libraryfolders(VDF_OLD).unwrap(), vec![PathBuf::from(r"E:\Games\Steam")]);
    }

    #[test]
    fn vdf_comments_and_unquoted_tokens() {
        let text = "// comment\nlibraryfolders { 0 { path \"F:\\\\Lib\" } }";
        assert_eq!(parse_libraryfolders(text).unwrap(), vec![PathBuf::from(r"F:\Lib")]);
    }

    #[test]
    fn malformed_vdf_is_an_error_not_a_panic() {
        assert!(parse_libraryfolders("\"libraryfolders\" { \"0\" { \"path\" ").is_err());
        assert!(parse_libraryfolders("\"libraryfolders\" { \"0\" { \"path\" \"x\" }").is_err());
        assert!(parse_libraryfolders("}").is_err());
        assert!(parse_libraryfolders("\"something_else\" { }").is_err());
        assert!(parse_libraryfolders("\"unterminated").is_err());
        assert_eq!(parse_libraryfolders("").unwrap_err(), "no \"libraryfolders\" block");
    }

    #[test]
    fn deeply_nested_vdf_returns_error() {
        use std::fmt::Write as _;
        let mut s = String::new();
        for i in 0..=MAX_VDF_DEPTH + 10 {
            let _ = write!(s, "\"k{i}\" {{ ");
        }
        for _ in 0..=MAX_VDF_DEPTH + 10 {
            s.push_str("} ");
        }
        assert_eq!(parse_libraryfolders(&s).unwrap_err(), "VDF nesting too deep");
    }

    #[test]
    fn parses_epic_items() {
        let ok = r#"{"FormatVersion":0,"DisplayName":"Fortnite","InstallLocation":"C:\\Program Files\\Epic Games\\Fortnite"}"#;
        assert_eq!(parse_epic_item(ok).unwrap(), Some(PathBuf::from(r"C:\Program Files\Epic Games\Fortnite")));
        assert_eq!(parse_epic_item(r#"{"DisplayName":"x"}"#).unwrap(), None);
        assert_eq!(parse_epic_item(r#"{"InstallLocation":"  "}"#).unwrap(), None);
        assert!(parse_epic_item("{not json").is_err());
    }

    #[test]
    fn roots_match_by_path_component() {
        let mut r = GameRoots::default();
        r.add(Source::Steam, PathBuf::from(r"D:\SteamLibrary\steamapps\common"));
        assert!(r.contains(r"d:\steamlibrary\steamapps\common\Doom\DOOMx64.exe"));
        assert!(r.contains("D:/SteamLibrary/steamapps/common/Doom/DOOMx64.exe"));
        assert!(!r.contains(r"D:\SteamLibrary\steamapps\commonX\evil.exe"), "must not match a sibling folder");
        assert!(!r.contains(r"D:\SteamLibrary\steamapps\common"), "the root itself is not an exe inside it");
        assert!(!r.contains(r"C:\Program Files\Google\Chrome\chrome.exe"));
    }

    #[test]
    fn drive_roots_and_duplicates_are_ignored() {
        let mut r = GameRoots::default();
        r.add(Source::User, PathBuf::from(r"C:\"));
        r.add(Source::User, PathBuf::from(r"D:\Games"));
        r.add(Source::User, PathBuf::from(r"d:/games/"));
        assert_eq!(r.len(), 1);
    }

    /// In-memory fake for `discover`.
    #[derive(Default)]
    struct FakeEnv {
        steam: Option<PathBuf>,
        gog: Vec<PathBuf>,
        epic_dir: Option<PathBuf>,
        xbox: Vec<PathBuf>,
        files: HashMap<PathBuf, String>,
    }

    impl LibraryEnv for FakeEnv {
        fn steam_path(&self) -> Option<PathBuf> {
            self.steam.clone()
        }
        fn gog_game_paths(&self) -> Vec<PathBuf> {
            self.gog.clone()
        }
        fn epic_manifest_dir(&self) -> Option<PathBuf> {
            self.epic_dir.clone()
        }
        fn xbox_roots(&self) -> Vec<PathBuf> {
            self.xbox.clone()
        }
        fn read_to_string(&self, path: &Path) -> io::Result<String> {
            self.files.get(path).cloned().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "missing"))
        }
        fn list_files(&self, dir: &Path, ext: &str) -> io::Result<Vec<PathBuf>> {
            let mut v: Vec<PathBuf> = self
                .files
                .keys()
                .filter(|p| p.parent() == Some(dir) && p.extension().is_some_and(|e| e.eq_ignore_ascii_case(ext)))
                .cloned()
                .collect();
            v.sort();
            Ok(v)
        }
    }

    #[test]
    fn discovers_all_sources_and_skips_bad_files() {
        let steam = PathBuf::from(r"C:\Steam");
        let epic = PathBuf::from(r"C:\ProgramData\Epic\Manifests");
        let mut env = FakeEnv {
            steam: Some(steam.clone()),
            gog: vec![PathBuf::from(r"C:\GOG Games\Daggerfall Unity")],
            epic_dir: Some(epic.clone()),
            xbox: vec![PathBuf::from(r"C:\XboxGames")],
            ..FakeEnv::default()
        };
        env.files.insert(steam.join(r"steamapps\libraryfolders.vdf"), VDF_NEW.to_owned());
        env.files.insert(epic.join("a.item"), r#"{"InstallLocation":"E:\\Epic\\Game"}"#.to_owned());
        env.files.insert(epic.join("b.item"), "{broken".to_owned());

        let roots = discover(&env, &[PathBuf::from(r"D:\Games")]);
        assert!(roots.contains(r"C:\Steam\steamapps\common\X\x.exe"));
        assert!(roots.contains(r"C:\Program Files (x86)\Steam\steamapps\common\Y\y.exe"));
        assert!(roots.contains(r"D:\SteamLibrary\steamapps\common\Z\z.exe"));
        assert!(roots.contains(r"C:\GOG Games\Daggerfall Unity\DaggerfallUnity.exe"));
        assert!(roots.contains(r"E:\Epic\Game\Bin\game.exe"));
        assert!(roots.contains(r"C:\XboxGames\Halo\Content\halo.exe"));
        assert!(roots.contains(r"D:\Games\Old\old.exe"));
        assert!(!roots.contains(r"C:\Steam\steam.exe"), "the Steam client itself is not a game");
        assert_eq!(roots.len(), 7);
    }

    #[test]
    fn missing_launchers_and_files_never_crash() {
        let env = FakeEnv { steam: Some(PathBuf::from(r"C:\Steam")), ..FakeEnv::default() };
        let roots = discover(&env, &[]);
        // vdf missing → falls back to the Steam folder's own library.
        assert_eq!(roots.len(), 1);
        assert!(discover(&FakeEnv::default(), &[]).is_empty());
    }
}
