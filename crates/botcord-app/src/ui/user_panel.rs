use std::time::Duration;

use botcord_core::session::BotUser;
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::*;

use super::avatar::Avatar;
use super::tooltip::{Side, Tooltip, TooltipExt as _};
use crate::{session::SessionModel, theme::ActiveColors};

/// The logged-in bot, floating at the bottom of the server bar and channel sidebar.
#[derive(IntoElement)]
pub struct UserPanel {
    pub user: BotUser,
    pub session: Entity<SessionModel>,
    pub settings: Entity<super::settings::SettingsModal>,
}

impl RenderOnce for UserPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();
        let session = self.session;
        let settings = self.settings;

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
            .child(
                Avatar::new(
                    self.user.avatar_url(64),
                    self.user.name.clone(),
                    self.user.id,
                )
                .size(px(32.)),
            )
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
                            .truncate()
                            .child(self.user.name),
                    )
                    .child(
                        div()
                            .text_size(px(12.))
                            .text_color(c.text_muted)
                            .child("Online"),
                    ),
            )
            .child(
                icon_button("log-out", IconName::LogOut, c.hover, c.text_muted)
                    .on_click(move |_, _, cx| session.update(cx, |session, cx| session.log_out(cx)))
                    .with_tooltip("log-out-tooltip", button_tooltip("Log Out")),
            )
            .child(
                icon_button("settings", IconName::Settings, c.hover, c.text_muted)
                    .on_click(move |_, window, cx| {
                        settings.update(cx, |settings, cx| settings.show(window, cx))
                    })
                    .with_tooltip("settings-tooltip", button_tooltip("User Settings")),
            )
    }
}

fn button_tooltip(text: &'static str) -> Tooltip {
    Tooltip::text(text)
        .side(Side::Top)
        .delay(Duration::from_millis(300))
}

fn icon_button(id: &'static str, icon: IconName, hover: Hsla, color: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .size(px(32.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .hover(move |style| style.bg(hover))
        .child(Icon::new(icon).size(px(18.)).text_color(color))
}
