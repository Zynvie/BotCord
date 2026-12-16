use std::{rc::Rc, time::Duration};

use botcord_core::members::{self, MemberEntry, MemberRow, Presence};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, window_corner_radii};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, GuildMarker},
};

use super::{
    DEVELOPER_PORTAL,
    avatar::Avatar,
    context_menu,
    menus::UserMenu,
    profile::{self, ProfilePopout},
    rich_text::RichText,
    tooltip::{Side, Tooltip, TooltipExt as _},
};
use crate::{
    session::{MembersChanged, SessionModel},
    settings::{AppSettings, Column},
    theme::ActiveColors,
};

/// Every row is this tall, so only the visible ones need laying out.
const ROW_HEIGHT: f32 = 44.;
/// How long to gather member and presence updates before redrawing, so a
/// busy server doesn't rebuild the list for each one.
const REFRESH_DELAY: Duration = Duration::from_millis(250);

/// What a member list is built for.
#[derive(Clone, Copy, PartialEq, Eq)]
struct Shown {
    guild: Id<GuildMarker>,
    channel: Option<Id<ChannelMarker>>,
    members_intent: bool,
    presences: bool,
}

/// Who can see the open channel, grouped by hoisted role like Discord.
pub struct MemberList {
    session: Entity<SessionModel>,
    profile: Entity<ProfilePopout>,
    /// What `rows` were built for.
    shown: Option<Shown>,
    rows: Rc<[MemberRow]>,
    refresh: Option<Task<()>>,
    scroll: UniformListScrollHandle,
    hovered: bool,
    _subscriptions: [Subscription; 2],
}

impl MemberList {
    pub fn new(session: Entity<SessionModel>, profile: Entity<ProfilePopout>, cx: &mut Context<Self>) -> Self {
        let subscriptions = [
            cx.observe(&session, |this, _, cx| this.follow_selection(cx)),
            cx.subscribe(&session, |this, _, MembersChanged(guild), cx| {
                if this.shown.is_some_and(|shown| shown.guild == *guild) {
                    this.schedule_refresh(cx);
                }
            }),
        ];
        let mut this = Self {
            session,
            profile,
            shown: None,
            rows: Rc::from([]),
            refresh: None,
            scroll: UniformListScrollHandle::new(),
            hovered: false,
            _subscriptions: subscriptions,
        };
        this.follow_selection(cx);
        this
    }

    fn wanted(&self, cx: &App) -> Option<Shown> {
        let model = self.session.read(cx);
        Some(Shown {
            guild: model.selected_guild?,
            channel: model.selected_channel(),
            members_intent: model.intents.members,
            presences: model.intents.presences,
        })
    }

    /// Rebuilds the list right away when the server, channel or intents change.
    fn follow_selection(&mut self, cx: &mut Context<Self>) {
        let wanted = self.wanted(cx);
        if wanted != self.shown {
            if wanted.map(|shown| shown.guild) != self.shown.map(|shown| shown.guild) {
                self.scroll.scroll_to_item(0, ScrollStrategy::Top);
            }
            self.refresh(cx);
        }
    }

    fn schedule_refresh(&mut self, cx: &mut Context<Self>) {
        if self.refresh.is_some() {
            return;
        }
        self.refresh = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(REFRESH_DELAY).await;
            this.update(cx, |this, cx| this.refresh(cx)).ok();
        }));
    }

    fn refresh(&mut self, cx: &mut Context<Self>) {
        self.refresh = None;
        self.shown = self.wanted(cx);
        let model = self.session.read(cx);
        self.rows = match (self.shown, model.cache()) {
            (Some(shown), Some(cache)) => {
                members::member_list(cache, shown.guild, shown.channel, shown.presences).into()
            }
            _ => Rc::from([]),
        };
        cx.notify();
    }
}

impl Render for MemberList {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        // It sits in the window's bottom-right corner, which may be rounded.
        let radii = window_corner_radii(window, cx);
        let members_intent = self.shown.is_none_or(|shown| shown.members_intent);
        let rows = self.rows.clone();
        let profile = self.profile.clone();
        let session = self.session.clone();
        let guild = self.shown.map(|shown| shown.guild);
        let mode = if self.hovered { ScrollbarMode::Always } else { ScrollbarMode::Scrolling };

        let list = uniform_list("members", rows.len(), move |range, _, cx| {
            range.map(|index| member_list_row(&rows[index], index, guild, &profile, &session, cx)).collect()
        })
        .size_full()
        .pb_2()
        .track_scroll(&self.scroll);

        div()
            .w(AppSettings::width(Column::Members, cx))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(c.layer_sidebar)
            .rounded_br(radii.bottom_right)
            .border_t_1()
            .border_color(c.border)
            .when(!members_intent, |this| this.child(members_intent_notice(cx)))
            .child(
                div()
                    .id("member-list")
                    .relative()
                    .flex_1()
                    .min_h_0()
                    .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                        if this.hovered != *hovered {
                            this.hovered = *hovered;
                            cx.notify();
                        }
                    }))
                    .child(div().size_full().px_2().child(list))
                    .child(
                        div().absolute().inset_0().child(
                            Scrollbar::vertical(&self.scroll)
                                .id("member-list-bar")
                                .mode(mode)
                                .viewport_from_layout(),
                        ),
                    ),
            )
    }
}

fn member_list_row(
    row: &MemberRow,
    index: usize,
    guild: Option<Id<GuildMarker>>,
    profile: &Entity<ProfilePopout>,
    session: &Entity<SessionModel>,
    cx: &App,
) -> AnyElement {
    match row {
        MemberRow::Section { name, count } => section_row(name, *count, cx).into_any_element(),
        MemberRow::Member(member) => member_row(member, index, guild, profile.clone(), session.clone(), cx).into_any_element(),
    }
}

/// "Moderators — 3", sitting at the bottom of its row like Discord's.
fn section_row(name: &str, count: usize, cx: &App) -> impl IntoElement {
    div()
        .h(px(ROW_HEIGHT))
        .flex()
        .items_end()
        .px_2()
        .pb(px(6.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.colors().text_muted)
        .child(div().truncate().child(format!("{name} — {count}")))
}

fn member_row(
    member: &MemberEntry,
    index: usize,
    guild: Option<Id<GuildMarker>>,
    profile: Entity<ProfilePopout>,
    session: Entity<SessionModel>,
    cx: &App,
) -> impl IntoElement {
    let c = cx.colors();
    let user = member.id;
    let offline = member.presence == Some(Presence::Offline);
    let name_color = member.color.map_or(c.text_muted, |color| rgb(color).into());
    let model = session.read(cx);
    let cache = model.cache();
    let colors = guild.zip(cache).and_then(|(guild, cache)| botcord_core::names::name_colors(cache, guild, user));
    let icon = guild.zip(cache).and_then(|(guild, cache)| botcord_core::names::role_icon(cache, guild, user));
    let flair = cache.and_then(|cache| botcord_core::names::cached_flair(cache, user)).unwrap_or_default();
    let plate = botcord_core::names::nameplate(user);

    div()
        .id(("member", index))
        .h(px(ROW_HEIGHT))
        .py(px(1.))
        .child(
            div()
                .id(("member-inner", member.id.get()))
                .group("member")
                .relative()
                .size_full()
                .flex()
                .items_center()
                .gap_3()
                .px_2()
                .rounded(px(6.))
                .cursor_pointer()
                .when(offline, |this| this.opacity(0.35))
                .hover(|style| style.bg(c.hover).opacity(1.))
                .when_some(guild, |this, guild| {
                    // Opens to the left of the list, level with the row.
                    let beside = |y: Pixels, window: &Window, cx: &App| point(window.viewport_size().width - AppSettings::width(Column::Members, cx) - px(12.), y - px(20.));
                    let menu_profile = profile.clone();
                    this.on_click(move |event, window, cx| {
                        let at = beside(event.position().y, window, cx);
                        profile.update(cx, |profile, cx| {
                            profile.open(Some(guild), user, at, profile::Side::Left, window, cx)
                        });
                    })
                    .on_mouse_down(MouseButton::Right, move |event, window, cx| {
                        let at = beside(event.position.y, window, cx);
                        let menu = UserMenu { session: session.clone(), profile: Some(menu_profile.clone()), guild: Some(guild), user, at, side: profile::Side::Left };
                        context_menu::open(menu.items(Vec::new(), cx), event.position, window, cx);
                    })
                })
                .when_some(plate.as_ref(), |this, plate| this.child(super::names::nameplate(plate)))
                .child(avatar_with_status(member, flair.decoration.clone(), cx))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .child(
                            div()
                                .min_w_0()
                                .flex()
                                .items_center()
                                .gap_1()
                                .child(
                                    div()
                                        .min_w_0()
                                        .truncate()
                                        .font_weight(FontWeight::MEDIUM)
                                        .text_size(px(15.))
                                        .line_height(px(20.))
                                        .text_color(name_color)
                                        .child(super::names::name_text(member.name.clone().into(), colors)),
                                )
                                .when_some(icon.as_ref(), |this, icon| this.child(super::names::role_icon(icon, px(16.), ("member-role-icon", user.get()))))
                                .when_some(flair.tag.as_ref(), |this, tag| this.child(super::names::server_tag(tag, ("member-server-tag", user.get()), cx)))
                                .when(member.bot, |this| this.child(app_tag(member.verified, ("member-app-tag", member.id.get())))),
                        )
                        .when_some(member.activity.as_ref(), |this, activity| this.child(activity_line(activity, cx))),
                ),
        )
}

/// What they're up to, under their name: "Playing **Minecraft**", or their
/// custom status.
fn activity_line(activity: &members::ActivityLine, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .min_w_0()
        .truncate()
        .text_size(px(12.))
        .line_height(px(16.))
        .text_color(c.text_muted)
        .child(if activity.verb.is_empty() {
            StyledText::new(activity.text.clone())
        } else {
            let text = format!("{} {}", activity.verb, activity.text);
            let bold = HighlightStyle { font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
            StyledText::new(text.clone()).with_highlights([(activity.verb.len() + 1..text.len(), bold)])
        })
}

/// Their picture with a status dot cut into its bottom-right corner.
fn avatar_with_status(member: &MemberEntry, decoration: Option<String>, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let status = member.presence.and_then(profile::status_color);
    div()
        .relative()
        .flex_none()
        .size(px(32.))
        .child(Avatar::new(member.avatar_url.clone(), member.name.clone(), member.id.get()).size(px(32.)).decoration(decoration).motion(super::avatar::Motion::OnHover("member".into())))
        .when_some(status, |this, color| {
            this.child(
                div()
                    .absolute()
                    .right(px(-3.))
                    .bottom(px(-3.))
                    .size(px(16.))
                    .rounded_full()
                    .bg(c.sidebar)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(div().size(px(10.)).rounded_full().bg(color)),
            )
        })
}

/// The small "APP" badge Discord puts after bots' names, with a check for
/// bots Discord has verified. `id` must be unique on screen, for the
/// tooltip.
pub fn app_tag(verified: bool, id: impl Into<ElementId>) -> AnyElement {
    let tag = div()
        .flex_none()
        .px(px(4.))
        .h(px(15.))
        .flex()
        .items_center()
        .gap(px(2.))
        .rounded(px(4.))
        .bg(rgb(0x5865f2))
        .text_color(white())
        .text_size(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .when(verified, |this| this.pl(px(2.)).child(Icon::new(IconName::Check).size(px(11.)).text_color(white())))
        .child("APP");
    if verified {
        tag.with_tooltip(id, Tooltip::text("Verified App").side(Side::Top)).into_any_element()
    } else {
        tag.into_any_element()
    }
}

/// Explains why only some members are listed without Server Members.
fn members_intent_notice(cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .flex_none()
        .mx_2()
        .mt_3()
        .px_3()
        .py_2()
        .rounded(px(8.))
        .bg(c.card)
        .border_1()
        .border_color(c.border)
        .text_size(px(12.))
        .text_color(c.text_muted)
        .child(
            RichText::new("members-intent-notice")
                .text("The Server Members intent is off, so this only lists members the bot has seen. Turn it on in the ")
                .link("Developer Portal", DEVELOPER_PORTAL)
                .text(" and log in again to see everyone."),
        )
}
