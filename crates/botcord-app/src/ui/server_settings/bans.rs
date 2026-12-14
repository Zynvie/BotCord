//! Bans: everyone banned from the server, searchable, with a way to take
//! a ban back.

use botcord_core::{audit_log, messages::avatar_url};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::{guild::Ban, id::{Id, marker::UserMarker}};

use super::{ServerSettings, Section, text_button};
use crate::{theme::ActiveColors, ui::avatar::Avatar};

pub(super) struct BansPage {
    search: Entity<InputState>,
    /// None until the list comes in.
    bans: Option<Vec<Ban>>,
}

impl BansPage {
    pub fn new(window: &mut Window, cx: &mut Context<ServerSettings>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search bans by user ID or username"));
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        })
        .detach();
        Self { search, bans: None }
    }

    pub fn clear(&mut self) {
        self.bans = None;
    }
}

impl ServerSettings {
    pub(super) fn load_bans(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        self.bans.bans = None;
        if !self.powers(cx).is_some_and(|powers| powers.can(Section::Bans.needs())) {
            return;
        }
        self.run(audit_log::bans(&api, guild), |this, mut bans, _, _| {
            bans.sort_by_key(|ban| ban.user.name.to_lowercase());
            this.bans.bans = Some(bans);
        }, window, cx);
    }

    fn revoke(&mut self, user: Id<UserMarker>, name: String) {
        let Some(guild) = self.guild else { return };
        self.ask(format!("Revoke the ban on '{name}'"), format!("{name} will be able to join the server again with an invite."), "Revoke Ban", move |this, window, cx| {
            let Some(api) = this.session.read(cx).api() else { return };
            this.run(audit_log::unban(&api, guild, user), move |this, _, _, _| {
                if let Some(bans) = this.bans.bans.as_mut() {
                    bans.retain(|ban| ban.user.id != user);
                }
            }, window, cx);
        });
    }

    pub(super) fn render_bans(&self, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let query = self.bans.search.read(cx).value().trim().to_lowercase();
        let bans = self.bans.bans.clone();
        let total = bans.as_ref().map(Vec::len).unwrap_or(0);
        let shown: Vec<Ban> = bans
            .unwrap_or_default()
            .into_iter()
            .filter(|ban| query.is_empty() || ban.user.name.to_lowercase().contains(&query) || ban.user.global_name.as_deref().is_some_and(|name| name.to_lowercase().contains(&query)) || ban.user.id.to_string() == query)
            .collect();
        let loading = allowed && self.bans.bans.is_none();
        let rows: Vec<AnyElement> = shown
            .into_iter()
            .map(|ban| {
                let user = ban.user.clone();
                let name = user.global_name.clone().unwrap_or_else(|| user.name.clone());
                let reason = ban.reason.clone().filter(|reason| !reason.trim().is_empty());
                let revoke_name = name.clone();
                div()
                    .id(SharedString::from(format!("ban-{}", user.id)))
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .hover(move |style| style.bg(c.hover))
                    .child(Avatar::new(avatar_url(user.id, user.avatar, 64), name.clone(), user.id.get()).size(px(40.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_baseline()
                                    .gap(px(8.))
                                    .child(div().truncate().text_size(px(15.)).font_weight(FontWeight::MEDIUM).child(name.clone()))
                                    .when(name != user.name, |this| this.child(div().truncate().text_size(px(13.)).text_color(c.text_muted).child(user.name.clone()))),
                            )
                            .child(div().truncate().text_size(px(13.)).text_color(c.text_muted).child(reason.map(|reason| format!("Reason: {reason}")).unwrap_or_else(|| "No reason given".into()))),
                    )
                    .child(text_button(SharedString::from(format!("ban-revoke-{}", user.id)), "Revoke Ban", c.danger).on_click(cx.listener(move |this, _, _, cx| {
                        this.revoke(user.id, revoke_name.clone());
                        cx.notify();
                    })))
                    .into_any_element()
            })
            .collect();
        let empty = rows.is_empty() && !loading && allowed;

        div()
            .flex()
            .flex_col()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Bans"))
            .child(div().mt(px(8.)).mb(px(20.)).text_size(px(14.)).text_color(c.text_muted).child("Bans are by account. Anyone banned can't join again until the ban is revoked."))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(div().flex_1().child(Input::new(&self.bans.search).h(px(36.)).cleanable(true).prefix(Icon::new(IconName::Search).size(px(14.)).text_color(c.text_muted)).aria_label("Search bans")))
                    .when(allowed && !loading, |this| this.child(div().flex_none().text_size(px(14.)).text_color(c.text_muted).child(format!("{total} banned")))),
            )
            .child(div().mt(px(16.)).flex().flex_col().children(rows))
            .when(loading, |this| this.child(div().py(px(20.)).flex().justify_center().text_size(px(14.)).text_color(c.text_muted).child("Loading…")))
            .when(empty, |this| {
                this.child(
                    div()
                        .py(px(48.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .text_color(c.text_muted)
                        .child(Icon::new(IconName::Gavel).size(px(40.)))
                        .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text).child(if total == 0 { "No bans" } else { "No matches" }))
                        .child(div().text_size(px(14.)).child(if total == 0 { "No one is banned from this server." } else { "No banned user matches your search." })),
                )
            })
    }
}
