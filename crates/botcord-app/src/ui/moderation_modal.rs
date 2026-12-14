//! Kick, ban and time out: asks first, with a reason and, for bans and
//! timeouts, how far back or how long. Opened from member menus.

use botcord_core::{members, messages::avatar_url, session};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::id::{
    Id,
    marker::{GuildMarker, UserMarker},
};

use super::avatar::Avatar;
use crate::{session::SessionModel, theme::ActiveColors};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Kick,
    Ban,
    Timeout,
    Nickname,
}

/// How long a timeout lasts, in seconds.
const DURATIONS: [(&str, i64); 6] = [("60 secs", 60), ("5 mins", 300), ("10 mins", 600), ("1 hour", 3600), ("1 day", 86_400), ("1 week", 604_800)];

/// How far back a ban deletes messages, in seconds.
const DELETE_HISTORY: [(&str, u32); 7] = [
    ("Don't delete any", 0),
    ("Previous hour", 3600),
    ("Previous 6 hours", 21_600),
    ("Previous 12 hours", 43_200),
    ("Previous 24 hours", 86_400),
    ("Previous 3 days", 259_200),
    ("Previous 7 days", 604_800),
];

struct Target {
    kind: Kind,
    guild: Id<GuildMarker>,
    user: Id<UserMarker>,
    name: SharedString,
    username: SharedString,
    avatar: Option<String>,
    server: SharedString,
    /// Whether it's the bot itself, for changing its own nickname.
    own: bool,
}

struct Modals(Entity<ModerationModal>);

impl Global for Modals {}

/// Asks before kicking, banning or timing out `user`.
pub fn open(kind: Kind, guild: Id<GuildMarker>, user: Id<UserMarker>, window: &mut Window, cx: &mut App) {
    if let Some(modal) = cx.try_global::<Modals>().map(|modal| modal.0.clone()) {
        modal.update(cx, |modal, cx| modal.show(kind, guild, user, window, cx));
    }
}

/// Ends someone's timeout straight away, as Discord does without asking.
pub fn remove_timeout(session: &Entity<SessionModel>, guild: Id<GuildMarker>, user: Id<UserMarker>, cx: &mut App) {
    let Some(api) = session.read(cx).api() else { return };
    let request = session::runtime().spawn(api.timeout(guild, user, None));
    cx.background_spawn(async move {
        match request.await {
            Ok(Err(error)) => tracing::warn!(%error, "could not end a timeout"),
            Err(error) => tracing::warn!(%error, "could not end a timeout"),
            Ok(Ok(())) => {}
        }
    })
    .detach();
}

pub struct ModerationModal {
    session: Entity<SessionModel>,
    target: Option<Target>,
    reason: Entity<InputState>,
    duration: usize,
    delete: usize,
    busy: bool,
    error: Option<SharedString>,
    focus: FocusHandle,
}

impl ModerationModal {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Modals(cx.entity()));
        let reason = cx.new(|cx| InputState::new(window, cx));
        Self { session, target: None, reason, duration: 0, delete: 0, busy: false, error: None, focus: cx.focus_handle() }
    }

    fn show(&mut self, kind: Kind, guild: Id<GuildMarker>, user: Id<UserMarker>, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.session.read(cx);
        let Some(cache) = model.cache() else { return };
        let look = members::author_look(cache, guild, user, 64);
        let account = cache.user(user).map(|user| (user.name.clone(), user.avatar));
        let username = account.as_ref().map_or_else(|| user.to_string(), |(name, _)| name.clone());
        let name = look.as_ref().and_then(|look| look.name.clone()).unwrap_or_else(|| username.clone());
        let avatar = look.and_then(|look| look.avatar_url).or_else(|| account.map(|(_, avatar)| avatar_url(user, avatar, 64)));
        let server = cache.guild(guild).map_or_else(|| "the server".to_owned(), |guild| guild.name().to_owned());
        let nick = cache.member(guild, user).and_then(|member| member.nick().map(str::to_owned)).unwrap_or_default();
        let own = model.viewer() == Some(user);
        let placeholder = cache.user(user).map(|user| user.global_name.clone().unwrap_or_else(|| user.name.clone())).unwrap_or_default();
        self.target = Some(Target { kind, guild, user, name: name.into(), username: username.into(), avatar, server: server.into(), own });
        self.duration = 0;
        self.delete = 0;
        self.busy = false;
        self.error = None;
        // The nickname box starts with the one they have.
        let value = if kind == Kind::Nickname { nick } else { String::new() };
        self.reason.update(cx, |reason, cx| {
            reason.set_value(value, window, cx);
            reason.set_placeholder(if kind == Kind::Nickname { placeholder } else { String::new() }, window, cx);
            reason.focus(window, cx);
        });
        if kind == Kind::Timeout {
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.target.take().is_some() {
            cx.notify();
        }
    }

    /// Saves `nick`, or with `None` goes back to their name.
    fn save_nickname(&mut self, nick: Option<String>, cx: &mut Context<Self>) {
        let Some(target) = &self.target else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        if self.busy {
            return;
        }
        let request = session::runtime().spawn(api.set_nickname(target.guild, target.user, target.own, nick));
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = request.await.map_err(|error| error.to_string()).and_then(|result| result.map_err(|error| match error {
                session::ApiError::Forbidden => "The bot doesn't have permission to change this nickname.".to_owned(),
                error => error.to_string(),
            }));
            this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => this.target = None,
                    Err(error) => this.error = Some(format!("Couldn't change the nickname: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        let Some(target) = &self.target else { return };
        if target.kind == Kind::Nickname {
            let nick = self.reason.read(cx).value().trim().to_owned();
            if nick.chars().count() > 32 {
                self.error = Some("Nicknames can be at most 32 characters.".into());
                cx.notify();
                return;
            }
            self.save_nickname((!nick.is_empty()).then_some(nick), cx);
            return;
        }
        let Some(api) = self.session.read(cx).api() else { return };
        if self.busy {
            return;
        }
        let reason = self.reason.read(cx).value().trim().to_owned();
        let reason = (!reason.is_empty()).then_some(reason);
        let (guild, user) = (target.guild, target.user);
        let request = match target.kind {
            Kind::Kick => api.kick(guild, user, reason),
            Kind::Ban => api.ban(guild, user, DELETE_HISTORY[self.delete].1, reason),
            Kind::Timeout => {
                let until = jiff::Timestamp::now().as_second() + DURATIONS[self.duration].1;
                api.timeout(guild, user, Some(until))
            }
            Kind::Nickname => return,
        };
        let what = match target.kind {
            Kind::Kick => "kick",
            Kind::Ban => "ban",
            Kind::Timeout | Kind::Nickname => "time out",
        };
        self.busy = true;
        self.error = None;
        cx.notify();
        let request = session::runtime().spawn(request);
        cx.spawn(async move |this, cx| {
            let result = request.await.map_err(|error| error.to_string()).and_then(|result| result.map_err(|error| match error {
                session::ApiError::Forbidden => format!("The bot doesn't have permission to {what} them."),
                error => error.to_string(),
            }));
            this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(()) => this.target = None,
                    Err(error) => this.error = Some(format!("Couldn't {what} them: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for ModerationModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(target) = &self.target else { return div().into_any_element() };
        let c = cx.colors();
        let (title, text, action) = match target.kind {
            Kind::Kick => (
                format!("Kick {} from {}", target.name, target.server),
                format!("Are you sure you want to kick @{} from the server? They will be able to rejoin again with a new invite.", target.username),
                "Kick",
            ),
            Kind::Ban => (
                format!("Ban {}?", target.name),
                format!("Are you sure you want to ban @{} from {}? They won't be able to come back unless unbanned.", target.username, target.server),
                "Ban",
            ),
            Kind::Timeout => (
                format!("Timeout {}", target.name),
                "Members who are in timeout are temporarily not allowed to chat or react in text channels, or to join voice.".to_owned(),
                "Timeout",
            ),
            Kind::Nickname => (
                "Change Nickname".to_owned(),
                if target.own { format!("How the bot shows up in {}.", target.server) } else { format!("How @{} shows up in {}.", target.username, target.server) },
                "Save",
            ),
        };
        let nickname = target.kind == Kind::Nickname;
        let label = |text: &'static str| div().mt_4().mb_2().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child(text);
        let chip = |id: (&'static str, usize), text: &'static str, picked: bool| {
            div()
                .id(id)
                .h(px(32.))
                .px_3()
                .flex()
                .items_center()
                .rounded(px(8.))
                .border_1()
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .when(picked, |this| this.bg(c.accent.opacity(0.18)).border_color(c.accent))
                .when(!picked, |this| this.border_color(c.border).hover(|style| style.bg(c.hover)))
                .child(text)
        };
        let choices = match target.kind {
            Kind::Kick | Kind::Nickname => None,
            Kind::Ban => Some(
                div()
                    .child(label("DELETE MESSAGE HISTORY"))
                    .child(div().flex().flex_wrap().gap_2().children(DELETE_HISTORY.iter().enumerate().map(|(ix, (text, _))| {
                        chip(("ban-delete", ix), text, ix == self.delete).on_click(cx.listener(move |this, _, _, cx| {
                            this.delete = ix;
                            cx.notify();
                        }))
                    }))),
            ),
            Kind::Timeout => Some(
                div()
                    .child(label("DURATION"))
                    .child(div().flex().flex_wrap().gap_2().children(DURATIONS.iter().enumerate().map(|(ix, (text, _))| {
                        chip(("timeout-duration", ix), text, ix == self.duration).on_click(cx.listener(move |this, _, _, cx| {
                            this.duration = ix;
                            cx.notify();
                        }))
                    }))),
            ),
        };
        // Discord's timeout endpoint takes a reason too, but BotCord's API
        // call doesn't send one yet, so it isn't asked for.
        let reason = match target.kind {
            Kind::Timeout => None,
            Kind::Nickname => Some(
                div().child(label("NICKNAME")).child(Input::new(&self.reason)).child(
                    div()
                        .id("reset-nickname")
                        .mt_2()
                        .text_size(px(13.))
                        .text_color(c.link)
                        .cursor_pointer()
                        .hover(|this| this.underline())
                        .child("Reset Nickname")
                        .on_click(cx.listener(|this, _, _, cx| this.save_nickname(None, cx))),
                ),
            ),
            _ => Some(div().child(label("REASON")).child(Input::new(&self.reason))),
        };
        let button = |id: &'static str, label: SharedString| {
            div().id(id).h(px(38.)).px_4().flex().items_center().rounded(px(8.)).cursor_pointer().font_weight(FontWeight::MEDIUM).text_size(px(14.)).child(label)
        };
        let dialog = div()
            .id("moderation-dialog")
            .w(px(440.))
            .max_w_full()
            .rounded(px(12.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .p_4()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_3()
                            .child(Avatar::new(target.avatar.clone().unwrap_or_default(), target.name.clone(), target.user.get()).size(px(40.)))
                            .child(div().flex_1().min_w_0().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(title)),
                    )
                    .child(div().mt_3().text_color(c.text_muted).child(text))
                    .children(choices)
                    .children(reason)
                    .children(self.error.clone().map(|error| div().mt_3().text_size(px(13.)).text_color(c.danger).child(error))),
            )
            .child(
                div()
                    .p_4()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .bg(c.sidebar)
                    .child(button("moderation-cancel", "Cancel".into()).hover(|this| this.underline()).on_click(cx.listener(|this, _, _, cx| this.close(cx))))
                    .child(
                        button("moderation-confirm", if self.busy { "Working…".into() } else { action.into() })
                            .bg(if nickname { c.accent } else { c.danger })
                            .text_color(white())
                            .when(self.busy, |this| this.opacity(0.5))
                            .when(!self.busy, |this| this.hover(|this| this.opacity(0.85)))
                            .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                    ),
            );

        div()
            .id("moderation-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| match event.keystroke.key.as_str() {
                "escape" => {
                    this.close(cx);
                    cx.stop_propagation();
                }
                "enter" => {
                    this.confirm(cx);
                    cx.stop_propagation();
                }
                _ => {}
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            .bg(hsla(0., 0., 0., 0.62))
            .flex()
            .items_center()
            .justify_center()
            .child(dialog)
            .into_any_element()
    }
}
