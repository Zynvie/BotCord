//! The pieces drawn with a name: its gradient, the role icon after it, the
//! server tag pill and the nameplate behind it in lists.

use std::ops::Range;

use botcord_core::names::{NameColors, Nameplate, RoleIcon, ServerTag};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::tooltip::{Side, Tooltip, TooltipExt as _};
use crate::theme::ActiveColors as _;
use crate::zoom::px;

/// A name in its role's color. A gradient can't fill text in GPUI, so each
/// letter gets its own color, blended along the name.
/// Without a role color it takes the parent's text color.
pub fn name_text(name: SharedString, colors: Option<NameColors>) -> StyledText {
    let Some(colors) = colors else { return StyledText::new(name) };
    let stops = colors.stops();
    if stops.len() < 2 {
        let color: Hsla = rgb(colors.primary).into();
        let whole = 0..name.len();
        return StyledText::new(name).with_highlights([(whole, HighlightStyle { color: Some(color), ..Default::default() })]);
    }
    let letters: Vec<Range<usize>> = name.char_indices().map(|(at, letter)| at..at + letter.len_utf8()).collect();
    let last = letters.len().saturating_sub(1).max(1) as f32;
    let highlights: Vec<_> = letters
        .into_iter()
        .enumerate()
        .map(|(ix, range)| (range, HighlightStyle { color: Some(blend(&stops, ix as f32 / last)), ..Default::default() }))
        .collect();
    StyledText::new(name).with_highlights(highlights)
}

/// The color `at` (0 to 1) of the way through `stops`.
fn blend(stops: &[u32], at: f32) -> Hsla {
    if at >= 1. {
        return rgb(stops[stops.len() - 1]).into();
    }
    let span = (stops.len() - 1) as f32;
    let place = (at.clamp(0., 1.) * span).min(span - 0.0001);
    let (from, t) = (place.floor() as usize, place.fract());
    let channel = |color: u32, shift: u32| ((color >> shift) & 0xff) as f32;
    let mix = |shift| channel(stops[from], shift) + (channel(stops[from + 1], shift) - channel(stops[from], shift)) * t;
    let color = ((mix(16) as u32) << 16) | ((mix(8) as u32) << 8) | mix(0) as u32;
    rgb(color).into()
}

/// The role icon after a name, with the role's name on hover. `id` must be
/// unique on screen.
pub fn role_icon(icon: &RoleIcon, size: Pixels, id: impl Into<ElementId>) -> AnyElement {
    let picture = match icon {
        RoleIcon::Image { url, .. } => img(SharedString::from(url.clone())).size(size).flex_none().object_fit(ObjectFit::Contain).into_any_element(),
        RoleIcon::Emoji { emoji, .. } => super::chat::unicode_emoji(emoji, size),
    };
    div().flex_none().flex().items_center().child(picture).with_tooltip(id, Tooltip::text(icon.role().to_owned()).side(Side::Top)).into_any_element()
}

/// The server tag pill, with the server's badge.
pub fn server_tag(tag: &ServerTag, id: impl Into<ElementId>, cx: &App) -> AnyElement {
    let c = cx.colors();
    div()
        .flex_none()
        .h(px(18.))
        .px(px(4.))
        .flex()
        .items_center()
        .gap(px(3.))
        .rounded(px(4.))
        .bg(c.text_muted.opacity(0.2))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c.text)
        .when_some(tag.badge_url.clone(), |this, url| this.child(img(SharedString::from(url)).size(px(12.)).flex_none()))
        .child(tag.tag.clone())
        .with_tooltip(id, Tooltip::text("Server Tag").side(Side::Top))
        .into_any_element()
}

/// The nameplate behind a list row. Its picture is made to span the row,
/// clear on the left where the picture and name are.
pub fn nameplate(plate: &Nameplate) -> AnyElement {
    div()
        .absolute()
        .inset_0()
        .rounded(px(6.))
        .overflow_hidden()
        .child(img(SharedString::from(plate.url.clone())).size_full().object_fit(ObjectFit::Cover))
        .into_any_element()
}

#[cfg(test)]
mod tests {
    use super::blend;
    use gpui_kit::rgb;

    #[test]
    fn blends_along_the_stops() {
        assert_eq!(blend(&[0x000000, 0xffffff], 0.), rgb(0x000000).into());
        assert_eq!(blend(&[0x000000, 0xffffff], 1.), rgb(0xffffff).into());
        assert_eq!(blend(&[0xff0000, 0x00ff00, 0x0000ff], 0.5), rgb(0x00ff00).into());
    }
}
