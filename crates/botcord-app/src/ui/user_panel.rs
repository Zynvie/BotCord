use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::*;

use crate::theme::ActiveColors;

/// The logged-in bot, floating at the bottom of the server bar and channel sidebar.
#[derive(IntoElement)]
pub struct UserPanel;

impl RenderOnce for UserPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();

        div()
            .absolute()
            .left(px(8.))
            .right(px(8.))
            .bottom(px(8.))
            .h(px(56.))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(10.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .child(div().size(px(32.)).flex_none().rounded_full().bg(c.selected))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .text_size(px(13.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child("Not logged in"),
                    )
                    .child(div().text_size(px(12.)).text_color(c.text_muted).child("Offline")),
            )
            .child(
                div()
                    .id("settings")
                    .size(px(32.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|style| style.bg(c.hover))
                    .child(Icon::new(IconName::Settings).size(px(18.)).text_color(c.text_muted)),
            )
    }
}
