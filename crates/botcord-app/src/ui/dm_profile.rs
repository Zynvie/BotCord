//! The profile beside a DM, where a server's member list would be, like
//! Discord. Shown by default; the button in the chat header hides it for
//! every DM.

use std::collections::HashMap;

use botcord_core::{
    dms::DmChannel,
    guilds::GuildSummary,
    members::{self, Presence},
    messages::{self, banner_url, snowflake_micros},
    session,
};
use gpui_kit::component::window_corner_radii;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use jiff::tz::TimeZone;
use twilight_model::{
    id::{Id, marker::UserMarker},
    user::User,
};

use super::{
    avatar::{Avatar, fallback_color},
    member_list::app_tag,
    profile,
    scroll_list::ScrollList,
};
use crate::{
    session::SessionModel,
    settings::{AppSettings, Column},
    theme::ActiveColors,
};

const BANNER_HEIGHT: f32 = 120.;
const AVATAR_SIZE: f32 = 80.;

enum Fetch {
    Loading,
    Done(Box<User>),
    Failed,
}

pub struct DmProfile {
    session: Entity<SessionModel>,
    /// Accounts fetched this session, for banners and colors the gateway
    /// leaves out.
    fetched: HashMap<Id<UserMarker>, Fetch>,
    tz: TimeZone,
    _subscription: Subscription,
}

impl DmProfile {
    pub fn new(session: Entity<SessionModel>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&session, |this, session, cx| {
            if session.read(cx).cache().is_none() {
                this.fetched.clear();
            }
            cx.notify();
        });
        Self { session, fetched: HashMap::new(), tz: TimeZone::system(), _subscription: subscription }
    }

    fn fetch(&mut self, user: Id<UserMarker>, cx: &mut Context<Self>) {
        if self.fetched.contains_key(&user) {
            return;
        }
        let Some(api) = self.session.read(cx).api() else { return };
        self.fetched.insert(user, Fetch::Loading);
        let request = session::runtime().spawn(api.user(user));
        cx.spawn(async move |this, cx| {
            let fetch = match request.await {
                Ok(Ok(account)) => Fetch::Done(Box::new(account)),
                Ok(Err(error)) => {
                    tracing::warn!(%error, "couldn't load a DM profile");
                    Fetch::Failed
                }
                Err(_) => Fetch::Failed,
            };
            this.update(cx, |this, cx| {
                // Not if logged out in the meantime.
                if let Some(slot) = this.fetched.get_mut(&user) {
                    *slot = fetch;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }
}

impl Render for DmProfile {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let radii = window_corner_radii(window, cx);
        let model = self.session.read(cx);
        let Some(dm) = model.selected_dm.and_then(|channel| model.dms.get(channel.get())).cloned() else {
            return div().into_any_element();
        };
        let user = Id::<UserMarker>::new(dm.user.max(1));
        let (servers, presence) = match model.cache() {
            Some(cache) => (members::mutual_guilds(cache, &model.guild_order, user), members::mutual(cache, &model.guild_order, user).1),
            None => (Vec::new(), None),
        };
        self.fetch(user, cx);
        let account = match self.fetched.get(&user) {
            Some(Fetch::Done(account)) => Some(&**account),
            _ => None,
        };
        let loading = matches!(self.fetched.get(&user), Some(Fetch::Loading));
        let banner = banner(&dm, account, loading, cx);
        // The account fetched for the banner has them; else the cache might.
        let flags = account.and_then(|account| account.public_flags).or_else(|| {
            self.session.read(cx).cache().and_then(|cache| cache.user(user).and_then(|cached| cached.public_flags))
        });
        let badges = members::badges(flags);
        let decoration = self.session.read(cx).cache().and_then(|cache| botcord_core::names::cached_flair(cache, user)).and_then(|flair| flair.decoration);
        let created = messages::format_date(snowflake_micros(dm.user), &self.tz);

        div()
            .w(AppSettings::width(Column::DmProfile, cx))
            .h_full()
            .flex_none()
            .bg(c.layer_sidebar)
            .rounded_br(radii.bottom_right)
            .border_t_1()
            .border_l_1()
            .border_color(c.border)
            .child(ScrollList::new(
                "dm-profile",
                div()
                    .child(banner)
                    .child(header(&dm, presence, &badges, decoration, cx))
                    .child(
                        div()
                            .mx_4()
                            .mt_4()
                            .p_3()
                            .rounded(px(8.))
                            .bg(c.card)
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(fact("Member Since", created, cx))
                            .child(fact("User ID", dm.user.to_string(), cx)),
                    )
                    .child(mutual_servers(servers, self.session.clone(), cx)),
            ))
            .into_any_element()
    }
}

/// Their banner, else the color they picked, else one that goes with their
/// default picture, as on the profile card.
fn banner(dm: &DmChannel, account: Option<&User>, loading: bool, cx: &App) -> impl IntoElement + use<> {
    let color: Hsla = match account.and_then(|account| account.accent_color) {
        Some(color) => rgb(color).into(),
        None if loading => cx.colors().card,
        None => {
            let mut color = fallback_color(dm.user);
            color.s *= 0.5;
            color.l = 0.3;
            color
        }
    };
    let url = account.and_then(|account| account.banner.map(|hash| banner_url(account.id, hash, 600)));
    div()
        .relative()
        .h(px(BANNER_HEIGHT))
        .bg(color)
        .when_some(url, |this, url| this.child(img(url).absolute().inset_0().size_full().object_fit(ObjectFit::Cover)))
}

fn header(dm: &DmChannel, presence: Option<Presence>, badges: &[members::Badge], decoration: Option<String>, cx: &App) -> impl IntoElement + use<> {
    let c = cx.colors();
    let status = presence.and_then(profile::status_color);
    div()
        .relative()
        .px_4()
        .pt(px(AVATAR_SIZE) / 2. + px(12.))
        .child(
            div()
                .absolute()
                .left(px(12.))
                .top(-px(AVATAR_SIZE) / 2. - px(4.))
                .p(px(4.))
                .rounded_full()
                .bg(c.sidebar)
                .child(
                    div()
                        .relative()
                        .size(px(AVATAR_SIZE))
                        .child(Avatar::new(dm.avatar_url(160), dm.name.clone(), dm.user).size(px(AVATAR_SIZE)).decoration(decoration).motion(super::avatar::Motion::Always))
                        .when_some(status, |this, color| {
                            this.child(
                                div()
                                    .absolute()
                                    .right(px(-2.))
                                    .bottom(px(-2.))
                                    .size(px(26.))
                                    .rounded_full()
                                    .bg(c.sidebar)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(div().size(px(16.)).rounded_full().bg(color)),
                            )
                        }),
                ),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().min_w_0().truncate().text_size(px(20.)).font_weight(FontWeight::BOLD).child(dm.name.clone()))
                .when(dm.bot, |this| this.child(app_tag(dm.verified, ("dm-profile-app-tag", dm.user)))),
        )
        .child(super::profile::username_row(&dm.username, badges, ("dm-badge", dm.user), cx))
}

fn fact(title: &'static str, value: String, cx: &App) -> impl IntoElement + use<> {
    div()
        .flex()
        .flex_col()
        .gap_1()
        .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child(title))
        .child(div().text_size(px(14.)).text_color(cx.colors().text).child(value))
}

fn mutual_servers(servers: Vec<GuildSummary>, session: Entity<SessionModel>, cx: &App) -> impl IntoElement + use<> {
    let c = cx.colors();
    let title = match servers.len() {
        0 => "No Mutual Servers".to_string(),
        count => format!("Mutual Servers — {count}"),
    };
    div()
        .mx_4()
        .mt_3()
        .mb_4()
        .rounded(px(8.))
        .bg(c.card)
        .flex()
        .flex_col()
        .child(div().px_3().pt_3().pb_2().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).child(title))
        .children(servers.into_iter().map(|server| {
            let id = server.id;
            let session = session.clone();
            div()
                .id(ElementId::Name(format!("mutual-{id}").into()))
                .mx_1()
                .mb_1()
                .px_2()
                .py(px(6.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .gap_3()
                .cursor_pointer()
                .hover(|style| style.bg(c.hover))
                .on_click(move |_, _, cx| session.update(cx, |session, cx| session.select_guild(id, cx)))
                .child(server_icon(&server, cx))
                .child(div().min_w_0().truncate().text_size(px(14.)).child(server.name))
        }))
}

fn server_icon(server: &GuildSummary, cx: &App) -> impl IntoElement + use<> {
    let c = cx.colors();
    let initials: SharedString = server.name.split_whitespace().filter_map(|word| word.chars().next()).take(3).collect::<String>().into();
    let tile = move |initials: SharedString| {
        div()
            .size_full()
            .rounded(px(10.))
            .bg(c.selected)
            .flex()
            .items_center()
            .justify_center()
            .text_size(px(12.))
            .font_weight(FontWeight::SEMIBOLD)
            .child(initials)
    };
    let icon = match server.icon_url.clone() {
        Some(url) => img(url)
            .size_full()
            .rounded(px(10.))
            .with_fallback({
                let initials = initials.clone();
                move || tile(initials.clone()).into_any_element()
            })
            .into_any_element(),
        None => tile(initials).into_any_element(),
    };
    div().flex_none().size(px(32.)).child(icon)
}
