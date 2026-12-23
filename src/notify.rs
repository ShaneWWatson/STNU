// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Toasts posted by STNU itself: the post-game summary with
//! \[View\] \[Dismiss\], and the optional "repost" of held notifications.
//!
//! Needs package identity (the toast comes from AUMID `<PFN>!STNU`). Without
//! identity the tray falls back to a notification-area balloon.
//! The XML builders are pure and unit-tested.

use std::fmt::Write as _;

/// Launch/button argument that opens the held list.
pub const ARG_VIEW: &str = "action=view";
/// Most held notifications reposted individually before collapsing the rest.
pub const REPOST_MAX: usize = 10;

/// Escapes text for XML content and attribute values.
#[must_use]
pub fn xml_escape(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&apos;"),
            c if c.is_control() && c != '\n' && c != '\t' => {}
            '\u{FFFE}' | '\u{FFFF}' => {} // XML 1.0 noncharacters
            c => out.push(c),
        }
    }
    out
}

/// Summary toast XML.
#[must_use]
pub fn summary_xml(headline: &str, breakdown: &str) -> String {
    let mut x = format!(
        "<toast launch=\"{ARG_VIEW}\"><visual><binding template=\"ToastGeneric\"><text>{}</text>",
        xml_escape(headline)
    );
    if !breakdown.is_empty() {
        let _ = write!(x, "<text>{}</text>", xml_escape(breakdown));
    }
    let _ = write!(
        x,
        "</binding></visual><actions>\
         <action content=\"View\" arguments=\"{ARG_VIEW}\" activationType=\"foreground\"/>\
         <action content=\"Dismiss\" arguments=\"dismiss\" activationType=\"system\"/>\
         </actions></toast>"
    );
    x
}

/// One reposted notification: "Discord: `<title>`" + body.
#[must_use]
pub fn repost_xml(app: &str, title: &str, body: &str) -> String {
    let head = if title.is_empty() { app.to_owned() } else { format!("{app}: {title}") };
    let mut x = format!(
        "<toast launch=\"{ARG_VIEW}\"><visual><binding template=\"ToastGeneric\"><text>{}</text>",
        xml_escape(&head)
    );
    if !body.is_empty() {
        let _ = write!(x, "<text>{}</text>", xml_escape(body));
    }
    x.push_str("</binding></visual></toast>");
    x
}

#[cfg(windows)]
pub use imp::Notifier;

#[cfg(windows)]
mod imp {
    use anyhow::{Context, Result};
    use windows::Data::Xml::Dom::XmlDocument;
    use windows::Foundation::TypedEventHandler;
    use windows::UI::Notifications::{
        ToastActivatedEventArgs, ToastNotification, ToastNotificationManager, ToastNotifier,
    };
    use windows::core::{HSTRING, IInspectable, Interface};

    use super::{ARG_VIEW, REPOST_MAX, repost_xml, summary_xml};
    use crate::filter::store::HeldNotification;
    use crate::tray::shell::{UiCommand, push};

    /// Toasts kept alive so their `Activated` handlers stay registered.
    const KEEP: usize = 32;

    /// Posts STNU's own toasts.
    pub struct Notifier {
        notifier: ToastNotifier,
        alive: Vec<ToastNotification>,
    }

    impl Notifier {
        /// Creates a notifier for this app's AUMID.
        ///
        /// # Errors
        /// If Windows refuses the AUMID (e.g. no package identity).
        pub fn new(aumid: &str) -> Result<Self> {
            let notifier = ToastNotificationManager::CreateToastNotifierWithId(&HSTRING::from(aumid))
                .context("CreateToastNotifierWithId")?;
            Ok(Self { notifier, alive: Vec::new() })
        }

        /// Posts the summary toast. Clicking it or "View" opens the held list.
        ///
        /// # Errors
        /// XML or toast API failures.
        pub fn summary(&mut self, headline: &str, breakdown: &str) -> Result<()> {
            self.show(&summary_xml(headline, breakdown))
        }

        /// Re-posts held notifications (up to `REPOST_MAX`, then one "and N more").
        ///
        /// Continues past individual toast failures so remaining notifications are
        /// still shown; returns `Err` only if nothing could be posted at all.
        ///
        /// # Errors
        /// If every repost toast failed to display.
        pub fn repost(&mut self, items: &[&HeldNotification]) -> Result<()> {
            let mut posted_any = false;
            let mut last_err = None;
            for i in items.iter().take(REPOST_MAX) {
                match self.show(&repost_xml(&i.app_name, &i.title, &i.body)) {
                    Ok(()) => posted_any = true,
                    Err(e) => {
                        tracing::warn!(app = %i.app_name, error = %e, "could not repost a notification");
                        last_err = Some(e);
                    }
                }
            }
            if items.len() > REPOST_MAX {
                let more = items.len() - REPOST_MAX;
                match self.show(&summary_xml(
                    &format!("…and {more} more held notification(s)"),
                    "Open the held list to see them all.",
                )) {
                    Ok(()) => posted_any = true,
                    Err(e) => {
                        tracing::warn!(error = %e, "could not post overflow summary toast");
                        last_err = Some(e);
                    }
                }
            }
            if !posted_any && let Some(e) = last_err {
                return Err(e);
            }
            Ok(())
        }

        fn show(&mut self, xml: &str) -> Result<()> {
            let doc = XmlDocument::new()?;
            doc.LoadXml(&HSTRING::from(xml)).context("toast XML")?;
            let toast = ToastNotification::CreateToastNotification(&doc)?;
            let handler = TypedEventHandler::<ToastNotification, IInspectable>::new(|_, args| {
                if let Some(args) = args.as_ref()
                    && let Ok(a) = args.cast::<ToastActivatedEventArgs>()
                    && a.Arguments()?.to_string_lossy() == ARG_VIEW
                {
                    push(UiCommand::ViewHeld);
                }
                Ok(())
            });
            toast.Activated(&handler)?;
            self.notifier.Show(&toast).context("ToastNotifier::Show")?;
            self.alive.push(toast);
            if self.alive.len() > KEEP {
                self.alive.remove(0);
            }
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escapes() {
        assert_eq!(xml_escape(r#"Tom & "Jerry" <3 's"#), "Tom &amp; &quot;Jerry&quot; &lt;3 &apos;s");
        assert_eq!(xml_escape("a\u{0}b\u{7}c"), "abc", "control characters dropped (invalid in XML)");
        assert_eq!(xml_escape("x\u{FFFE}y\u{FFFF}z"), "xyz", "XML 1.0 noncharacters dropped");
    }

    #[test]
    fn summary_has_buttons_and_escaped_text() {
        let x = summary_xml("While you played Q&A <beta>: 2 held", "Discord (2)");
        assert!(x.contains("<text>While you played Q&amp;A &lt;beta&gt;: 2 held</text><text>Discord (2)</text>"));
        assert!(x.contains(r#"content="View" arguments="action=view" activationType="foreground""#));
        assert!(x.contains(r#"content="Dismiss" arguments="dismiss" activationType="system""#));
        assert!(!summary_xml("h", "").contains("<text></text>"));
    }

    #[test]
    fn repost_format() {
        assert!(repost_xml("Discord", "Alex", "gg").contains("<text>Discord: Alex</text><text>gg</text>"));
        assert!(repost_xml("Mail", "", "").contains("<text>Mail</text></binding>"));
    }
}
