//! Turning change heat into a subtle tint (Phase 4 step 5b, ADR 0021). The change-set
//! core (5a) gives each node/component a [`Heat`] — changed lines, and whether any of it
//! is unreviewed. This module is the view side: it blends a node's base colour toward a
//! change colour in proportion to how much changed, so the map *glows* where work is
//! happening without adding new boxes.
//!
//! Two signals, deliberately split: the **border** marks that a node changed at all (a
//! fixed, readable blend), while the **background** intensity says *how much* (sublinear
//! in the line count, capped, so one large edit doesn't wash the whole map out). Amber
//! reads as unreviewed — the working tree's edits, all unreviewed today; reviewed change
//! will read cool once story-attributed heat lands (commit 3). Committed branch work is a
//! second, *quiet* layer of the same hue behind the uncommitted work (ADR 0022).

use concede_core::Heat;

use crate::DIVIDER;

/// Unreviewed change (the working tree). Shares the lens's change colour so "change" reads
/// the same amber everywhere.
const WARM: u32 = 0xe5b567;
/// Reviewed change — not produced yet (the working set is all unreviewed); here so the
/// hue choice lives in one place for commit 3.
const COOL: u32 = 0x6fd3b8;

/// Most a change tint shifts a node's background, so even a hot node stays subtle.
const MAX_BG_BLEND: f32 = 0.33;
/// How far a changed node's border moves from the divider toward the change colour: fixed,
/// so "this changed" reads even for a one-line edit.
const BORDER_BLEND: f32 = 0.5;
/// Line count at which the background tint saturates (`sqrt` of this ≈ the divisor).
const SATURATION_LINES: f32 = 144.0;
/// The quiet layer (ADR 0022): change the branch already committed, drawn behind the
/// uncommitted work in progress. Same hue, much less of it, so "what I'm doing now" stands
/// out from "what this branch has done".
const QUIET_BG_BLEND: f32 = 0.12;
const QUIET_BORDER_BLEND: f32 = 0.22;

/// The change colour for a heat: amber if any of it is unreviewed, else cool.
pub(crate) fn heat_color(heat: Heat) -> u32 {
    if heat.unreviewed { WARM } else { COOL }
}

/// How strongly a node tints, from its changed-line count: sublinear so a big edit doesn't
/// drown out everything else, in `0.0..=1.0`.
fn intensity(lines: u32) -> f32 {
    ((lines as f32).sqrt() / SATURATION_LINES.sqrt()).min(1.0)
}

/// A node's background, tinted toward its change colour by how much changed.
pub(crate) fn heat_bg(base: u32, heat: Heat) -> u32 {
    blend(
        base,
        heat_color(heat),
        intensity(heat.changed_lines) * MAX_BG_BLEND,
    )
}

/// A changed node's border: a fixed blend from the divider toward the change colour, so the
/// mere fact of a change is legible regardless of size.
pub(crate) fn heat_border(heat: Heat) -> u32 {
    blend(DIVIDER, heat_color(heat), BORDER_BLEND)
}

/// The quiet layer's background: a faint, fixed-cap tint (committed branch work).
pub(crate) fn quiet_bg(base: u32, heat: Heat) -> u32 {
    blend(
        base,
        heat_color(heat),
        intensity(heat.changed_lines) * QUIET_BG_BLEND,
    )
}

/// The quiet layer's border.
pub(crate) fn quiet_border(heat: Heat) -> u32 {
    blend(DIVIDER, heat_color(heat), QUIET_BORDER_BLEND)
}

/// Secondary text on a tinted box: the plain faint grey disappears on amber, so lift it
/// toward the text colour in proportion to the tint.
pub(crate) fn faint_on(heat: Heat, faint: u32, text: u32) -> u32 {
    blend(faint, text, 0.25 + 0.35 * intensity(heat.changed_lines))
}

/// Linearly blend two `0xRRGGBB` colours, `t` in `0.0..=1.0` (0 = `base`, 1 = `target`).
fn blend(base: u32, target: u32, t: f32) -> u32 {
    let t = t.clamp(0.0, 1.0);
    let mix = |b: u32, o: u32| -> u32 {
        let v = b as f32 + (o as f32 - b as f32) * t;
        (v.round() as i64).clamp(0, 255) as u32
    };
    let channel = |c: u32, shift: u32| (c >> shift) & 0xff;
    let r = mix(channel(base, 16), channel(target, 16));
    let g = mix(channel(base, 8), channel(target, 8));
    let b = mix(channel(base, 0), channel(target, 0));
    (r << 16) | (g << 8) | b
}

#[cfg(test)]
mod tests {
    use super::*;

    fn heat(lines: u32, unreviewed: bool) -> Heat {
        Heat {
            changed_lines: lines,
            unreviewed,
        }
    }

    #[test]
    fn blend_endpoints_and_midpoint() {
        assert_eq!(blend(0x000000, 0xffffff, 0.0), 0x000000);
        assert_eq!(blend(0x000000, 0xffffff, 1.0), 0xffffff);
        // Halfway is mid-grey (rounding to 0x80 per channel).
        assert_eq!(blend(0x000000, 0xffffff, 0.5), 0x808080);
        // t is clamped, so out-of-range stays at the endpoints.
        assert_eq!(blend(0x102030, 0xffffff, 2.0), 0xffffff);
    }

    #[test]
    fn intensity_is_sublinear_and_caps() {
        assert_eq!(intensity(0), 0.0);
        // 4x the lines is 2x the intensity (sqrt).
        assert!((intensity(16) - 2.0 * intensity(4)).abs() < 1e-6);
        assert_eq!(intensity(1_000_000), 1.0);
    }

    #[test]
    fn unreviewed_is_warm_reviewed_is_cool() {
        assert_eq!(heat_color(heat(10, true)), WARM);
        assert_eq!(heat_color(heat(10, false)), COOL);
    }

    #[test]
    fn the_quiet_layer_tints_less_than_the_loud_one() {
        let base = 0x26262b;
        let h = heat(120, true);
        let dist = |c: u32| {
            let d = |s: u32| (((c >> s) & 0xff) as i32 - ((base >> s) & 0xff) as i32).abs();
            d(16) + d(8) + d(0)
        };
        assert!(dist(quiet_bg(base, h)) > 0);
        assert!(dist(quiet_bg(base, h)) < dist(heat_bg(base, h)));
    }

    #[test]
    fn more_change_tints_the_background_further_from_the_base() {
        let base = 0x26262b;
        let faint = heat_bg(base, heat(2, true));
        let hot = heat_bg(base, heat(120, true));
        // Both move off the base, and the hotter one moves further.
        assert_ne!(faint, base);
        let dist = |c: u32| {
            let d = |s: u32| (((c >> s) & 0xff) as i32 - ((base >> s) & 0xff) as i32).abs();
            d(16) + d(8) + d(0)
        };
        assert!(dist(hot) > dist(faint));
    }
}
