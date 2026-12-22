// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Edits `config.toml` for the tray's "Add current app to games" and "Exclude
//! current app" (spec §8.2), keeping the user's comments and layout
//! (`toml_edit`). Pure text-in/text-out plus a small file wrapper.

use std::path::Path;

use anyhow::{Context, Result, bail};
use toml_edit::{Array, DocumentMut, Item, Table, value};

/// Which list to add an exe to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum GameList {
    Include,
    Exclude,
}

impl GameList {
    fn key(self) -> &'static str {
        match self {
            Self::Include => "include",
            Self::Exclude => "exclude",
        }
    }
    fn other(self) -> Self {
        match self {
            Self::Include => Self::Exclude,
            Self::Exclude => Self::Include,
        }
    }
}

/// Adds `exe` to `[games].<list>` (if not already there, case-insensitive) and
/// removes it from the opposite list. Returns the new text.
///
/// # Errors
/// If the text is not valid TOML, or `games`/the list has an unexpected type.
pub fn add_exe(text: &str, list: GameList, exe: &str) -> Result<String> {
    let exe = exe.trim();
    if exe.is_empty() {
        bail!("empty exe name");
    }
    let mut doc: DocumentMut = text.parse().context("config is not valid TOML")?;
    if !doc.contains_key("games") {
        doc.insert("games", Item::Table(Table::new()));
    }
    let games = doc["games"].as_table_mut().context("[games] is not a table")?;

    // When adding to `exclude` for the first time, start from the built-in
    // defaults so the user doesn't silently lose them (an explicit list replaces them).
    if !games.contains_key(list.key()) {
        let mut arr = Array::new();
        if list == GameList::Exclude {
            for d in crate::config::DEFAULT_EXCLUDES {
                arr.push(*d);
            }
        }
        games.insert(list.key(), value(arr));
    }
    let target = games[list.key()].as_array_mut().with_context(|| format!("games.{} is not a list", list.key()))?;
    if !target.iter().any(|v| v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(exe))) {
        target.push(exe);
    }

    if let Some(other) = games.get_mut(list.other().key()).and_then(Item::as_array_mut) {
        other.retain(|v| !v.as_str().is_some_and(|s| s.eq_ignore_ascii_case(exe)));
    }
    Ok(doc.to_string())
}

/// File wrapper: creates the default config if missing, edits it, validates the
/// result, then writes it atomically (temp file + rename). The running app picks
/// it up via hot reload.
///
/// # Errors
/// I/O errors, invalid TOML, or a result that fails validation.
pub fn add_exe_to_file(path: &Path, list: GameList, exe: &str) -> Result<()> {
    crate::config::ensure_exists(path).with_context(|| format!("creating {}", path.display()))?;
    let text = std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))?;
    let new_text = add_exe(&text, list, exe)?;
    crate::config::Config::from_toml_str(&new_text).context("edited config would be invalid")?;
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, new_text).with_context(|| format!("writing {}", tmp.display()))?;
    if let Err(e) = std::fs::rename(&tmp, path) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e).with_context(|| format!("replacing {}", path.display()));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::Config;

    #[test]
    fn adds_to_include_and_keeps_comments() {
        let text = "# my settings\n[games]\ninclude = [\"a.exe\"] # mine\nexclude = [\"Game.exe\", \"vlc.exe\"]\n";
        let out = add_exe(text, GameList::Include, "Game.exe").unwrap();
        assert!(out.contains("# my settings") && out.contains("# mine"), "{out}");
        let c = Config::from_toml_str(&out).unwrap();
        assert_eq!(c.games.include, vec!["a.exe".to_owned(), "Game.exe".to_owned()]);
        assert_eq!(c.games.exclude, vec!["vlc.exe".to_owned()], "moved out of exclude");
    }

    #[test]
    fn no_duplicates_case_insensitive() {
        let out = add_exe("[games]\ninclude = [\"game.exe\"]\n", GameList::Include, "GAME.EXE").unwrap();
        assert_eq!(Config::from_toml_str(&out).unwrap().games.include, vec!["game.exe".to_owned()]);
    }

    #[test]
    fn creates_missing_sections_and_keeps_default_excludes() {
        let out = add_exe("", GameList::Exclude, "Spotify.exe").unwrap();
        let c = Config::from_toml_str(&out).unwrap();
        assert!(c.games.exclude.iter().any(|e| e == "chrome.exe"), "defaults preserved");
        assert!(c.games.exclude.iter().any(|e| e == "Spotify.exe"));
        let out = add_exe("[general]\ngrace_seconds = 20\n", GameList::Include, "x.exe").unwrap();
        let c = Config::from_toml_str(&out).unwrap();
        assert_eq!((c.general.grace_seconds, c.games.include.len()), (20, 1));
    }

    #[test]
    fn works_on_the_default_template() {
        let out = add_exe(&crate::config::default_toml(), GameList::Include, "Doom.exe").unwrap();
        assert_eq!(Config::from_toml_str(&out).unwrap().games.include, vec!["Doom.exe".to_owned()]);
    }

    #[test]
    fn errors() {
        assert!(add_exe("not = = toml", GameList::Include, "a.exe").is_err());
        assert!(add_exe("games = 5", GameList::Include, "a.exe").is_err());
        assert!(add_exe("[games]\ninclude = 3\n", GameList::Include, "a.exe").is_err());
        assert!(add_exe("", GameList::Include, "  ").is_err());
    }
}
