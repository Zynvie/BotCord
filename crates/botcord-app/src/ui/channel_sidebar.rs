use gpui_kit::*;

use super::LEFT_COLUMN_BOTTOM_SPACE;
use crate::theme::ActiveColors;

/// Server name on top, channels below. Empty until we are logged in.
#[derive(IntoElement)]
pub struct ChannelSidebar;

impl RenderOnce for ChannelSidebar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();

        div()
            .w(px(244.))
            .h_full()
            .flex()
            .flex_col()
            .bg(c.sidebar)
            .border_t_1()
            .border_l_1()
            .border_color(c.border)
            .rounded_tl(px(10.))
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px_4()
                    .border_b_1()
                    .border_color(c.border)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(15.))
                    .child("No server selected"),
            )
            .child(div().flex_1().min_h_0().pb(LEFT_COLUMN_BOTTOM_SPACE))
    }
}
