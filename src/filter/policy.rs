// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Notification policy. Pure logic.
//!
//! First match wins:
//! 1. this app's own toasts → Allow
//! 2. global VIP apps (AUMID or display name, case-insensitive) → Allow
//! 3. global VIP keywords (substring of title + body, case-insensitive) → Allow
//! 4. per-game override for the current game: its `allow_apps`, then its mode
//! 5. default mode
//!
//! Modes: `hold_all` and `vip_only` hold; `allow_all` allows.

use crate::config::{Config, Mode};
use crate::detector::rules::{file_name, normalize_path};

/// The parts of a notification the policy looks at.
#[derive(Debug, Clone, Copy)]
pub struct Notice<'a> {
    pub app_name: &'a str,
    pub aumid: &'a str,
    /// Text elements: title first, then body lines.
    pub texts: &'a [String],
}

/// Why a notification was allowed (for logs; never includes notification text).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AllowReason {
    OwnApp,
    VipApp,
    VipKeyword,
    GameAllowApp,
    ModeAllowAll,
}

/// The policy's answer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    Allow(AllowReason),
    Hold,
}

#[derive(Debug, Clone)]
struct Override {
    /// Lower-cased exe name, or a normalised full path if the entry had a separator.
    exe: String,
    is_path: bool,
    mode: Mode,
    allow_apps: Vec<String>,
}

/// Compiled policy (lower-cased once, so `decide` is cheap).
#[derive(Debug, Clone)]
pub struct Policy {
    own_aumid: Option<String>,
    vip_apps: Vec<String>,
    vip_keywords: Vec<String>,
    overrides: Vec<Override>,
    default_mode: Mode,
}

impl Policy {
    /// Builds the policy from config. `own_aumid` is this app's AUMID when it
    /// has package identity.
    #[must_use]
    pub fn new(cfg: &Config, own_aumid: Option<&str>) -> Self {
        let lower =
            |v: &[String]| v.iter().map(|s| s.trim().to_lowercase()).filter(|s| !s.is_empty()).collect::<Vec<_>>();
        Self {
            own_aumid: own_aumid.map(str::to_lowercase),
            vip_apps: lower(&cfg.vip.apps),
            vip_keywords: lower(&cfg.vip.keywords),
            overrides: cfg
                .games
                .overrides
                .iter()
                .map(|o| {
                    let is_path = o.exe.contains(['\\', '/']);
                    Override {
                        exe: if is_path { normalize_path(&o.exe) } else { o.exe.trim().to_lowercase() },
                        is_path,
                        mode: o.mode,
                        allow_apps: lower(&o.allow_apps),
                    }
                })
                .collect(),
            default_mode: cfg.general.default_mode,
        }
    }

    /// Decides what to do with one notification. `game_exe` is the current
    /// game's full exe path (or `None` when it could not be read).
    #[must_use]
    pub fn decide(&self, n: &Notice<'_>, game_exe: Option<&str>) -> Decision {
        let app = n.app_name.to_lowercase();
        let aumid = n.aumid.to_lowercase();
        let app_matches = |list: &[String]| list.iter().any(|a| *a == app || (!aumid.is_empty() && *a == aumid));

        if let Some(own) = &self.own_aumid
            && !aumid.is_empty()
            && *own == aumid
        {
            return Decision::Allow(AllowReason::OwnApp);
        }
        if app_matches(&self.vip_apps) {
            return Decision::Allow(AllowReason::VipApp);
        }
        if !self.vip_keywords.is_empty() {
            let text = n.texts.join("\n").to_lowercase();
            if self.vip_keywords.iter().any(|k| text.contains(k.as_str())) {
                return Decision::Allow(AllowReason::VipKeyword);
            }
        }
        if let Some(o) = game_exe.and_then(|exe| self.override_for(exe)) {
            if app_matches(&o.allow_apps) {
                return Decision::Allow(AllowReason::GameAllowApp);
            }
            return mode_decision(o.mode);
        }
        mode_decision(self.default_mode)
    }

    fn override_for(&self, exe: &str) -> Option<&Override> {
        let name = file_name(exe).to_lowercase();
        let path = normalize_path(exe);
        self.overrides.iter().find(|o| if o.is_path { o.exe == path } else { o.exe == name })
    }
}

fn mode_decision(mode: Mode) -> Decision {
    match mode {
        Mode::AllowAll => Decision::Allow(AllowReason::ModeAllowAll),
        Mode::HoldAll | Mode::VipOnly => Decision::Hold,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SKYRIM: &str = r"D:\SteamLibrary\steamapps\common\Skyrim Special Edition\SkyrimSE.exe";
    const DOOM: &str = r"C:\Steam\steamapps\common\Doom\DOOMx64.exe";
    const OWN: &str = "ShadowHawkX.STNU_5wz3qmt9vkgtj!STNU";

    fn policy() -> Policy {
        let cfg = Config::from_toml_str(
            r#"
            [vip]
            apps = ["Phone Link", "Microsoft.YourPhone_8wekyb3d8bbwe!App"]
            keywords = ["Sam", "Dr. Lee"]
            [[games.override]]
            exe = "SkyrimSE.exe"
            mode = "vip_only"
            allow_apps = ["Discord"]
            [[games.override]]
            exe = 'C:\Steam\steamapps\common\Doom\DOOMx64.exe'
            mode = "allow_all"
            "#,
        )
        .unwrap();
        Policy::new(&cfg, Some(OWN))
    }

    fn d(p: &Policy, app: &str, aumid: &str, texts: &[&str], game: Option<&str>) -> Decision {
        let texts: Vec<String> = texts.iter().map(|s| (*s).to_owned()).collect();
        p.decide(&Notice { app_name: app, aumid, texts: &texts }, game)
    }

    type Case<'a> = (&'a str, &'a str, &'a [&'a str], Option<&'a str>, Decision);

    #[test]
    fn table() {
        let p = policy();
        let g = Some(r"C:\Games\Other\other.exe");
        // (app, aumid, texts, game, expected)
        let cases: &[Case] = &[
            ("Discord", "com.squirrel.Discord.Discord", &["New message", "hey"], g, Decision::Hold),
            ("Outlook", "", &["Meeting moved"], g, Decision::Hold),
            ("phone link", "", &["Call"], g, Decision::Allow(AllowReason::VipApp)),
            ("Your Phone", "microsoft.yourphone_8wekyb3d8bbwe!app", &[], g, Decision::Allow(AllowReason::VipApp)),
            ("Discord", "", &["SAM sent you a message"], g, Decision::Allow(AllowReason::VipKeyword)),
            (
                "Mail",
                "",
                &["Appointment", "Reminder from dr. lee's office"],
                g,
                Decision::Allow(AllowReason::VipKeyword),
            ),
            ("STNU", OWN, &["summary"], g, Decision::Allow(AllowReason::OwnApp)),
            ("<unknown>", "", &[], g, Decision::Hold),
            ("Discord", "", &["ping"], Some(SKYRIM), Decision::Allow(AllowReason::GameAllowApp)),
            ("Outlook", "", &["Meeting"], Some(SKYRIM), Decision::Hold),
            ("Outlook", "", &["Meeting"], Some(DOOM), Decision::Allow(AllowReason::ModeAllowAll)),
            ("Outlook", "", &["Meeting"], None, Decision::Hold),
        ];
        for (app, aumid, texts, game, want) in cases {
            assert_eq!(d(&p, app, aumid, texts, *game), *want, "app={app} texts={texts:?} game={game:?}");
        }
    }

    #[test]
    fn vip_beats_override_and_keyword_beats_hold() {
        let p = policy();
        // Phone Link is VIP even in a hold-all game.
        assert_eq!(d(&p, "Phone Link", "", &[], Some(SKYRIM)), Decision::Allow(AllowReason::VipApp));
        // Keyword wins over the Skyrim override's vip_only mode.
        assert_eq!(d(&p, "Outlook", "", &["sam"], Some(SKYRIM)), Decision::Allow(AllowReason::VipKeyword));
    }

    #[test]
    fn override_exe_match_is_case_insensitive_and_name_based() {
        let p = policy();
        assert_eq!(
            d(&p, "Discord", "", &[], Some(r"E:\Other\SKYRIMSE.EXE")),
            Decision::Allow(AllowReason::GameAllowApp)
        );
        // Path override only matches that exact path.
        assert_eq!(d(&p, "Outlook", "", &[], Some(r"E:\Copy\DOOMx64.exe")), Decision::Hold);
        assert_eq!(
            d(&p, "Outlook", "", &[], Some("c:/steam/steamapps/common/doom/doomx64.exe")),
            Decision::Allow(AllowReason::ModeAllowAll)
        );
    }

    #[test]
    fn default_mode_allow_all_and_no_identity() {
        let cfg = Config::from_toml_str("[general]\ndefault_mode = \"allow_all\"\n").unwrap();
        let p = Policy::new(&cfg, None);
        assert_eq!(d(&p, "Discord", "", &["x"], None), Decision::Allow(AllowReason::ModeAllowAll));
        // Without identity, an empty AUMID must never count as "own app".
        let p = Policy::new(&Config::default(), None);
        assert_eq!(d(&p, "<unknown>", "", &[], None), Decision::Hold);
    }

    #[test]
    fn empty_aumid_never_matches_an_aumid_entry() {
        let cfg = Config::from_toml_str("[vip]\napps = [\"Some.App!Id\"]\n").unwrap();
        let p = Policy::new(&cfg, Some(""));
        assert_eq!(d(&p, "Other", "", &[], None), Decision::Hold);
    }
}
