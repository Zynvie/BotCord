mod channel_sidebar;
mod chat;
mod member_list;
mod server_rail;
mod title_bar;
mod user_panel;

use gpui_kit::component::window_border;
use gpui_kit::*;

use crate::theme::ActiveColors;

/// Space left free under the server bar and channel list for the floating user panel.
pub const LEFT_COLUMN_BOTTOM_SPACE: Pixels = px(80.);

/// The main window: title bar on top, then servers, channels, chat and members.
pub struct AppShell;

impl Render for AppShell {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();

        window_border().child(
            div()
                .size_full()
                .flex()
                .flex_col()
                .bg(c.base)
                .text_color(c.text)
                .text_size(px(14.))
                .child(title_bar::TitleBar)
                .child(
                    div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .child(
                            div()
                                .relative()
                                .flex_none()
                                .flex()
                                .h_full()
                                .child(server_rail::ServerRail)
                                .child(channel_sidebar::ChannelSidebar)
                                .child(user_panel::UserPanel),
                        )
                        .child(chat::Chat)
                        .child(member_list::MemberList),
                ),
        )
    }
}

/// A small upper-case-looking section label, like "TEXT CHANNELS".
pub fn section_label(text: impl Into<SharedString>, cx: &App) -> Div {
    div()
        .px_2()
        .pb_1()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.colors().text_muted)
        .child(text.into())
}
