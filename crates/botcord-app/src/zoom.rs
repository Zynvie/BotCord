//! Zooming the whole app, like Discord's Ctrl +/-.
//!
//! GPUI can't scale a window itself, so every size goes through [`px`],
//! which shadows GPUI's: files import it after `gpui_kit::*`, and the
//! explicit import wins over the glob. Sizes in rems follow too, as the
//! windows' rem size is scaled by the same amount.

use std::sync::atomic::{AtomicU32, Ordering};

use gpui_kit::Pixels;

/// The steps Discord offers, in percent.
pub const LEVELS: [u32; 11] = [50, 67, 75, 80, 90, 100, 110, 125, 150, 175, 200];
pub const DEFAULT: u32 = 100;

/// The zoom in percent. Read on every size, so kept outside GPUI's globals.
static ZOOM: AtomicU32 = AtomicU32::new(DEFAULT);

/// A size in pixels at 100%, scaled by the zoom.
#[inline]
pub fn px(pixels: f32) -> Pixels {
    gpui_kit::px(pixels * factor())
}

/// The zoom as a multiplier, 1.0 at 100%.
#[inline]
pub fn factor() -> f32 {
    ZOOM.load(Ordering::Relaxed) as f32 / 100.
}

pub fn percent() -> u32 {
    ZOOM.load(Ordering::Relaxed)
}

/// Sets the zoom, snapped to the nearest step. Gives the step it took.
pub(crate) fn set(percent: u32) -> u32 {
    let level = nearest(percent);
    ZOOM.store(level, Ordering::Relaxed);
    level
}

/// The step nearest to `percent`.
pub fn nearest(percent: u32) -> u32 {
    LEVELS.into_iter().min_by_key(|level| level.abs_diff(percent)).unwrap_or(DEFAULT)
}

/// The next step up or down from `percent`, staying at the ends.
pub fn step(percent: u32, up: bool) -> u32 {
    let index = LEVELS.iter().position(|level| *level == nearest(percent)).unwrap_or(5);
    let index = if up { (index + 1).min(LEVELS.len() - 1) } else { index.saturating_sub(1) };
    LEVELS[index]
}

/// Whether a key press zooms: Ctrl with + or = to zoom in, -
/// to zoom out and 0 to reset, on the main keys or the number pad. Gives the
/// new zoom.
pub fn from_keystroke(keystroke: &gpui_kit::Keystroke) -> Option<u32> {
    let modifiers = &keystroke.modifiers;
    if !modifiers.control || modifiers.alt || modifiers.platform {
        return None;
    }
    let current = percent();
    // Linux names number pad keys "add" and "subtract"; Windows gives "+"
    // and "-" for both.
    match keystroke.key.as_str() {
        "=" | "+" | "add" | "plus" => Some(step(current, true)),
        "-" | "_" | "subtract" | "minus" => Some(step(current, false)),
        "0" if !modifiers.shift => Some(DEFAULT),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_stay_on_levels() {
        assert_eq!(step(100, true), 110);
        assert_eq!(step(100, false), 90);
        assert_eq!(step(200, true), 200);
        assert_eq!(step(50, false), 50);
        // Off-level values snap first.
        assert_eq!(nearest(103), 100);
        assert_eq!(step(120, true), 150);
    }
}
