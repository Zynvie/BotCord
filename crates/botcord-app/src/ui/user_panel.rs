use std::time::Duration;

use botcord_core::session::BotUser;
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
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

/// The panel's height: taller in a call, with the call on top.
pub fn height(cx: &App) -> f32 {
    let in_call = cx.try_global::<crate::session::AppSession>().is_some_and(|session| session.0.read(cx).call.is_some());
    if in_call { 56. + VOICE_SECTION } else { 56. }
}

const VOICE_SECTION: f32 = 56.;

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
        let model = self.session.read(cx);
        let (self_mute, self_deaf) = (model.self_mute, model.self_deaf);
        let call = voice_section(&self.session, cx);
        let (mute_session, deaf_session) = (self.session.clone(), self.session.clone());

        let bar = div()
            .h(px(56.))
            .flex_none()
            .px_2()
            .flex()
            .items_center()
            .gap(px(2.))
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
                    .hover(move |style| style.bg(panel_hover(&c)))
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
                icon_button("mute", if self_mute { IconName::MicOff } else { IconName::Mic }, panel_hover(&c), if self_mute { c.danger } else { c.text_muted })
                    .on_click(move |_, _, cx| mute_session.update(cx, |session, cx| session.set_self_mute(!self_mute, cx)))
                    .with_tooltip("mute-tooltip", button_tooltip(if self_mute { "Unmute" } else { "Mute" })),
            )
            .child(
                icon_button("deafen", if self_deaf { IconName::HeadphoneOff } else { IconName::Headphones }, panel_hover(&c), if self_deaf { c.danger } else { c.text_muted })
                    .on_click(move |_, _, cx| deaf_session.update(cx, |session, cx| session.set_self_deaf(!self_deaf, cx)))
                    .with_tooltip("deafen-tooltip", button_tooltip(if self_deaf { "Undeafen" } else { "Deafen" })),
            )
            .child(
                icon_button("settings", IconName::Settings, panel_hover(&c), c.text_muted)
                    .on_click(move |_, window, cx| settings.update(cx, |settings, cx| settings.show(window, cx)))
                    .with_tooltip("settings-tooltip", button_tooltip("User Settings")),
            );

        div()
            .absolute()
            .left(px(8.))
            .right(px(8.))
            .bottom(px(8.))
            .flex()
            .flex_col()
            .rounded(px(10.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .children(call)
            .child(bar)
    }
}

/// The call on top of the panel: whether it's connected, where, and hanging up.
fn voice_section(session: &Entity<SessionModel>, cx: &App) -> Option<AnyElement> {
    let c = cx.colors();
    let model = session.read(cx);
    let call = model.call.as_ref()?;
    let cache = model.cache()?;
    let channel = cache.channel(call.channel).and_then(|channel| channel.name.clone()).unwrap_or_else(|| "Voice".into());
    let guild = cache.guild(call.guild).map(|guild| guild.name().to_owned()).unwrap_or_default();
    let connected = call.ready && cx.try_global::<crate::voice::AppVoice>().is_some_and(|voice| voice.0.read(cx).connected);
    let (status, color) = if connected { ("Voice Connected", c.success) } else { ("Connecting", c.warning) };
    let (guild_id, channel_id) = (call.guild, call.channel);
    let open = session.clone();
    let leave = session.clone();
    Some(
        div()
            .h(px(VOICE_SECTION))
            .flex_none()
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(c.border)
            .child(
                div()
                    .id("voice-status")
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_1()
                            .text_color(color)
                            .child(Icon::new(IconName::SignalHigh).size(px(16.)))
                            .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(status)),
                    )
                    .child(
                        div()
                            .id("voice-where")
                            .text_size(px(12.))
                            .text_color(c.text_muted)
                            .truncate()
                            .cursor_pointer()
                            .hover(|style| style.text_color(c.text).underline())
                            .on_click(move |_, _, cx| open.update(cx, |session, cx| session.go_to(Some(guild_id), channel_id, None, cx)))
                            .child(format!("{channel} / {guild}")),
                    ),
            )
            .child({
                let open = super::voice_player::is_open(cx);
                let playing = cx.try_global::<crate::voice::AppVoice>().is_some_and(|voice| voice.0.read(cx).queue.current.is_some());
                icon_button("play-audio", IconName::ListMusic, panel_hover(&c), if open || playing { c.text } else { c.text_muted })
                    .when(open, |this| this.bg(c.selected))
                    .on_click(|_, window, cx| super::voice_player::toggle(window, cx))
                    .with_tooltip("play-audio-tooltip", button_tooltip("Play Audio"))
            })
            .child({
                let open = super::soundboard::is_open(cx);
                icon_button("soundboard", IconName::AudioLines, panel_hover(&c), if open { c.text } else { c.text_muted })
                    .when(open, |this| this.bg(c.selected))
                    .on_click(|_, window, cx| super::soundboard::toggle(window, cx))
                    .with_tooltip("soundboard-tooltip", button_tooltip("Soundboard"))
            })
            .child(
                icon_button("disconnect", IconName::PhoneOff, panel_hover(&c), c.text_muted)
                    .on_click(move |_, _, cx| leave.update(cx, |session, cx| session.leave_voice(cx)))
                    .with_tooltip("disconnect-tooltip", button_tooltip("Disconnect")),
            )
            .into_any_element(),
    )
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

/// Hovering in the panel darkens, since the panel is lighter than the
/// sidebars around it and their hover color barely shows on it.
fn panel_hover(c: &crate::theme::Colors) -> Hsla {
    c.base.opacity(0.55)
}
