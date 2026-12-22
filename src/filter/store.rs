// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Held-notification store (spec §7.5).
//!
//! * In memory by default. With `persist_held = true` every change is also
//!   written to `%LOCALAPPDATA%\STNU\held.json` (written to a temp file, then
//!   renamed, so a crash mid-write can't corrupt it).
//! * Items older than 24 hours are purged.
//! * **Privacy:** text stays on this machine. Callers must log only app names
//!   and counts, never `title`/`body`.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// How long held items are kept.
pub const MAX_AGE: Duration = Duration::from_hours(24);
/// Maximum number of held notifications retained (oldest dropped first).
pub const MAX_ITEMS: usize = 500;

/// One held notification.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HeldNotification {
    pub app_name: String,
    pub aumid: String,
    pub title: String,
    pub body: String,
    /// When STNU held it (Unix milliseconds).
    pub held_at_ms: i64,
    /// Display name of the game that was running.
    pub game: String,
}

impl HeldNotification {
    /// Builds an item from toast text elements (first = title, rest = body).
    #[must_use]
    pub fn from_texts(app_name: &str, aumid: &str, texts: &[String], game: &str, held_at_ms: i64) -> Self {
        let title = texts.first().cloned().unwrap_or_default();
        let body = texts.iter().skip(1).cloned().collect::<Vec<_>>().join("\n");
        Self { app_name: app_name.to_owned(), aumid: aumid.to_owned(), title, body, held_at_ms, game: game.to_owned() }
    }
}

/// Current time in Unix milliseconds.
#[must_use]
pub fn now_ms() -> i64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| i64::try_from(d.as_millis()).unwrap_or(i64::MAX))
}

/// `%LOCALAPPDATA%\STNU\held.json`, if `LOCALAPPDATA` is set.
#[must_use]
pub fn default_path() -> Option<PathBuf> {
    std::env::var_os("LOCALAPPDATA").map(|d| PathBuf::from(d).join(crate::config::APP_DIR).join("held.json"))
}

/// The store.
#[derive(Debug, Default)]
pub struct HeldStore {
    items: Vec<HeldNotification>,
    /// Persistence target; `None` = memory only.
    path: Option<PathBuf>,
}

impl HeldStore {
    /// Memory-only store.
    #[must_use]
    pub fn in_memory() -> Self {
        Self::default()
    }

    /// Persistent store: loads `path` if it exists. A corrupt file is renamed
    /// to `held.json.bad` and the store starts empty (never fatal).
    #[must_use]
    pub fn persistent(path: PathBuf) -> Self {
        let items = match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).unwrap_or_else(|e| {
                tracing::warn!(file = %path.display(), error = %e, "held store unreadable; starting empty");
                let _ = std::fs::rename(&path, path.with_extension("json.bad"));
                Vec::new()
            }),
            Err(_) => Vec::new(),
        };
        Self { items, path: Some(path) }
    }

    /// Switches persistence on (`Some`) or off (`None`) without losing items.
    ///
    /// Turning persistence off deletes the previous file so notification text
    /// doesn't linger on disk. Turning it on merges any existing valid file
    /// with the current in-memory items (chronological order, deduplicated,
    /// capped at [`MAX_ITEMS`]).
    pub fn set_path(&mut self, path: Option<PathBuf>) {
        match (self.path.take(), path) {
            (Some(old), None) => {
                let _ = std::fs::remove_file(old);
            }
            (None, Some(new_path)) => {
                if let Ok(text) = std::fs::read_to_string(&new_path)
                    && let Ok(disk_items) = serde_json::from_str::<Vec<HeldNotification>>(&text)
                {
                    let mut merged = disk_items;
                    for item in self.items.drain(..) {
                        if !merged.contains(&item) {
                            merged.push(item);
                        }
                    }
                    merged.sort_by_key(|i| i.held_at_ms);
                    cap_items(&mut merged);
                    self.items = merged;
                }
                self.path = Some(new_path);
                self.save();
            }
            (old, Some(new_path)) => {
                if let Some(old_path) = old
                    && old_path != new_path
                {
                    let _ = std::fs::remove_file(old_path);
                }
                self.path = Some(new_path);
                self.save();
            }
            (None, None) => {}
        }
    }

    /// Adds an item (dropping the oldest if over [`MAX_ITEMS`], and saving when persistent).
    pub fn push(&mut self, item: HeldNotification) {
        self.items.push(item);
        cap_items(&mut self.items);
        self.save();
    }

    /// Removes items held before `now_ms - max_age`. Returns how many were removed.
    pub fn purge(&mut self, now_ms: i64, max_age: Duration) -> usize {
        let cutoff = now_ms.saturating_sub(i64::try_from(max_age.as_millis()).unwrap_or(i64::MAX));
        let before = self.items.len();
        self.items.retain(|i| i.held_at_ms >= cutoff);
        let removed = before - self.items.len();
        if removed > 0 {
            self.save();
        }
        removed
    }

    /// All items, oldest first.
    #[must_use]
    pub fn items(&self) -> &[HeldNotification] {
        &self.items
    }

    /// True if nothing is held.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    /// Number of items.
    #[must_use]
    pub fn len(&self) -> usize {
        self.items.len()
    }

    /// Per-app counts for items held at or after `since_ms`, most first, then by name.
    #[must_use]
    pub fn counts_since(&self, since_ms: i64) -> Vec<(String, usize)> {
        let mut map: BTreeMap<&str, usize> = BTreeMap::new();
        for i in self.items.iter().filter(|i| i.held_at_ms >= since_ms) {
            *map.entry(i.app_name.as_str()).or_default() += 1;
        }
        let mut v: Vec<(String, usize)> = map.into_iter().map(|(k, n)| (k.to_owned(), n)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v
    }

    /// Deletes everything.
    pub fn clear(&mut self) {
        self.items.clear();
        self.save();
    }

    fn save(&self) {
        let Some(path) = &self.path else { return };
        if let Err(e) = write_atomic(path, &self.items) {
            tracing::warn!(file = %path.display(), error = %e, "could not save held notifications");
        }
    }
}

fn cap_items(items: &mut Vec<HeldNotification>) {
    if items.len() > MAX_ITEMS {
        let excess = items.len() - MAX_ITEMS;
        items.drain(..excess);
    }
}

fn write_atomic(path: &Path, items: &[HeldNotification]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(items).map_err(std::io::Error::other)?)?;
    std::fs::rename(&tmp, path)
}

/// "Discord (3) · Outlook (2)".
#[must_use]
pub fn format_counts(counts: &[(String, usize)]) -> String {
    counts.iter().map(|(a, n)| format!("{a} ({n})")).collect::<Vec<_>>().join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn item(app: &str, at: i64) -> HeldNotification {
        HeldNotification::from_texts(app, "", &["Title".into(), "line 1".into(), "line 2".into()], "Doom", at)
    }

    #[test]
    fn title_and_body_split() {
        let i = item("Discord", 0);
        assert_eq!((i.title.as_str(), i.body.as_str()), ("Title", "line 1\nline 2"));
        let empty = HeldNotification::from_texts("X", "", &[], "g", 0);
        assert_eq!((empty.title.as_str(), empty.body.as_str()), ("", ""));
    }

    #[test]
    fn counts_and_format() {
        let mut s = HeldStore::in_memory();
        for (app, at) in [("Outlook", 10), ("Discord", 11), ("Discord", 12), ("Windows Update", 13), ("Discord", 5)] {
            s.push(item(app, at));
        }
        let c = s.counts_since(10);
        assert_eq!(c, vec![("Discord".into(), 2), ("Outlook".into(), 1), ("Windows Update".into(), 1)]);
        assert_eq!(format_counts(&c), "Discord (2) · Outlook (1) · Windows Update (1)");
    }

    #[test]
    fn purge_removes_old_items() {
        let day = i64::try_from(MAX_AGE.as_millis()).unwrap();
        let mut s = HeldStore::in_memory();
        s.push(item("Old", 0));
        s.push(item("New", day + 5));
        assert_eq!(s.purge(day + 10, MAX_AGE), 1);
        assert_eq!(s.items()[0].app_name, "New");
        assert_eq!(s.purge(day + 10, MAX_AGE), 0);
    }

    #[test]
    fn persistence_round_trip_and_corrupt_file() {
        let dir = std::env::temp_dir().join(format!("stnu-held-test-{}", std::process::id()));
        let path = dir.join("held.json");
        let _ = std::fs::remove_dir_all(&dir);

        let mut s = HeldStore::persistent(path.clone());
        assert_eq!(s.len(), 0);
        s.push(item("Discord", 42));
        drop(s);

        let s = HeldStore::persistent(path.clone());
        assert_eq!(s.items(), &[item("Discord", 42)]);

        std::fs::write(&path, "{ not json").unwrap();
        let s = HeldStore::persistent(path.clone());
        assert_eq!(s.len(), 0);
        assert!(path.with_extension("json.bad").exists(), "corrupt file kept aside for inspection");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn caps_items_at_max() {
        let mut s = HeldStore::in_memory();
        for i in 0..i64::try_from(MAX_ITEMS + 25).unwrap() {
            s.push(item("App", i));
        }
        assert_eq!(s.len(), MAX_ITEMS);
        assert_eq!(s.items()[0].held_at_ms, 25);
        assert_eq!(s.items()[MAX_ITEMS - 1].held_at_ms, i64::try_from(MAX_ITEMS + 24).unwrap());
    }

    #[test]
    fn set_path_removes_file_when_disabled_and_merges_when_enabled() {
        let dir = std::env::temp_dir().join(format!("stnu-held-toggle-{}", std::process::id()));
        let path = dir.join("held.json");
        let _ = std::fs::remove_dir_all(&dir);

        // Save one item on disk, then toggle persistence off -> file removed.
        let mut s = HeldStore::persistent(path.clone());
        s.push(item("Disk", 10));
        assert!(path.exists());
        s.set_path(None);
        assert!(!path.exists(), "turning persist_held off deletes held.json");
        assert_eq!(s.len(), 1, "in-memory items kept");

        // Pre-populate disk file and switch an in-memory store onto it -> merged.
        write_atomic(&path, &[item("Older", 5), item("Same", 15)]).unwrap();
        let mut m = HeldStore::in_memory();
        m.push(item("Same", 15));
        m.push(item("Newer", 20));
        m.set_path(Some(path.clone()));
        let times: Vec<i64> = m.items().iter().map(|i| i.held_at_ms).collect();
        assert_eq!(times, vec![5, 15, 20]);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
