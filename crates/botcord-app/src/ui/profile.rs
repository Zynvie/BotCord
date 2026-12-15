//! The card that opens when you click someone, in the member list or on a
//! message: their picture, status, roles and when they joined, with a box
//! for sending them a direct message.

use std::{cell::Cell, collections::HashMap, rc::Rc, time::Duration};

use botcord_core::{
    dms::DmChannel,
    guilds,
    members::{self, ActivityCard, Fetched, Presence, Profile, RoleChip},
    messages,
    session::{self, ApiError},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use jiff::tz::TimeZone;
use twilight_model::id::{
    Id,
    marker::{GuildMarker, RoleMarker, UserMarker},
};

use super::{
    avatar::{Avatar, fallback_color},
    rich_text::RichText,
    scroll_list::ScrollList,
    tooltip::{Tooltip, TooltipExt as _},
};
use crate::{
    assets::{GAMEPAD, LOGO},
    session::{MembersChanged, SessionModel},
    theme::ActiveColors,
};

const WIDTH: f32 = 340.;
const CARD_RADIUS: f32 = 10.;
const BANNER_HEIGHT: f32 = 120.;
const AVATAR_SIZE: f32 = 84.;
/// How many lines of a bio show before "View Full Bio".
const BIO_LINES: usize = 3;
/// The ring of card color around the avatar.
const AVATAR_RING: f32 = 6.;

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
    /// `None` when opened from a DM.
    guild: Option<Id<GuildMarker>>,
    user: Id<UserMarker>,
    at: Point<Pixels>,
    side: Side,
    menu: bool,
    picking_role: bool,
    /// The role being given or taken away.
    changing_role: Option<Id<RoleMarker>>,
    role_error: Option<SharedString>,
    dm: DmState,
    full_bio: bool,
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
    fetched: HashMap<(Option<Id<GuildMarker>>, Id<UserMarker>), Fetch>,
    tz: TimeZone,
    /// Redraws every second while open, for activity timers.
    ticker: Option<Task<()>>,
    /// The search box in the add-role dropdown.
    role_search: Entity<InputState>,
    /// Where the add-role button and its dropdown were last drawn, to put
    /// the dropdown under the button and to tell clicks in it from clicks
    /// outside the card.
    add_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    dropdown_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Where the ⋯ button was drawn, so pressing it toggles its menu rather
    /// than counting as a click outside.
    more_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<Mention> for ProfilePopout {}

impl ProfilePopout {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Popouts(cx.entity()));
        let dm = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 4).submit_on_enter(true));
        let role_search = cx.new(|cx| InputState::new(window, cx).placeholder("Role"));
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
                if this.opened.as_ref().is_some_and(|opened| opened.guild == Some(*guild)) {
                    cx.notify();
                }
            }),
            cx.subscribe_in(&dm, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { shift: false, .. } = event {
                    this.send_dm(window, cx);
                }
            }),
            cx.subscribe(&role_search, |this, _, event: &InputEvent, cx| match event {
                // Enter gives them the first role found.
                InputEvent::PressEnter { .. } => {
                    if let Some(role) = this.profile(cx).and_then(|profile| this.found_roles(&profile, cx).first().map(|role| role.id)) {
                        this.change_role(role, true, cx);
                    }
                }
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        ];
        Self {
            session,
            opened: None,
            dm,
            focus: cx.focus_handle(),
            fetched: HashMap::new(),
            tz: TimeZone::system(),
            ticker: None,
            role_search,
            add_bounds: Rc::default(),
            dropdown_bounds: Rc::default(),
            more_bounds: Rc::default(),
            _subscriptions: subscriptions,
        }
    }

    /// Shows `user`'s card next to `at`.
    pub fn open(
        &mut self,
        guild: Option<Id<GuildMarker>>,
        user: Id<UserMarker>,
        at: Point<Pixels>,
        side: Side,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let same = self.opened.as_ref().is_some_and(|opened| opened.user == user);
        self.opened = Some(Opened {
            guild,
            user,
            at,
            side,
            menu: false,
            picking_role: false,
            changing_role: None,
            role_error: None,
            dm: DmState::Idle,
            full_bio: false,
        });
        if !same {
            self.dm.update(cx, |dm, cx| dm.set_value("", window, cx));
            self.update_placeholder(window, cx);
        }
        self.fetch(guild, user, window, cx);
        self.tick(cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Keeps activity timers counting while the card is open.
    fn tick(&mut self, cx: &mut Context<Self>) {
        // A new one replaces any old one.
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let open = this
                    .update(cx, |this, cx| {
                        let timed = this.profile(cx).is_some_and(|profile| profile.activities.iter().any(|a| a.started.is_some()));
                        if timed {
                            cx.notify();
                        }
                        this.opened.is_some()
                    })
                    .unwrap_or(false);
                if !open {
                    break;
                }
            }
        }));
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        self.ticker = None;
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
        members::profile(model.cache()?, opened.guild, opened.user, viewer, model.intents.presences, fetched)
    }

    fn update_placeholder(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(profile) = self.profile(cx) {
            self.dm.update(cx, |dm, cx| dm.set_placeholder(format!("Message @{}", profile.name), window, cx));
        }
    }

    /// Gets their account (the gateway leaves out banners) and, if the
    /// cache doesn't have it, their membership.
    fn fetch(&mut self, guild: Option<Id<GuildMarker>>, user: Id<UserMarker>, window: &mut Window, cx: &mut Context<Self>) {
        let key = (guild, user);
        if matches!(self.fetched.get(&key), Some(Fetch::Loading | Fetch::Done(_))) {
            return;
        }
        let model = self.session.read(cx);
        let Some(api) = model.api() else { return };
        // Out of a server there's no membership to get.
        let need_member = guild.filter(|guild| !model.cache().is_some_and(|cache| cache.member(*guild, user).is_some()));
        self.fetched.insert(key, Fetch::Loading);
        let account = session::runtime().spawn(api.user(user));
        let bio_api = api.clone();
        let member = need_member.map(|guild| session::runtime().spawn(api.member(guild, user)));
        cx.spawn_in(window, async move |this, cx| {
            let account = account.await.map_err(|error| ApiError::Network(error.to_string())).and_then(|r| r);
            let member = match member {
                Some(member) => member.await.map_err(|error| ApiError::Network(error.to_string())).and_then(|r| r),
                None => Ok(None),
            };
            // Only bots have a bio a bot can read: their application's description.
            let bio = match &account {
                Ok(account) if account.bot => {
                    session::runtime().spawn(bio_api.bot_bio(account.id)).await.ok().and_then(Result::ok).flatten()
                }
                _ => None,
            };
            let fetch = match (account, member) {
                (Ok(user), Ok(member)) => Fetch::Done(Box::new(Fetched { user, member, bio })),
                (Err(error), _) | (_, Err(error)) => {
                    tracing::warn!(%error, "couldn't load a profile");
                    Fetch::Failed(error.to_string().into())
                }
            };
            this.update_in(cx, |this, window, cx| {
                // Not if logged out in the meantime.
                if let Some(slot) = this.fetched.get_mut(&key) {
                    *slot = fetch;
                    if this.opened.as_ref().is_some_and(|opened| (opened.guild, opened.user) == key) {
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
        let Some(opened) = &mut self.opened else { return };
        if content.is_empty() || opened.dm == DmState::Sending {
            return;
        }
        if content.chars().count() > messages::MAX_LENGTH {
            opened.dm = DmState::Failed(format!("Messages can be at most {} characters.", messages::MAX_LENGTH).into());
            cx.notify();
            return;
        }
        let Some(api) = self.session.read(cx).api() else { return };
        let user = opened.user;
        opened.dm = DmState::Sending;
        cx.notify();

        let request = session::runtime().spawn(api.send_dm(user, content));
        cx.spawn_in(window, async move |this, cx| {
            let result = match request.await {
                Ok(result) => result,
                Err(error) => Err(ApiError::Network(error.to_string())),
            };
            this.update_in(cx, |this, window, cx| {
                // Their DM goes in the DM list, as Discord does.
                if let Ok(message) = &result {
                    let account = this.fetched.iter().find_map(|((_, id), fetch)| match fetch {
                        Fetch::Done(fetched) if *id == user => Some(fetched.user.clone()),
                        _ => None,
                    });
                    if let Some(account) = account {
                        let dm = DmChannel { last_message: message.id.get(), ..DmChannel::new(message.channel_id.get(), &account) };
                        this.session.update(cx, |session, cx| session.remember_dm(dm, false, cx));
                    }
                }
                let Some(opened) = this.opened.as_mut().filter(|opened| opened.user == user) else { return };
                match result {
                    Ok(_) => {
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

    /// Gives them `role`, or takes it away.
    fn change_role(&mut self, role: Id<RoleMarker>, add: bool, cx: &mut Context<Self>) {
        let Some(opened) = &mut self.opened else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        if opened.changing_role.is_some() {
            return;
        }
        let (Some(guild), user) = (opened.guild, opened.user) else { return };
        opened.changing_role = Some(role);
        opened.role_error = None;
        cx.notify();

        let call = if add { api.add_role(guild, user, role) } else { api.remove_role(guild, user, role) };
        let request = session::runtime().spawn(call);
        cx.spawn(async move |this, cx| {
            let result = match request.await {
                Ok(result) => result,
                Err(error) => Err(ApiError::Network(error.to_string())),
            };
            this.update(cx, |this, cx| {
                let Some(opened) = this.opened.as_mut().filter(|opened| opened.user == user) else { return };
                opened.changing_role = None;
                match result {
                    // The member update from the gateway shows the change.
                    Ok(()) => opened.picking_role &= !add,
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

    fn toggle_roles(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(opened) = &mut self.opened else { return };
        opened.picking_role = !opened.picking_role;
        opened.role_error = None;
        if opened.picking_role {
            self.role_search.update(cx, |search, cx| search.set_value("", window, cx));
            window.focus(&self.role_search.read(cx).focus_handle(cx), cx);
        } else {
            self.dropdown_bounds.set(None);
            window.focus(&self.focus, cx);
        }
        cx.notify();
    }

    /// The roles they could be given that match the search.
    fn found_roles<'a>(&self, profile: &'a Profile, cx: &App) -> Vec<&'a RoleChip> {
        let query = self.role_search.read(cx).value().trim().to_lowercase();
        profile.assignable.iter().filter(|role| role.name.to_lowercase().contains(&query)).collect()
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
            .w(px(WIDTH))
            .rounded(px(CARD_RADIUS))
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
                    Some(Fetch::Failed(error)) => format!("Couldn't load this profile. {error}").into(),
                    _ => "Loading profile…".into(),
                };
                card.p_4().text_size(px(14.)).text_color(c.text_muted).child(text)
            }
        };
        let menu = self.profile(cx).filter(|_| opened.menu).map(|profile| self.render_menu(&profile, cx).into_any_element());
        if !opened.picking_role {
            self.dropdown_bounds.set(None);
        }
        let dropdown = self
            .profile(cx)
            .filter(|_| opened.picking_role)
            .map(|profile| self.render_role_dropdown(&profile, opened.changing_role, cx).into_any_element());

        let popout = div()
            .id("profile-popout")
            .relative()
            .track_focus(&self.focus)
            .occlude()
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                // The role dropdown hangs out of the card.
                if !this.dropdown_bounds.get().is_some_and(|bounds| bounds.contains(&event.position)) {
                    this.close(cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    if this.opened.as_ref().is_some_and(|opened| opened.picking_role) {
                        this.toggle_roles(window, cx);
                    } else {
                        this.close(cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .child(card)
            .children(menu)
            .children(dropdown);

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
        // Like Discord: their banner, else the color they picked, else one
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
        let radius = px(CARD_RADIUS) - px(1.);

        div()
            .relative()
            .h(px(BANNER_HEIGHT))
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
                    .child(bounds_recorder(self.more_bounds.clone()))
                    .child(Icon::new(IconName::Ellipsis).size(px(18.)).text_color(white())),
            )
    }

    fn render_body(&self, profile: &Profile, opened: &Opened, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let flair = self.session.read(cx).cache().and_then(|cache| botcord_core::names::cached_flair(cache, profile.id)).unwrap_or_default();

        // Offline is a hollow gray ring, like Discord's.
        let status = profile.presence.map(|presence| match status_color(presence) {
            Some(color) => div().size(px(16.)).rounded_full().bg(color),
            None => div().size(px(16.)).rounded_full().border(px(4.)).border_color(rgb(0x82838b)),
        });
        let avatar = div()
            .relative()
            .mt(-(px(AVATAR_SIZE) / 2. + px(AVATAR_RING)))
            .size(px(AVATAR_SIZE) + px(AVATAR_RING) * 2.)
            .rounded_full()
            .bg(c.card)
            .flex()
            .items_center()
            .justify_center()
            .child(Avatar::new(profile.avatar_url.clone(), profile.name.clone(), profile.id.get()).size(px(AVATAR_SIZE)).decoration(flair.decoration.clone()).motion(super::avatar::Motion::Always))
            .when_some(status, |this, dot| {
                this.child(
                    div()
                        .absolute()
                        .right(px(3.))
                        .bottom(px(3.))
                        .size(px(26.))
                        .rounded_full()
                        .bg(c.card)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(dot),
                )
            });

        // Beside the avatar, a little above the banner's edge, with two
        // thought dots toward it, as in Discord. The avatar's pull upwards
        // carries this box up with it, so it counts from the avatar's top.
        let bubble = profile.custom_status.clone().map(|activity| {
            let dot = |size: f32, left: f32, top: f32| div().absolute().left(px(left)).top(px(top)).size(px(size)).rounded_full().bg(c.selected);
            div()
                .absolute()
                .left(px(118.))
                .top(px(AVATAR_SIZE / 2. + AVATAR_RING - 20.))
                .right(px(16.))
                .px_3()
                .py_2()
                .rounded(px(12.))
                .bg(c.selected)
                .text_size(px(13.))
                .line_height(px(18.))
                .child(dot(8., -1., -17.))
                .child(dot(16., 19., -10.))
                .child(div().line_clamp(3).child(activity))
        });

        let name = div()
            .mt(px(12.))
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().min_w_0().truncate().text_size(px(20.)).line_height(px(24.)).font_weight(FontWeight::BOLD).child(profile.name.clone()))
            .when(profile.bot, |this| this.child(super::member_list::app_tag(profile.verified, ("profile-app-tag", profile.id.get()))))
            .when_some(flair.tag.as_ref(), |this, tag| this.child(super::names::server_tag(tag, ("profile-server-tag", profile.id.get()), cx)));

        div()
            .relative()
            .px_4()
            .pb_4()
            .child(avatar)
            .children(bubble)
            .child(name)
            .child(username_row(&profile.username, &profile.badges, ("profile-badge", profile.id.get()), cx))
            .child(self.render_mutual(profile, cx))
            .children(self.render_bio(profile, opened, cx))
            .children(profile.activities.iter().map(|activity| activity_card(activity, cx)))
            // Discord keeps this for the full profile; BotCord has no full
            // profile, so it stays on the card.
            .child(div().mt(px(14.)).child(self.render_dates(profile, cx)))
            .children(profile.guild.is_some().then(|| self.render_roles(profile, opened, cx)))
            .child(self.render_dm(opened, window, cx))
    }

    /// The servers they share with the bot: a few icons, then the count.
    fn render_mutual(&self, profile: &Profile, cx: &App) -> impl IntoElement {
        let c = cx.colors();
        let count = profile.mutual.len();
        let names = profile.mutual.iter().map(|guild| guild.name.as_str()).collect::<Vec<_>>().join(", ");
        let icons = profile.mutual.iter().take(3).enumerate().map(|(ix, guild)| {
            let initials: SharedString = guilds::initials(&guild.name).into();
            let icon = match guild.icon_url.clone() {
                Some(url) => img(url)
                    .size_full()
                    .rounded_full()
                    .object_fit(ObjectFit::Cover)
                    .with_fallback({
                        let initials = initials.clone();
                        move || initials_tile(initials.clone()).into_any_element()
                    })
                    .into_any_element(),
                None => initials_tile(initials).into_any_element(),
            };
            // Each overlaps the one before, with a ring of card color between.
            div()
                .size(px(20.))
                .flex_none()
                .when(ix > 0, |this| this.ml(px(-6.)))
                .rounded_full()
                .border_2()
                .border_color(c.card)
                .bg(c.card)
                .overflow_hidden()
                .child(icon)
        });
        let text = if count == 1 { "1 Mutual Server".to_owned() } else { format!("{count} Mutual Servers") };
        div()
            .id("profile-mutual")
            .mt(px(12.))
            .flex()
            .items_center()
            .gap(px(6.))
            .text_size(px(14.))
            .text_color(c.text_muted)
            .child(div().flex().items_center().children(icons))
            .child(text)
            .with_tooltip("profile-mutual-tip", Tooltip::text(names))
    }

    /// A bot's description, cut to a few lines with a way to read the rest.
    fn render_bio(&self, profile: &Profile, opened: &Opened, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let bio = profile.bio.as_deref()?;
        let c = cx.colors();
        let long = bio.lines().count() > BIO_LINES || bio.chars().count() > 120;
        let mut text = RichText::new(SharedString::from(format!("profile-bio-{}", profile.id)));
        for segment in messages::links(bio) {
            text = match segment {
                messages::Segment::Link(url) => text.link(url, url.to_owned()),
                messages::Segment::Text(plain) => text.text(plain),
                _ => text,
            };
        }
        let body = div().text_size(px(14.)).line_height(px(18.)).child(text);
        Some(
            div()
                .mt(px(12.))
                .child(if opened.full_bio || !long {
                    body.into_any_element()
                } else {
                    // A height of so many lines: clamping doesn't reach into the text's own element.
                    body.max_h(px(18.) * BIO_LINES as f32).overflow_hidden().into_any_element()
                })
                .when(long, |this| {
                    this.child(
                        div()
                            .id("profile-full-bio")
                            .mt(px(10.))
                            .text_size(px(14.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .cursor_pointer()
                            .hover(|style| style.underline())
                            .child(if opened.full_bio { "Show Less" } else { "View Full Bio" })
                            .on_click(cx.listener(|this, _, _, cx| {
                                if let Some(opened) = &mut this.opened {
                                    opened.full_bio = !opened.full_bio;
                                    cx.notify();
                                }
                            })),
                    )
                })
                .text_color(c.text),
        )
    }

    fn render_dates(&self, profile: &Profile, cx: &App) -> impl IntoElement {
        let c = cx.colors();
        let created = messages::format_date(profile.created, &self.tz);
        // When they joined the server it was opened from; none from a DM.
        let joined = profile.guild.as_ref().zip(profile.joined).map(|(guild, joined)| (guild, messages::format_date(joined, &self.tz)));
        let server_icon = |guild: &guilds::GuildSummary| {
        let initials: SharedString = guilds::initials(&guild.name).into();
        let server_icon = match guild.icon_url.clone() {
            Some(url) => img(url)
                .size_full()
                .rounded(px(6.))
                .object_fit(ObjectFit::Cover)
                .with_fallback({
                    let initials = initials.clone();
                    move || initials_tile(initials.clone()).into_any_element()
                })
                .into_any_element(),
            None => initials_tile(initials).into_any_element(),
        };
        div().size(px(18.)).flex_none().child(server_icon)
        };

        let date = |icon: AnyElement, text: String| {
            div().flex().items_center().gap(px(6.)).child(icon).child(text)
        };

        div()
            .child(section_title("Member Since", cx))
            .child(
                div()
                    .mt_2()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(13.))
                    .child(date(svg().path(LOGO).size(px(18.)).text_color(c.text).into_any_element(), created))
                    .when_some(joined, |this, (guild, joined)| {
                        this.child(div().size(px(4.)).rounded_full().bg(c.text_muted.opacity(0.6)))
                            .child(date(server_icon(guild).into_any_element(), joined))
                    }),
            )
    }

    fn render_roles(&self, profile: &Profile, opened: &Opened, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let can_add = !profile.assignable.is_empty();
        let changing = opened.changing_role;
        let chips: Vec<_> = profile.roles.iter().map(|role| self.held_role(role, changing, cx)).collect();
        let add = can_add.then(|| {
            div()
                .id("add-role")
                .relative()
                .size(px(24.))
                .rounded(px(6.))
                .bg(c.selected)
                .hover(|style| style.bg(c.hover).text_color(c.text))
                .text_color(c.text_muted)
                .cursor_pointer()
                .flex()
                .items_center()
                .justify_center()
                .on_click(cx.listener(|this, _, window, cx| this.toggle_roles(window, cx)))
                .child(Icon::new(IconName::Plus).size(px(14.)))
                .child(bounds_recorder(self.add_bounds.clone()))
        });

        let error = opened.role_error.clone().map(|error| div().mt(px(6.)).text_size(px(12.)).text_color(c.danger).child(error));

        // Without roles, Discord offers "+ Add role" in words.
        let add_words = (can_add && profile.roles.is_empty()).then(|| {
            div()
                .id("add-role-words")
                .flex()
                .items_center()
                .gap_1()
                .text_size(px(14.))
                .text_color(c.text_muted)
                .cursor_pointer()
                .hover(|style| style.text_color(c.text))
                .relative()
                .on_click(cx.listener(|this, _, window, cx| this.toggle_roles(window, cx)))
                .child(Icon::new(IconName::Plus).size(px(16.)))
                .child("Add role")
                .child(bounds_recorder(self.add_bounds.clone()))
        });
        let add = add.filter(|_| !profile.roles.is_empty());
        div()
            .mt(px(14.))
            .when(!profile.roles.is_empty() || can_add, |this| {
                this.child(section_title("Roles", cx))
                    .child(div().mt_2().flex().flex_wrap().gap_1().children(chips).children(add).children(add_words))
            })
            .children(error)
    }

    /// The roles they could be given, under the add button, with a search
    /// box like Discord's.
    fn render_role_dropdown(&self, profile: &Profile, changing: Option<Id<RoleMarker>>, cx: &mut Context<Self>) -> impl IntoElement {
        const ROW: f32 = 32.;
        const MAX_ROWS: f32 = 8.;
        let c = cx.colors();
        let roles = self.found_roles(profile, cx);
        let rows = div().p_1().children(roles.iter().map(|role| {
            let id = role.id;
            let dot: Hsla = role.color.map_or(c.text_muted, |color| rgb(color).into());
            div()
                .id(("assign-role", id.get()))
                .h(px(ROW))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .hover(|style| style.bg(c.hover))
                .when(changing == Some(id), |this| this.opacity(0.5))
                .on_click(cx.listener(move |this, _, _, cx| this.change_role(id, true, cx)))
                .child(div().flex_none().size(px(12.)).rounded_full().bg(dot))
                .child(div().min_w_0().truncate().child(role.name.clone()))
        }));
        let list = if roles.is_empty() {
            div().p_3().text_size(px(13.)).text_color(c.text_muted).child("No roles found").into_any_element()
        } else {
            let height = px(roles.len() as f32 * ROW + 8.).min(px(MAX_ROWS * ROW + 8.));
            div().h(height).child(ScrollList::new("role-dropdown-list", rows)).into_any_element()
        };
        let button = self.add_bounds.get().unwrap_or_default();
        let add_bounds = self.add_bounds.clone();

        // Under the button, or above it if there's no room below.
        anchored().attach(button, Anchor::BottomLeft).anchor(Anchor::TopLeft).offset(point(px(0.), px(6.))).snap_to_window_with_margin(px(8.)).child(
            div()
                .id("role-dropdown")
                .relative()
                .occlude()
                .w(px(250.))
                .rounded(px(8.))
                .bg(c.tooltip)
                .border_1()
                .border_color(c.border)
                .shadow_lg()
                .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    // Clicking the add button again closes it through the button.
                    let on_button = add_bounds.get().is_some_and(|bounds| bounds.contains(&event.position));
                    if !on_button && this.opened.as_ref().is_some_and(|opened| opened.picking_role) {
                        this.toggle_roles(window, cx);
                    }
                }))
                .child(div().p_2().border_b_1().border_color(c.border).child(Input::new(&self.role_search).cleanable(true)))
                .child(list)
                .child(bounds_recorder(self.dropdown_bounds.clone())),
        )
    }

    /// One of their roles. If the bot can take it away, its dot turns into
    /// an ✕ on hover, like Discord's.
    fn held_role(&self, role: &RoleChip, changing: Option<Id<RoleMarker>>, cx: &mut Context<Self>) -> AnyElement {
        if !role.manageable {
            return role_chip(role, cx).into_any_element();
        }
        let c = cx.colors();
        let id = role.id;
        let group: SharedString = format!("role-{id}").into();
        let dot: Hsla = role.color.map_or(c.text_muted, |color| rgb(color).into());
        let remove = div()
            .id(("remove-role", id.get()))
            .flex_none()
            .size(px(14.))
            .rounded_full()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, _, cx| this.change_role(id, false, cx)))
            .child(div().size(px(10.)).rounded_full().bg(dot).group_hover(group.clone(), |style| style.invisible()))
            .child(
                div()
                    .absolute()
                    .invisible()
                    .group_hover(group.clone(), |mut style| {
                        style.visibility = Some(Visibility::Visible);
                        style
                    })
                    .child(Icon::new(IconName::X).size(px(12.)).text_color(c.text)),
            )
            .with_tooltip(("remove-role-tip", id.get()), Tooltip::text("Remove Role"));
        role_chip_base(role, cx)
            .id(("role", id.get()))
            .group(group)
            .when(changing == Some(id), |this| this.opacity(0.5))
            .child(div().relative().child(remove))
            .child(role.name.clone())
            .into_any_element()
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
                    .child(div().flex_1().min_w_0().py(px(2.)).child(Textarea::new(&self.dm).appearance(false))),
            )
            .when_some(status, |this, (text, color)| {
                this.child(div().mt(px(6.)).text_size(px(12.)).text_color(color).child(text))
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
            // Closes on a press anywhere else, but the ⋯ button toggles it.
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                let on_button = this.more_bounds.get().is_some_and(|bounds| bounds.contains(&event.position));
                if !on_button && let Some(opened) = &mut this.opened && opened.menu {
                    opened.menu = false;
                    cx.notify();
                }
            }))
            .child(item("profile-mention", IconName::AtSign, "Mention").on_click(cx.listener(move |this, _, _, cx| {
                cx.emit(Mention(user));
                this.close(cx);
            })))
            .child(item("profile-copy-id", IconName::Copy, "Copy user ID").on_click(cx.listener(move |this, _, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(user.to_string()));
                this.toggle_menu(cx);
            })))
            .child(item("profile-copy-name", IconName::Copy, "Copy username").on_click(cx.listener(
                move |this, _, _, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(username.clone()));
                    this.toggle_menu(cx);
                },
            )))
    }
}

struct Popouts(Entity<ProfilePopout>);

impl Global for Popouts {}

/// The app's profile popout, for places that aren't given it.
pub fn popout(cx: &App) -> Option<Entity<ProfilePopout>> {
    cx.try_global::<Popouts>().map(|popouts| popouts.0.clone())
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

fn section_title(text: &'static str, _cx: &App) -> impl IntoElement {
    div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(text)
}

fn role_chip(role: &RoleChip, cx: &App) -> Div {
    let c = cx.colors();
    let dot: Hsla = role.color.map_or(c.text_muted, |color| rgb(color).into());
    role_chip_base(role, cx).child(div().flex_none().size(px(10.)).rounded_full().bg(dot)).child(role.name.clone())
}

/// Keeps where its parent was drawn in `cell`. The parent must be relative.
fn bounds_recorder(cell: Rc<Cell<Option<Bounds<Pixels>>>>) -> impl IntoElement {
    canvas(move |bounds, _, _| cell.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0()
}

/// A role chip with nothing in it yet.
fn role_chip_base(_role: &RoleChip, cx: &App) -> Div {
    let c = cx.colors();
    div()
        .h(px(24.))
        .px_2()
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded(px(8.))
        .bg(c.selected)
        .border_1()
        .border_color(c.border)
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
}

/// What they're doing, as a card like Discord's: the game or song, its
/// picture, and how long it's been going.
fn activity_card(activity: &ActivityCard, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let picture = match activity.image_url.clone() {
        Some(url) => img(url).size_full().rounded(px(8.)).object_fit(ObjectFit::Cover).into_any_element(),
        None => div()
            .size_full()
            .rounded(px(8.))
            .bg(c.accent)
            .flex()
            .items_center()
            .justify_center()
            .child(svg().path(GAMEPAD).size(px(32.)).text_color(white()))
            .into_any_element(),
    };
    let line = |text: String| div().truncate().text_size(px(13.)).line_height(px(18.)).child(text);
    let elapsed = activity.started.map(|started| {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |now| now.as_millis() as u64);
        let seconds = now.saturating_sub(started) / 1000;
        let (h, m, s) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
        let text = if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m}:{s:02}") };
        div()
            .flex()
            .items_center()
            .gap_1()
            .text_size(px(13.))
            .text_color(c.success)
            .child(svg().path(GAMEPAD).size(px(14.)).text_color(c.success))
            .child(div().font_family("monospace").child(text))
    });
    div()
        .mt(px(14.))
        .p_3()
        .rounded(px(8.))
        .border_1()
        .border_color(c.border)
        .bg(c.selected.opacity(0.5))
        .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text_muted).child(activity.heading.clone()))
        .child(
            div()
                .mt_2()
                .flex()
                .gap_3()
                .items_center()
                .child(div().flex_none().size(px(64.)).child(picture))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(
                            div()
                                .truncate()
                                .text_size(px(14.))
                                .line_height(px(18.))
                                .font_weight(FontWeight::BOLD)
                                .child(activity.title.clone()),
                        )
                        .children(activity.details.clone().map(line))
                        .children(activity.state.clone().map(line))
                        .children(elapsed),
                ),
        )
}

/// A server without an icon, as a tiny version of its tile.
fn initials_tile(initials: SharedString) -> impl IntoElement {
    div()
        .size_full()
        .flex_none()
        .rounded_full()
        .bg(rgb(0x6d74e8))
        .text_color(white())
        .text_size(px(8.))
        .font_weight(FontWeight::BOLD)
        .flex()
        .items_center()
        .justify_center()
        .child(initials)
}

/// The username, with the badges after it in a small box, as in Discord.
/// The box is taller than the line and hangs over it, so the line keeps its
/// height.
pub fn username_row(username: &str, badges: &[members::Badge], key: (&'static str, u64), cx: &App) -> impl IntoElement + use<> {
    let c = cx.colors();
    let (prefix, id) = key;
    let shown = (!badges.is_empty()).then(|| {
        div()
            .flex_none()
            .h(px(24.))
            .my(px(-2.))
            .ml(px(2.))
            .px(px(2.))
            .flex()
            .items_center()
            .gap(px(1.))
            .rounded(px(7.))
            .bg(rgb(0x2b2d31))
            .border_1()
            .border_color(rgb(0x34363c))
            .children(badges.iter().enumerate().map(|(index, badge)| {
                div()
                    .size(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(img(badge.icon_url()).size(px(18.)).object_fit(ObjectFit::Contain))
                    .with_tooltip(SharedString::from(format!("{prefix}-{id}-{index}")), Tooltip::text(badge.name))
            }))
    });
    div()
        .mt(px(4.))
        .h(px(20.))
        .flex()
        .items_center()
        .gap(px(6.))
        .text_size(px(14.))
        .line_height(px(20.))
        .text_color(c.text)
        .child(div().min_w_0().truncate().child(username.to_owned()))
        .children(shown)
}
