use gpui_kit::*;

use super::LEFT_COLUMN_BOTTOM_SPACE;
use crate::{assets::APP_ICON, theme::ActiveColors};

/// The column of server icons on the far left.
#[derive(IntoElement)]
pub struct ServerRail;

impl RenderOnce for ServerRail {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();

        div()
            .id("server-rail")
            .w(px(72.))
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .pt(px(6.))
            .pb(LEFT_COLUMN_BOTTOM_SPACE)
            .overflow_y_scroll()
            .child(
                div()
                    .id("home")
                    .size(px(48.))
                    .flex_none()
                    .rounded(px(24.))
                    .bg(c.card)
                    .hover(|style| style.rounded(px(16.)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(img(APP_ICON).size(px(32.))),
            )
            .child(div().w(px(32.)).h(px(2.)).flex_none().rounded(px(1.)).bg(c.border))
    }
}
