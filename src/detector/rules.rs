// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Manual include / exclude lists (spec §5.1 signals A and X) and path helpers.
//!
//! An entry is either an **exe name** (`"vlc.exe"`), which matches that file name
//! anywhere, or a **full path** (contains `\` or `/`), which matches exactly that
//! file. Matching ignores case and slash direction.

/// Normalises a Windows path for comparison: backslashes, lower case, no
/// trailing separator, `\\?\` prefix removed.
#[must_use]
pub fn normalize_path(p: &str) -> String {
    let mut s = p.trim().replace('/', "\\").to_lowercase();
    if let Some(rest) = s.strip_prefix(r"\\?\") {
        s = rest.to_owned();
    }
    while s.len() > 3 && s.ends_with('\\') {
        s.pop();
    }
    s
}

/// File name part of a path (`C:\x\Game.exe` → `Game.exe`).
#[must_use]
pub fn file_name(p: &str) -> &str {
    p.rsplit(['\\', '/']).next().unwrap_or(p)
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Pattern {
    Name(String),
    Path(String),
}

impl Pattern {
    fn parse(entry: &str) -> Self {
        if entry.contains(['\\', '/']) { Self::Path(normalize_path(entry)) } else { Self::Name(entry.trim().to_lowercase()) }
    }

    fn matches(&self, exe_path: &str) -> bool {
        match self {
            Self::Name(n) => file_name(exe_path).to_lowercase() == *n,
            Self::Path(p) => normalize_path(exe_path) == *p,
        }
    }
}

/// Compiled include + exclude lists.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ExeRules {
    include: Vec<Pattern>,
    exclude: Vec<Pattern>,
}

impl ExeRules {
    /// Builds rules from config lists.
    #[must_use]
    pub fn new(include: &[String], exclude: &[String]) -> Self {
        Self {
            include: include.iter().map(|e| Pattern::parse(e)).collect(),
            exclude: exclude.iter().map(|e| Pattern::parse(e)).collect(),
        }
    }

    /// Signal A: exe is on the include list.
    #[must_use]
    pub fn is_included(&self, exe_path: &str) -> bool {
        self.include.iter().any(|p| p.matches(exe_path))
    }

    /// Signal X (veto): exe is on the exclude list.
    #[must_use]
    pub fn is_excluded(&self, exe_path: &str) -> bool {
        self.exclude.iter().any(|p| p.matches(exe_path))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_paths() {
        assert_eq!(normalize_path(r"C:/Games/Doom/"), r"c:\games\doom");
        assert_eq!(normalize_path(r"\\?\D:\SteamLibrary\"), r"d:\steamlibrary");
        assert_eq!(normalize_path(r"C:\"), r"c:\");
    }

    #[test]
    fn file_name_works_with_both_slashes() {
        assert_eq!(file_name(r"C:\a\b\Game.exe"), "Game.exe");
        assert_eq!(file_name("C:/a/Game.exe"), "Game.exe");
        assert_eq!(file_name("Game.exe"), "Game.exe");
    }

    #[test]
    fn name_and_path_patterns() {
        let r = ExeRules::new(
            &["Phasmophobia.exe".into(), r"D:\Emu\retroarch.exe".into()],
            &["CHROME.EXE".into()],
        );
        assert!(r.is_included(r"C:\Steam\steamapps\common\Phasmophobia\phasmophobia.exe"));
        assert!(r.is_included("d:/emu/RetroArch.exe"));
        assert!(!r.is_included(r"C:\Other\retroarch.exe"), "path entries match that exact file only");
        assert!(r.is_excluded(r"C:\Program Files\Google\Chrome\Application\chrome.exe"));
        assert!(!r.is_excluded(r"C:\Games\notchrome.exe"));
    }
}
