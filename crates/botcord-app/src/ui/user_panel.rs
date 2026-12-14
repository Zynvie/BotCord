use std::time::Duration;

use botcord_core::session::BotUser;
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::*;
use crate::zoom::px;

use botcord_core::presence::{BotPresence, PresenceStatus};

use super::avatar::Avatar;
use super::bot_profile::{BotProfile, status_dot};
use super::context_menu::{self, MenuItem};
use super::tooltip::{Side, Tooltip, TooltipExt as _};
use crate::{session::SessionModel, theme::ActiveColors};

/// The logged-in bot, floating at the bottom of the server bar and channel sidebar.
#[derive(IntoElement)]
pub struct UserPanel {
    pub user: BotUser,
    pub settings: Entity<super::settings::SettingsModal>,
    pub session: Entity<SessionModel>,
    pub profile: Entity<BotProfile>,
}

impl RenderOnce for UserPanel {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();
        let settings = self.settings;
        let presence = self.session.read(cx).presence.clone();
        // Its activity if it has one, else its status, as in Discord.
        let subtitle = presence.activity.as_ref().map_or_else(|| presence.status.label().to_owned(), |activity| activity.describe());
        let profile = self.profile.clone();
        let session = self.session.clone();
        let user_id = self.user.id;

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
                div()
                    .id("user-panel-profile")
                    .flex_1()
                    .min_w_0()
                    .h(px(44.))
                    .ml(px(-4.))
                    .pl_1()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|style| style.bg(c.hover))
                    .on_click(move |_, window, cx| profile.update(cx, |profile, cx| profile.toggle(window, cx)))
                    .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                        context_menu::open(panel_menu(&session, user_id, cx), event.position, window, cx);
                    })
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .child(Avatar::new(self.user.avatar_url(64), self.user.name.clone(), self.user.id).size(px(32.)))
                            .child(div().absolute().right(px(-3.)).bottom(px(-3.)).child(status_dot(presence.status, px(16.), c.card))),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).truncate().child(self.user.name))
                            .child(div().text_size(px(12.)).text_color(c.text_muted).truncate().child(subtitle)),
                    ),
            )
            .child(
                icon_button("settings", IconName::Settings, c.hover, c.text_muted)
                    .on_click(move |_, window, cx| settings.update(cx, |settings, cx| settings.show(window, cx)))
                    .with_tooltip("settings-tooltip", button_tooltip("User Settings")),
            )
    }
}

/// Right-clicking the panel: quick status and account changes.
fn panel_menu(session: &Entity<SessionModel>, user: u64, cx: &App) -> Vec<MenuItem> {
    let model = session.read(cx);
    let current = model.presence.clone();
    let statuses = PresenceStatus::ALL
        .into_iter()
        .map(|status| {
            let session = session.clone();
            let presence = BotPresence { status, ..current.clone() };
            let item = MenuItem::action(status.label(), move |_, cx| session.update(cx, |session, cx| session.set_presence(presence.clone(), cx)));
            if status == current.status { item.icon(IconName::Check) } else { item }
        })
        .collect();
    let mut accounts: Vec<MenuItem> = model
        .accounts
        .iter()
        .map(|account| {
            let (session, id) = (session.clone(), account.id);
            let item = MenuItem::action(account.name.clone(), move |_, cx| session.update(cx, |session, cx| session.switch_account(id, cx)));
            if id == user { item.icon(IconName::Check) } else { item }
        })
        .collect();
    accounts.push(MenuItem::Separator);
    accounts.push(MenuItem::action("Manage Accounts", super::manage_accounts::open).icon(IconName::Settings));
    let mut items = vec![MenuItem::submenu(current.status.label(), statuses), MenuItem::submenu("Switch Accounts", accounts)];
    if current.activity.is_some() {
        let session = session.clone();
        let cleared = BotPresence { activity: None, ..current };
        items.push(MenuItem::action("Clear Activity", move |_, cx| session.update(cx, |session, cx| session.set_presence(cleared.clone(), cx))).icon(IconName::X));
    }
    items.push(MenuItem::Separator);
    items.push(MenuItem::copy("Copy Bot ID", user.to_string()).icon(IconName::IdCard));
    items
}

fn button_tooltip(text: &'static str) -> Tooltip {
    Tooltip::text(text).side(Side::Top).delay(Duration::from_millis(300))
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
