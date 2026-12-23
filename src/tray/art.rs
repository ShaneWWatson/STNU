// SPDX-License-Identifier: GPL-3.0-only
// Copyright (C) 2026 Shane Watson

//! Icon artwork, drawn in code so there are no image files.
//! Pure: returns pixels; `icons.rs` turns them into tray HICONs, `build.rs`
//! (which includes this file) into the exe's icon resource, and the installer
//! into the package's logo PNGs.

/// Which icon to show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IconKind {
    /// Grey: idle.
    Idle,
    /// Accent colour: gaming / filtering.
    Gaming,
    /// Grey with pause bars: filtering paused.
    Paused,
    /// Amber with "!": listener access denied, bad config, etc.
    Warning,
    /// The app's own icon (exe, Start menu, package logos): blue with a white "no" sign.
    App,
}

const GREY: [u8; 3] = [0x8A, 0x8A, 0x8A];
const ACCENT: [u8; 3] = [0x00, 0x78, 0xD4]; // Windows default accent blue
const AMBER: [u8; 3] = [0xF2, 0xA9, 0x00];
const WHITE: [u8; 3] = [0xFF, 0xFF, 0xFF];

/// Renders `size`×`size` pixels, row-major top-down, each `[B, G, R, A]` premultiplied.
#[must_use]
pub fn render(kind: IconKind, size: u32) -> Vec<[u8; 4]> {
    render_with(kind, size, premultiply)
}

fn render_with(kind: IconKind, size: u32, encode: impl Fn([u8; 3], f64) -> [u8; 4]) -> Vec<[u8; 4]> {
    let s = f64::from(size);
    let c = s / 2.0;
    let r = s / 2.0 - 0.5;
    let fill = match kind {
        IconKind::Idle | IconKind::Paused => GREY,
        IconKind::Gaming | IconKind::App => ACCENT,
        IconKind::Warning => AMBER,
    };
    let mut px = Vec::with_capacity((size * size) as usize);
    for y in 0..size {
        for x in 0..size {
            let (fx, fy) = (f64::from(x) + 0.5, f64::from(y) + 0.5);
            let d = ((fx - c).powi(2) + (fy - c).powi(2)).sqrt();
            // 1-pixel anti-aliased edge.
            let coverage = (r - d + 0.5).clamp(0.0, 1.0);
            let mut rgb = fill;
            if coverage > 0.0 && glyph(kind, fx / s, fy / s) {
                rgb = WHITE;
            }
            px.push(encode(rgb, coverage));
        }
    }
    px
}

/// The white mark inside the circle, in unit coordinates (0..1).
fn glyph(kind: IconKind, u: f64, v: f64) -> bool {
    match kind {
        // Small "bell with a slash" is too fiddly at 16 px; a hollow centre reads as "off".
        IconKind::Idle => ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt() < 0.18,
        // Solid disc = active.
        IconKind::Gaming => false,
        // Two vertical bars.
        IconKind::Paused => {
            (0.30..0.44).contains(&u) && (0.28..0.72).contains(&v)
                || (0.56..0.70).contains(&u) && (0.28..0.72).contains(&v)
        }
        // "!" = bar + dot.
        IconKind::Warning => (0.43..0.57).contains(&u) && ((0.20..0.58).contains(&v) || (0.68..0.80).contains(&v)),
        // A "no" sign: a ring plus a diagonal bar, i.e. "notifications: no".
        IconKind::App => {
            let d = ((u - 0.5).powi(2) + (v - 0.5).powi(2)).sqrt();
            let ring = (0.22..0.31).contains(&d);
            let bar = d < 0.26 && ((u - 0.5) - (v - 0.5)).abs() < 0.065;
            ring || bar
        }
    }
}

/// Like [`render`] but with straight (not premultiplied) alpha, as `[R, G, B, A]`:
/// what PNG files want.
#[must_use]
pub fn render_rgba(kind: IconKind, size: u32) -> Vec<[u8; 4]> {
    render_with(kind, size, |rgb, a| {
        let alpha = to_byte(a * 255.0);
        if alpha == 0 { [0, 0, 0, 0] } else { [rgb[0], rgb[1], rgb[2], alpha] }
    })
}

/// Straight alpha `[B, G, R, A]`: what icon (.ico / resource) bitmaps want.
#[must_use]
pub fn render_bgra_straight(kind: IconKind, size: u32) -> Vec<[u8; 4]> {
    render_with(kind, size, |rgb, a| {
        let alpha = to_byte(a * 255.0);
        if alpha == 0 { [0, 0, 0, 0] } else { [rgb[2], rgb[1], rgb[0], alpha] }
    })
}

#[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)] // values are clamped to 0..=255
fn to_byte(v: f64) -> u8 {
    v.round().clamp(0.0, 255.0) as u8
}

fn premultiply(rgb: [u8; 3], a: f64) -> [u8; 4] {
    [to_byte(f64::from(rgb[2]) * a), to_byte(f64::from(rgb[1]) * a), to_byte(f64::from(rgb[0]) * a), to_byte(a * 255.0)]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corners_transparent_centre_opaque() {
        for kind in [IconKind::Idle, IconKind::Gaming, IconKind::Paused, IconKind::Warning, IconKind::App] {
            for size in [16, 20, 24, 32] {
                let px = render(kind, size);
                assert_eq!(px.len(), (size * size) as usize);
                assert_eq!(px[0][3], 0, "{kind:?} corner must be transparent");
                let centre = px[(size / 2 * size + size / 2) as usize];
                assert_eq!(centre[3], 255, "{kind:?} centre must be opaque");
            }
        }
    }

    #[test]
    fn colours_differ_by_state() {
        let at = |k| render(k, 32)[(4 * 32 + 16) as usize]; // near the top edge, inside the disc
        assert_ne!(at(IconKind::Gaming), at(IconKind::Idle));
        assert_ne!(at(IconKind::Warning), at(IconKind::Idle));
        let g = at(IconKind::Gaming);
        assert!(g[0] > g[2], "gaming is blue (B > R)");
    }

    #[test]
    fn straight_alpha_restores_colour() {
        let px = render_rgba(IconKind::App, 64);
        // A half-covered edge pixel keeps (almost) the full accent colour; premultiplied
        // rounding can shift it by a step or two.
        let edge = px.iter().find(|p| (128..255).contains(&p[3]) && p[0] < 0x40).expect("anti-aliased edge pixel");
        for (got, want) in edge[..3].iter().zip([0x00u8, 0x78, 0xD4]) {
            assert!(got.abs_diff(want) <= 3, "edge colour {edge:?}");
        }
        assert_eq!(render_bgra_straight(IconKind::App, 64)[32 * 64 + 32][3], 255);
        let white = px.iter().filter(|p| p[..3] == [255, 255, 255]).count();
        assert!(white > 64 * 64 / 20, "the no-sign is visible");
    }

    #[test]
    fn premultiplied_never_exceeds_alpha() {
        for p in render(IconKind::Warning, 32) {
            assert!(p[0] <= p[3] && p[1] <= p[3] && p[2] <= p[3]);
        }
    }
}
