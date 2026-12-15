//! Server Profile: how the bot looks in this server only — its nickname,
//! avatar, banner and bio.

use botcord_core::community::{self, Member};
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use serde_json::{Value, json};
use twilight_model::{
    guild::Permissions,
    id::{Id, marker::GuildMarker},
};

use super::{ServerSettings, divider, label, overview::IconChange};
use crate::{session::Status, theme::ActiveColors};

pub(super) struct ProfilePage {
    nick: Entity<InputState>,
    bio: Entity<TextareaState>,
    /// The profile as Discord has it, None until it comes in.
    loaded: Option<Member>,
    avatar: IconChange,
    banner: IconChange,
}

impl ProfilePage {
    pub fn new(window: &mut Window, cx: &mut Context<ServerSettings>) -> Self {
        let nick = cx.new(|cx| InputState::new(window, cx).placeholder("No nickname"));
        let bio = cx.new(|cx| TextareaState::new(window, cx).auto_grow(3, 6).placeholder("Tell people about the bot in this server."));
        cx.subscribe(&nick, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        })
        .detach();
        cx.subscribe(&bio, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        })
        .detach();
        Self { nick, bio, loaded: None, avatar: IconChange::Keep, banner: IconChange::Keep }
    }

    fn fill(&mut self, member: Member, window: &mut Window, cx: &mut Context<ServerSettings>) {
        let (nick, bio) = (member.nick.clone().unwrap_or_default(), member.bio.clone().unwrap_or_default());
        self.nick.update(cx, |input, cx| input.set_value(nick, window, cx));
        self.bio.update(cx, |input, cx| input.set_value(bio, window, cx));
        self.loaded = Some(member);
        self.avatar = IconChange::Keep;
        self.banner = IconChange::Keep;
    }

    /// The fields that differ from Discord, as it takes them.
    fn changes(&self, cx: &App) -> Option<Value> {
        let loaded = self.loaded.as_ref()?;
        let mut changes = serde_json::Map::new();
        let nick = self.nick.read(cx).value().trim().to_owned();
        if nick != loaded.nick.clone().unwrap_or_default() {
            changes.insert("nick".into(), if nick.is_empty() { Value::Null } else { json!(nick) });
        }
        let bio = self.bio.read(cx).value().trim().to_owned();
        if bio != loaded.bio.clone().unwrap_or_default() {
            changes.insert("bio".into(), if bio.is_empty() { Value::Null } else { json!(bio) });
        }
        for (key, change) in [("avatar", &self.avatar), ("banner", &self.banner)] {
            match change {
                IconChange::Keep => {}
                IconChange::Remove => {
                    changes.insert(key.into(), Value::Null);
                }
                IconChange::New(_, data) => {
                    changes.insert(key.into(), json!(data));
                }
            }
        }
        Some(Value::Object(changes))
    }

    pub fn dirty(&self, cx: &App) -> bool {
        self.changes(cx).is_some_and(|changes| changes.as_object().is_some_and(|map| !map.is_empty()))
    }
}

impl ServerSettings {
    pub(super) fn load_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let model = self.session.read(cx);
        let (Some(api), Some(bot)) = (model.api(), model.viewer()) else { return };
        self.profile.loaded = None;
        self.run(community::member(&api, guild, bot), |this, member, window, cx| this.profile.fill(member, window, cx), window, cx);
    }

    pub(super) fn save_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        let Some(changes) = self.profile.changes(cx) else { return };
        // A nickname needs its own permission; the rest doesn't.
        if changes.get("nick").is_some() && !self.powers(cx).is_some_and(|powers| powers.can(Permissions::CHANGE_NICKNAME)) {
            self.error = Some("The bot needs Change Nickname to set its nickname.".into());
            cx.notify();
            return;
        }
        self.saving = true;
        self.run(community::edit_profile(&api, guild, changes), |this, _, window, cx| {
            this.nag = false;
            this.load_profile(window, cx);
        }, window, cx);
    }

    pub(super) fn reset_profile(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(member) = self.profile.loaded.clone() {
            self.profile.fill(member, window, cx);
        }
    }

    pub(super) fn render_profile(&self, guild: Id<GuildMarker>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let Some(loaded) = self.profile.loaded.clone() else {
            return div().text_size(px(14.)).text_color(c.text_muted).child("Loading the bot's profile…").into_any_element();
        };
        let Status::Ready(user) = &self.session.read(cx).status else { return div().into_any_element() };
        let user = user.clone();
        let bot = Id::new(user.id);
        let can_nick = self.powers(cx).is_some_and(|powers| powers.can(Permissions::CHANGE_NICKNAME));

        let avatar: ImageSource = match &self.profile.avatar {
            IconChange::New(path, _) => path.clone().into(),
            IconChange::Remove => SharedString::from(user.avatar_url(256)).into(),
            IconChange::Keep => SharedString::from(loaded.avatar.as_deref().map(|hash| community::member_avatar_url(guild, bot, hash)).unwrap_or_else(|| user.avatar_url(256))).into(),
        };
        let banner: Option<ImageSource> = match &self.profile.banner {
            IconChange::New(path, _) => Some(path.clone().into()),
            IconChange::Remove => None,
            IconChange::Keep => loaded.banner.as_deref().map(|hash| SharedString::from(community::member_banner_url(guild, bot, hash)).into()),
        };
        let has_avatar = !matches!(self.profile.avatar, IconChange::Remove) && (loaded.avatar.is_some() || matches!(self.profile.avatar, IconChange::New(..)));
        let has_banner = banner.is_some();
        let nick = self.profile.nick.read(cx).value().trim().to_owned();
        let bio = self.profile.bio.read(cx).value().trim().to_owned();
        let shown_name = if nick.is_empty() { user.name.clone() } else { nick };

        let image_row = |kind: &'static str, has: bool, cx: &mut Context<Self>| {
            let id = |what: &str| SharedString::from(format!("profile-{kind}-{what}"));
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(super::solid_button(id("change"), format!("Change {}", if kind == "avatar" { "Avatar" } else { "Banner" }), c.accent).px(px(16.)).on_click(cx.listener(move |this, _, _, cx| {
                    this.pick_image(cx, move |this, picked| {
                        if kind == "avatar" {
                            this.profile.avatar = picked;
                        } else {
                            this.profile.banner = picked;
                        }
                    });
                })))
                .when(has, |this| {
                    this.child(super::text_button(id("remove"), format!("Remove {}", if kind == "avatar" { "Avatar" } else { "Banner" }), c.text_muted).on_click(cx.listener(move |this, _, _, cx| {
                        if kind == "avatar" {
                            this.profile.avatar = IconChange::Remove;
                        } else {
                            this.profile.banner = IconChange::Remove;
                        }
                        cx.notify();
                    })))
                })
        };

        let form = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .child(label("SERVER NICKNAME", cx))
            .child(Input::new(&self.profile.nick).h(px(40.)).disabled(!can_nick).aria_label("Server Nickname"))
            .when(!can_nick, |this| this.child(div().mt(px(6.)).text_size(px(13.)).text_color(c.text_muted).child("The bot needs Change Nickname for this.")))
            .child(divider(cx))
            .child(label("SERVER AVATAR", cx))
            .child(image_row("avatar", has_avatar, cx))
            .child(divider(cx))
            .child(label("SERVER PROFILE BANNER", cx))
            .child(image_row("banner", has_banner, cx))
            .child(divider(cx))
            .child(label("SERVER BIO", cx))
            .child(div().rounded(px(8.)).bg(c.base).border_1().border_color(c.border).px_2().py_1().child(Textarea::new(&self.profile.bio).appearance(false)));

        let preview = div()
            .w(px(300.))
            .flex_none()
            .flex()
            .flex_col()
            .child(label("PREVIEW", cx))
            .child(
                div()
                    .rounded(px(8.))
                    .overflow_hidden()
                    .bg(c.sidebar)
                    .border_1()
                    .border_color(c.border)
                    .child(
                        div().h(px(106.)).w_full().bg(c.accent).map(|this| match banner {
                            Some(source) => this.child(img(source).size_full().object_fit(ObjectFit::Cover)),
                            None => this,
                        }),
                    )
                    .child(
                        div()
                            .relative()
                            .px(px(16.))
                            .pt(px(48.))
                            .pb(px(16.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(
                                div()
                                    .absolute()
                                    .top(px(-40.))
                                    .left(px(12.))
                                    .size(px(88.))
                                    .rounded_full()
                                    .border(px(6.))
                                    .border_color(c.sidebar)
                                    .bg(c.sidebar)
                                    .overflow_hidden()
                                    .child(img(avatar).size_full().rounded_full().object_fit(ObjectFit::Cover)),
                            )
                            .child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).truncate().child(shown_name))
                            .child(div().text_size(px(14.)).text_color(c.text_muted).child(user.username.clone()))
                            .when(!bio.is_empty(), |this| this.child(div().mt(px(8.)).text_size(px(14.)).line_height(px(18.)).child(bio))),
                    ),
            );

        div()
            .flex()
            .flex_col()
            .child(div().mb(px(8.)).text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Server Profile"))
            .child(div().mb(px(20.)).text_size(px(14.)).text_color(c.text_muted).child("Change how the bot looks in this server only. Everywhere else it keeps its main profile."))
            .child(div().flex().items_start().gap(px(32.)).child(form).child(preview))
            .into_any_element()
    }
}
