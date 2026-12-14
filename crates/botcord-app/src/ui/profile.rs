//! The card that opens when you click someone, in the member list or on a
//! message: their picture, status, roles and when they joined, with a box
//! for sending them a direct message.

use std::collections::HashMap;

use botcord_core::{
    guilds,
    members::{self, Fetched, Presence, Profile, RoleChip},
    messages,
    session::{self, ApiError},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::tz::TimeZone;
use twilight_model::id::{
    Id,
    marker::{GuildMarker, RoleMarker, UserMarker},
};

use super::avatar::{Avatar, fallback_color};
use crate::{
    assets::LOGO,
    session::{MembersChanged, SessionModel},
    theme::ActiveColors,
};

const WIDTH: Pixels = px(300.);
const CARD_RADIUS: Pixels = px(10.);
const BANNER_HEIGHT: Pixels = px(105.);
const AVATAR_SIZE: Pixels = px(80.);
/// The ring of card colour around the avatar.
const AVATAR_RING: Pixels = px(6.);

/// Which way the card opens from the point it was asked for.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Side {
    /// To the left, as from the member list.
    Left,
    /// To the right, as from a message.
    Right,
}

#[derive(Clone, PartialEq, Eq)]
enum DmState {
    Idle,
    Sending,
    Sent,
    Failed(SharedString),
}

struct Opened {
    guild: Id<GuildMarker>,
    user: Id<UserMarker>,
    at: Point<Pixels>,
    side: Side,
    menu: bool,
    picking_role: bool,
    adding_role: Option<Id<RoleMarker>>,
    role_error: Option<SharedString>,
    dm: DmState,
}

/// What the REST API had to say about someone.
enum Fetch {
    Loading,
    Done(Box<Fetched>),
    Failed(SharedString),
}

/// Asks the chat to put an @mention of someone in its message box.
pub struct Mention(pub Id<UserMarker>);

pub struct ProfilePopout {
    session: Entity<SessionModel>,
    opened: Option<Opened>,
    dm: Entity<TextareaState>,
    focus: FocusHandle,
    /// Accounts and memberships fetched this session, for banners and for
    /// people the cache doesn't have.
    fetched: HashMap<(Id<GuildMarker>, Id<UserMarker>), Fetch>,
    tz: TimeZone,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Mention> for ProfilePopout {}

impl ProfilePopout {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let dm = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 4)
                .submit_on_enter(true)
        });
        let subscriptions = vec![
            cx.observe(&session, |this, session, cx| {
                if session.read(cx).cache().is_none() {
                    // Logged out: nothing from that session applies any more.
                    this.opened = None;
                    this.fetched.clear();
                }
                cx.notify();
            }),
            cx.subscribe(&session, |this, _, MembersChanged(guild), cx| {
                if this
                    .opened
                    .as_ref()
                    .is_some_and(|opened| opened.guild == *guild)
                {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&dm, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event {
                    this.send_dm(window, cx);
                }
            }),
        ];
        Self {
            session,
            opened: None,
            dm,
            focus: cx.focus_handle(),
            fetched: HashMap::new(),
            tz: TimeZone::system(),
            _subscriptions: subscriptions,
        }
    }

    /// Shows `user`'s card next to `at`.
    pub fn open(
        &mut self,
        guild: Id<GuildMarker>,
        user: Id<UserMarker>,
        at: Point<Pixels>,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = self
            .opened
            .as_ref()
            .is_some_and(|opened| opened.user == user);
        self.opened = Some(Opened {
            guild,
            user,
            at,
            side,
            menu: false,
            picking_role: false,
            adding_role: None,
            role_error: None,
            dm: DmState::Idle,
        });
        if !same {
            self.dm.update(cx, |dm, cx| dm.set_value("", window, cx));
            self.update_placeholder(window, cx);
        }
        self.fetch(guild, user, window, cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.opened.take().is_some() {
            cx.notify();
        }
    }

    fn profile(&self, cx: &App) -> Option<Profile> {
        let opened = self.opened.as_ref()?;
        let model = self.session.read(cx);
        let viewer = model.viewer()?;
        let fetched = match self.fetched.get(&(opened.guild, opened.user)) {
            Some(Fetch::Done(fetched)) => Some(&**fetched),
            _ => None,
        };
        members::profile(
            model.cache()?,
            opened.guild,
            opened.user,
            viewer,
            model.intents.presences,
            fetched,
        )
    }

    fn update_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(profile) = self.profile(cx) {
            self.dm.update(cx, |dm, cx| {
                dm.set_placeholder(format!("Message @{}", profile.name), window, cx)
            });
        }
    }

    /// Gets their account (the gateway leaves out banners) and, if the
    /// cache doesn't have it, their membership.
    fn fetch(
        &mut self,
        guild: Id<GuildMarker>,
        user: Id<UserMarker>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let key = (guild, user);
        if matches!(
            self.fetched.get(&key),
            Some(Fetch::Loading | Fetch::Done(_))
        ) {
            return;
        }
        let model = self.session.read(cx);
        let Some(api) = model.api() else { return };
        let cached = model
            .cache()
            .is_some_and(|cache| cache.member(guild, user).is_some());
        self.fetched.insert(key, Fetch::Loading);
        let account = session::runtime().spawn(api.user(user));
        let member = (!cached).then(|| session::runtime().spawn(api.member(guild, user)));
        cx.spawn_in(window, async move |this, cx| {
            let account = account
                .await
                .map_err(|error| ApiError::Network(error.to_string()))
                .and_then(|r| r);
            let member = match member {
                Some(member) => member
                    .await
                    .map_err(|error| ApiError::Network(error.to_string()))
                    .and_then(|r| r),
                None => Ok(None),
            };
            let fetch = match (account, member) {
                (Ok(user), Ok(member)) => Fetch::Done(Box::new(Fetched { user, member })),
                (Err(error), _) | (_, Err(error)) => {
                    tracing::warn!(%error, "couldn't load a profile");
                    Fetch::Failed(error.to_string().into())
                }
            };
            this.update_in(cx, |this, window, cx| {
                // Not if logged out in the meantime.
                if let Some(slot) = this.fetched.get_mut(&key) {
                    *slot = fetch;
                    if this
                        .opened
                        .as_ref()
                        .is_some_and(|opened| (opened.guild, opened.user) == key)
                    {
                        this.update_placeholder(window, cx);
                    }
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn send_dm(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let content = self.dm.read(cx).value().trim().to_owned();
        let Some(opened) = &mut self.opened else {
            return;
        };
        if content.is_empty() || opened.dm == DmState::Sending {
            return;
        }
        if content.chars().count() > messages::MAX_LENGTH {
            opened.dm = DmState::Failed(
                format!(
                    "Messages can be at most {} characters.",
                    messages::MAX_LENGTH
                )
                .into(),
            );
            cx.notify();
            return;
        }
        let Some(api) = self.session.read(cx).api() else {
            return;
        };
        let user = opened.user;
        opened.dm = DmState::Sending;
        cx.notify();

        let request = session::runtime().spawn(api.send_dm(user, content));
        cx.spawn_in(window, async move |this, cx| {
            let result = match request.await {
                Ok(result) => result.map(drop),
                Err(error) => Err(ApiError::Network(error.to_string())),
            };
            this.update_in(cx, |this, window, cx| {
                let Some(opened) = this.opened.as_mut().filter(|opened| opened.user == user) else {
                    return;
                };
                match result {
                    Ok(()) => {
                        opened.dm = DmState::Sent;
                        this.dm.update(cx, |dm, cx| dm.set_value("", window, cx));
                    }
                    Err(error) => opened.dm = DmState::Failed(dm_error(&error).into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn add_role(&mut self, role: Id<RoleMarker>, cx: &mut Context<Self>) {
        let Some(opened) = &mut self.opened else {
            return;
        };
        let Some(api) = self.session.read(cx).api() else {
            return;
        };
        if opened.adding_role.is_some() {
            return;
        }
        let (guild, user) = (opened.guild, opened.user);
        opened.adding_role = Some(role);
        opened.role_error = None;
        cx.notify();

        let request = session::runtime().spawn(api.add_role(guild, user, role));
        cx.spawn(async move |this, cx| {
            let result = match request.await {
                Ok(result) => result,
                Err(error) => Err(ApiError::Network(error.to_string())),
            };
            this.update(cx, |this, cx| {
                let Some(opened) = this.opened.as_mut().filter(|opened| opened.user == user) else {
                    return;
                };
                opened.adding_role = None;
                match result {
                    // The member update from the gateway shows the new role.
                    Ok(()) => opened.picking_role = false,
                    Err(error) => opened.role_error = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle_menu(&mut self, cx: &mut Context<Self>) {
        if let Some(opened) = &mut self.opened {
            opened.menu = !opened.menu;
            cx.notify();
        }
    }

    fn toggle_roles(&mut self, cx: &mut Context<Self>) {
        if let Some(opened) = &mut self.opened {
            opened.picking_role = !opened.picking_role;
            opened.role_error = None;
            cx.notify();
        }
    }
}

/// Discord's reasons, in words that say what to do about them.
fn dm_error(error: &ApiError) -> String {
    match error {
        ApiError::Forbidden => "They don't accept direct messages from this bot.".into(),
        ApiError::Rejected(reason) if reason.contains("Cannot send messages to this user") => {
            "They don't accept direct messages from this bot.".into()
        }
        _ => error.to_string(),
    }
}

impl Render for ProfilePopout {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(opened) = &self.opened else {
            return div().into_any_element();
        };
        let c = cx.colors();
        let anchor = match opened.side {
            Side::Left => Anchor::TopRight,
            Side::Right => Anchor::TopLeft,
        };
        let card = div()
            .w(WIDTH)
            .rounded(CARD_RADIUS)
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg();
        let card = match self.profile(cx) {
            Some(profile) => card
                .child(self.render_banner(&profile, cx))
                .child(self.render_body(&profile, opened, window, cx)),
            None => {
                let text: SharedString = match self.fetched.get(&(opened.guild, opened.user)) {
                    Some(Fetch::Failed(error)) => {
                        format!("Couldn't load this profile. {error}").into()
                    }
                    _ => "Loading profile…".into(),
                };
                card.p_4()
                    .text_size(px(14.))
                    .text_color(c.text_muted)
                    .child(text)
            }
        };
        let menu = self
            .profile(cx)
            .filter(|_| opened.menu)
            .map(|profile| self.render_menu(&profile, cx).into_any_element());

        let popout = div()
            .id("profile-popout")
            .relative()
            .track_focus(&self.focus)
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close(cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                    cx.stop_propagation();
                }
            }))
            .child(card)
            .children(menu);

        deferred(
            anchored()
                .position(opened.at)
                .anchor(anchor)
                .snap_to_window_with_margin(px(8.))
                .child(popout),
        )
        .with_priority(5)
        .into_any_element()
    }
}

impl ProfilePopout {
    fn render_banner(&self, profile: &Profile, cx: &mut Context<Self>) -> impl IntoElement {
        // Like Discord: their banner, else the colour they picked, else one
        // that goes with their default picture.
        let color: Hsla = match profile.accent_color {
            Some(color) => rgb(color).into(),
            None => {
                let mut color = fallback_color(profile.id.get());
                color.s *= 0.5;
                color.l = 0.3;
                color
            }
        };
        // Rounded itself: the card's corners don't clip what's inside them.
        let radius = CARD_RADIUS - px(1.);

        div()
            .relative()
            .h(BANNER_HEIGHT)
            .rounded_tl(radius)
            .rounded_tr(radius)
            .bg(color)
            .when_some(profile.banner_url.clone(), |this, url| {
                this.child(
                    img(url)
                        .absolute()
                        .inset_0()
                        .size_full()
                        .rounded_tl(radius)
                        .rounded_tr(radius)
                        .object_fit(ObjectFit::Cover),
                )
            })
            .child(
                div()
                    .id("profile-more")
                    .absolute()
                    .top(px(10.))
                    .right(px(10.))
                    .size(px(32.))
                    .rounded_full()
                    .bg(hsla(0., 0., 0., 0.45))
                    .hover(|style| style.bg(hsla(0., 0., 0., 0.65)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_menu(cx)))
                    .child(
                        Icon::new(IconName::Ellipsis)
                            .size(px(18.))
                            .text_color(white()),
                    ),
            )
    }

    fn render_body(
        &self,
        profile: &Profile,
        opened: &Opened,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = cx.colors();
        let status = profile.presence.and_then(status_color);

        let avatar = div()
            .relative()
            .mt(-(AVATAR_SIZE / 2. + AVATAR_RING))
            .size(AVATAR_SIZE + AVATAR_RING * 2.)
            .rounded_full()
            .bg(c.card)
            .flex()
            .items_center()
            .justify_center()
            .child(
                Avatar::new(
                    profile.avatar_url.clone(),
                    profile.name.clone(),
                    profile.id.get(),
                )
                .size(AVATAR_SIZE),
            )
            .when_some(status, |this, color| {
                this.child(
                    div()
                        .absolute()
                        .right(px(2.))
                        .bottom(px(2.))
                        .size(px(26.))
                        .rounded_full()
                        .bg(c.card)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(div().size(px(16.)).rounded_full().bg(color)),
                )
            });

        let bubble = profile.activity.clone().map(|activity| {
            div()
                .absolute()
                .left(px(112.))
                .top(px(-14.))
                .right(px(16.))
                .px_3()
                .py_2()
                .rounded(px(12.))
                .bg(c.selected)
                .text_size(px(13.))
                .line_height(px(18.))
                .child(div().line_clamp(3).child(activity))
        });

        let name = div()
            .mt(px(10.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .min_w_0()
                    .truncate()
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child(profile.name.clone()),
            )
            .when(profile.bot, |this| {
                this.child(super::member_list::app_tag())
            });

        div()
            .relative()
            .px_4()
            .pb_4()
            .child(avatar)
            .children(bubble)
            .child(name)
            .child(
                div()
                    .mt(px(2.))
                    .text_size(px(14.))
                    .text_color(c.text_muted)
                    .child(profile.username.clone()),
            )
            .child(
                div()
                    .mt(px(14.))
                    .p_3()
                    .rounded(px(8.))
                    .bg(c.chat)
                    .flex()
                    .flex_col()
                    .gap_3()
                    .child(self.render_dates(profile, cx))
                    .child(self.render_roles(profile, opened, cx)),
            )
            .child(self.render_dm(opened, window, cx))
    }

    fn render_dates(&self, profile: &Profile, cx: &App) -> impl IntoElement {
        let c = cx.colors();
        let created = messages::format_date(profile.created, &self.tz);
        let joined = profile
            .joined
            .map(|joined| messages::format_date(joined, &self.tz));
        let guild = &profile.guild;
        let initials: SharedString = guilds::initials(&guild.name).into();
        let server_icon = match guild.icon_url.clone() {
            Some(url) => img(url)
                .size(px(18.))
                .rounded(px(6.))
                .object_fit(ObjectFit::Cover)
                .with_fallback({
                    let initials = initials.clone();
                    move || initials_tile(initials.clone()).into_any_element()
                })
                .into_any_element(),
            None => initials_tile(initials).into_any_element(),
        };

        let date = |icon: AnyElement, text: String| {
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .child(icon)
                .child(text)
        };

        div().child(section_title("Member since", cx)).child(
            div()
                .mt_2()
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(px(13.))
                .child(date(
                    svg()
                        .path(LOGO)
                        .size(px(18.))
                        .text_color(c.text)
                        .into_any_element(),
                    created,
                ))
                .when_some(joined, |this, joined| {
                    this.child(
                        div()
                            .size(px(4.))
                            .rounded_full()
                            .bg(c.text_muted.opacity(0.6)),
                    )
                    .child(date(server_icon, joined))
                }),
        )
    }

    fn render_roles(
        &self,
        profile: &Profile,
        opened: &Opened,
        cx: &mut Context<Self>,
    ) -> impl IntoElement {
        let c = cx.colors();
        let can_add = !profile.assignable.is_empty();
        let chips = profile
            .roles
            .iter()
            .map(|role| role_chip(role, cx).into_any_element());
        let add = can_add.then(|| {
            div()
                .id("add-role")
                .size(px(24.))
                .rounded(px(6.))
                .bg(c.selected)
                .hover(|style| style.bg(c.hover).text_color(c.text))
                .text_color(c.text_muted)
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _, _, cx| this.toggle_roles(cx)))
                .child(
                    Icon::new(if opened.picking_role {
                        IconName::Minus
                    } else {
                        IconName::Plus
                    })
                    .size(px(14.)),
                )
        });

        let picker = opened.picking_role.then(|| {
            let adding = opened.adding_role;
            div()
                .mt_2()
                .pt_2()
                .border_t_1()
                .border_color(c.border)
                .child(
                    div()
                        .text_size(px(12.))
                        .text_color(c.text_muted)
                        .child("Give them a role"),
                )
                .child(div().mt(px(6.)).flex().flex_wrap().gap_1().children(
                    profile.assignable.iter().map(|role| {
                        let id = role.id;
                        role_chip(role, cx)
                            .id(("assign-role", id.get()))
                            .cursor_pointer()
                            .hover(|style| style.bg(c.hover))
                            .when(adding == Some(id), |this| this.opacity(0.5))
                            .on_click(cx.listener(move |this, _, _, cx| this.add_role(id, cx)))
                    }),
                ))
                .when_some(opened.role_error.clone(), |this, error| {
                    this.child(
                        div()
                            .mt(px(6.))
                            .text_size(px(12.))
                            .text_color(c.danger)
                            .child(error),
                    )
                })
        });

        div()
            .when(!profile.roles.is_empty() || can_add, |this| {
                this.child(section_title("Roles", cx)).child(
                    div()
                        .mt_2()
                        .flex()
                        .flex_wrap()
                        .gap_1()
                        .children(chips)
                        .children(add),
                )
            })
            .children(picker)
    }

    fn render_dm(&self, opened: &Opened, _window: &mut Window, cx: &App) -> impl IntoElement {
        let c = cx.colors();
        let status = match &opened.dm {
            DmState::Idle => None,
            DmState::Sending => Some(("Sending…".to_owned(), c.text_muted)),
            DmState::Sent => Some(("Sent.".to_owned(), c.success)),
            DmState::Failed(error) => Some((error.to_string(), c.danger)),
        };
        div()
            .mt_3()
            .child(
                div()
                    .min_h(px(40.))
                    .px_1()
                    .flex()
                    .items_center()
                    .rounded(px(8.))
                    .bg(c.input)
                    .border_1()
                    .border_color(c.border)
                    .text_size(px(14.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .py(px(2.))
                            .child(Textarea::new(&self.dm).appearance(false)),
                    ),
            )
            .when_some(status, |this, (text, color)| {
                this.child(
                    div()
                        .mt(px(6.))
                        .text_size(px(12.))
                        .text_color(color)
                        .child(text),
                )
            })
    }

    fn render_menu(&self, profile: &Profile, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let user = profile.id;
        let username = profile.username.clone();
        let item = |id: &'static str, icon: IconName, label: &'static str| {
            div()
                .id(id)
                .h(px(32.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .hover(|style| style.bg(c.hover))
                .child(Icon::new(icon).size(px(16.)).text_color(c.text_muted))
                .child(label)
        };
        div()
            .absolute()
            .top(px(48.))
            .right(px(10.))
            .w(px(180.))
            .p_1()
            .rounded(px(8.))
            .bg(c.tooltip)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .child(
                item("profile-mention", IconName::AtSign, "Mention").on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.emit(Mention(user));
                        this.close(cx);
                    },
                )),
            )
            .child(
                item("profile-copy-id", IconName::Copy, "Copy user ID").on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(user.to_string()));
                        this.toggle_menu(cx);
                    },
                )),
            )
            .child(
                item("profile-copy-name", IconName::Copy, "Copy username").on_click(cx.listener(
                    move |this, _, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(username.clone()));
                        this.toggle_menu(cx);
                    },
                )),
            )
    }
}

pub fn status_color(presence: Presence) -> Option<Hsla> {
    match presence {
        Presence::Online => Some(rgb(0x43a25a).into()),
        Presence::Idle => Some(rgb(0xf0b232).into()),
        Presence::DoNotDisturb => Some(rgb(0xf23f43).into()),
        // Discord shows no dot on offline members, only fades them.
        Presence::Offline => None,
    }
}

fn section_title(text: &'static str, cx: &App) -> impl IntoElement {
    div()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.colors().text_muted)
        .child(text)
}

fn role_chip(role: &RoleChip, cx: &App) -> Div {
    let c = cx.colors();
    let dot: Hsla = role.color.map_or(c.text_muted, |color| rgb(color).into());
    div()
        .h(px(24.))
        .px_2()
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(6.))
        .bg(c.selected)
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .child(div().flex_none().size(px(10.)).rounded_full().bg(dot))
        .child(role.name.clone())
}

/// A server without an icon, as a tiny version of its tile.
fn initials_tile(initials: SharedString) -> impl IntoElement {
    div()
        .size(px(18.))
        .flex_none()
        .rounded(px(6.))
        .bg(rgb(0x6d74e8))
        .text_color(white())
        .text_size(px(8.))
        .font_weight(FontWeight::BOLD)
        .flex()
        .items_center()
        .justify_center()
        .child(initials)
}
