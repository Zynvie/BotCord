use gpui_kit::component::TitleBar as KitTitleBar;
use gpui_kit::*;
use crate::zoom::px;

use crate::{assets::LOGO, theme::ActiveColors};

#[derive(IntoElement)]
pub struct TitleBar {
    title: SharedString,
}

impl TitleBar {
    pub fn new(title: impl Into<SharedString>) -> Self {
        Self { title: title.into() }
    }
}

impl RenderOnce for TitleBar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();

        KitTitleBar::new().bg(if c.backdrop.is_some() { transparent_black() } else { c.base }).border_b_0().child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.text_muted)
                .child(svg().path(LOGO).w(px(16.)).h(px(12.)).text_color(c.text))
                .child(self.title),
        )
    }
}
