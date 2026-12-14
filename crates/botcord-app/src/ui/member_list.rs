use gpui_kit::component::window_corner_radii;
use gpui_kit::*;

use super::section_label;
use crate::theme::ActiveColors;

/// Members of the open server, grouped by hoisted role. Empty for now.
#[derive(IntoElement)]
pub struct MemberList;

impl RenderOnce for MemberList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();
        // It sits in the window's bottom-right corner, which may be rounded.
        let radii = window_corner_radii(window, cx);

        div()
            .w(px(240.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .pt_4()
            .px_2()
            .bg(c.sidebar)
            .rounded_br(radii.bottom_right)
            .border_t_1()
            .border_color(c.border)
            .child(section_label("Members", cx))
    }
}
