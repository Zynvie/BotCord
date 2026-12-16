use botcord_core::guilds::{self, SidebarChannel};
use botcord_core::threads::{self, Thread};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::{channel::ChannelType, id::Id};

use botcord_core::{dms::DmChannel, members::{self, Presence}, voice::{self, VoiceMember}};
use twilight_model::id::marker::{ChannelMarker, GuildMarker, UserMarker};

use super::{
    avatar::Avatar,
    context_menu::{self, MenuItem},
    menus::UserMenu,
    member_list::app_tag,
    new_dm, profile,
    scroll_list::ScrollList,
    tooltip::{Tooltip, TooltipExt as _},
};
use crate::{
    session::{SessionModel, Status},
    settings::{AppSettings, Column},
    theme::ActiveColors,
};

/// Server name on top, its channels grouped by category below.
#[derive(IntoElement)]
pub struct ChannelSidebar {
    pub session: Entity<SessionModel>,
}

pub fn channel_icon(kind: ChannelType) -> IconName {
    match kind {
        ChannelType::GuildAnnouncement => IconName::Megaphone,
        ChannelType::GuildVoice => IconName::Volume2,
        ChannelType::GuildStageVoice => IconName::RadioTower,
        ChannelType::GuildForum => IconName::MessagesSquare,
        ChannelType::GuildMedia => IconName::Image,
        ChannelType::Private => IconName::AtSign,
        ChannelType::PublicThread | ChannelType::PrivateThread | ChannelType::AnnouncementThread => IconName::MessageSquareText,
        _ => IconName::Hash,
    }
}

impl RenderOnce for ChannelSidebar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        if self.session.read(cx).home {
            return dm_sidebar(self.session, cx).into_any_element();
        }
        let c = cx.colors();
        let model = self.session.read(cx);
        let viewer = match &model.status {
            Status::Ready(user) => Some(Id::new(user.id)),
            _ => None,
        };
        let selected_channel = model.selected_channel();
        let collapsed = model.collapsed_categories.clone();
        let (title, groups) = match (model.cache(), model.selected_guild, viewer) {
            (Some(cache), Some(guild), Some(viewer)) => (
                guilds::guild(cache, guild).map(|guild| guild.name),
                guilds::sidebar(cache, guild, viewer),
            ),
            _ => (None, Vec::new()),
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        // Like Discord, events sit above the channels.
        if let Some(guild) = model.selected_guild {
            rows.push(events_row(guild, self.session.clone(), cx).into_any_element());
        }
        for group in groups {
            let is_collapsed = group.category.as_ref().is_some_and(|category| collapsed.contains(&category.id));
            if let Some(category) = &group.category {
                rows.push(category_row(category, is_collapsed, self.session.clone(), cx).into_any_element());
            }
            for channel in group.channels {
                let is_selected = selected_channel == Some(channel.id);
                let unread = model.channel_unread(channel.id);
                let muted = model.mutes.channel(channel.id.get());
                // Like Discord, a closed category still shows what's new in it.
                let has_voice = channel.is_voice() && model.cache().and_then(|cache| cache.voice_channel_states(channel.id)).is_some_and(|mut states| states.next().is_some());
                if is_collapsed && !is_selected && !unread.0 && unread.1 == 0 && !has_voice {
                    continue;
                }
                // Under it, its active threads or forum posts the bot is in,
                // and the one open, like Discord.
                let threads: Vec<Thread> = match (channel.has_threads() || threads::is_forum(channel.kind), model.cache(), model.selected_guild) {
                    (true, Some(cache), Some(guild)) => threads::active_threads(cache, guild, channel.id)
                        .into_iter()
                        .filter(|thread| model.joined_threads.contains(&thread.id) || model.open_thread == Some(thread.id))
                        .collect(),
                    _ => Vec::new(),
                };
                // Who is in a voice channel shows under it, even when its
                // category is closed, like Discord.
                let voice_members = match (channel.is_voice(), model.cache(), model.selected_guild) {
                    (true, Some(cache), Some(guild)) => voice::members(cache, guild, channel.id),
                    _ => Vec::new(),
                };
                let channel_id = channel.id;
                let is_stage = channel.kind == ChannelType::GuildStageVoice;
                rows.push(channel_row(channel, is_selected, unread, muted, self.session.clone(), cx).into_any_element());
                // On a stage, only speakers are listed, like Discord, with
                // the topic above them and how many listen below.
                let live = match (is_stage, model.cache(), model.selected_guild) {
                    (true, Some(cache), Some(guild)) => botcord_core::stage::instance(cache, guild, channel_id).map(|stage| stage.topic),
                    _ => None,
                };
                if let Some(topic) = live {
                    rows.push(stage_topic_row(topic, cx).into_any_element());
                }
                let audience = if is_stage { voice_members.iter().filter(|member| member.suppressed).count() } else { 0 };
                for member in voice_members.into_iter().filter(|member| !is_stage || !member.suppressed) {
                    rows.push(voice_member_row(member, channel_id, self.session.clone(), cx).into_any_element());
                }
                if audience > 0 {
                    rows.push(audience_row(audience, cx).into_any_element());
                }
                let count = threads.len();
                for (ix, thread) in threads.into_iter().enumerate() {
                    let open = model.open_thread == Some(thread.id);
                    let unread = model.channel_unread(thread.id);
                    if is_collapsed && !open && !unread.0 && unread.1 == 0 {
                        continue;
                    }
                    rows.push(thread_row(thread, open, ix + 1 == count, unread, self.session.clone(), cx).into_any_element());
                }
            }
        }

        div()
            .w(AppSettings::width(Column::Sidebar, cx))
            .h_full()
            .flex()
            .flex_col()
            .bg(c.layer_sidebar)
            .border_t_1()
            .border_l_1()
            .border_color(c.border)
            .rounded_tl(px(10.))
            .child(
                // Like Discord, the server's name opens its menu.
                div()
                    .id("server-header")
                    .h(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .border_b_1()
                    .border_color(c.border)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(15.))
                    .when_some(model.selected_guild, |this, guild| {
                        let session = self.session.clone();
                        this.cursor_pointer().hover(move |style| style.bg(c.hover)).on_click(move |event, window, cx| {
                            let items = super::server_rail::server_menu(&session, guild, cx);
                            let at = event.position() + point(px(0.), px(12.));
                            context_menu::open(items, at, window, cx);
                        })
                    })
                    .child(div().flex_1().truncate().child(title.unwrap_or_else(|| "No server selected".into())))
                    .when(model.selected_guild.is_some(), |this| this.child(Icon::new(IconName::ChevronDown).size(px(16.)))),
            )
            .child(
                // Ends above the floating user panel instead of scrolling behind it.
                div().flex_1().min_h_0().mb(px(super::left_column_bottom_space(cx))).child(ScrollList::new(
                    "channels",
                    div().px_2().pt_3().pb_2().flex().flex_col().gap(px(2.)).children(rows),
                )),
            )
            .into_any_element()
    }
}

/// A live stage's topic, under its channel.
fn stage_topic_row(topic: String, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .pl(px(36.))
        .pr_2()
        .pb_1()
        .flex()
        .items_center()
        .gap_1()
        .text_size(px(12.))
        .text_color(c.success)
        .child(Icon::new(IconName::RadioTower).size(px(12.)))
        .child(div().flex_1().min_w_0().truncate().child(topic))
}

/// How many are listening to a stage, under its speakers.
fn audience_row(count: usize, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .pl(px(36.))
        .pr_2()
        .py_1()
        .flex()
        .items_center()
        .gap_2()
        .text_size(px(13.))
        .text_color(c.text_muted)
        .child(Icon::new(IconName::Headphones).size(px(14.)))
        .child(if count == 1 { "1 in the audience".to_owned() } else { format!("{count} in the audience") })
}

/// Opens the server's events, with how many there are, and what's on now.
fn events_row(guild: Id<GuildMarker>, session: Entity<SessionModel>, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let (count, live) = super::events::count(&session, guild, cx);
    div()
        .id("events-row")
        .mb_2()
        .flex()
        .flex_col()
        .rounded(px(6.))
        .cursor_pointer()
        .text_color(c.text_muted)
        .hover(|style| style.bg(c.hover).text_color(c.text))
        .on_click(move |_, window, cx| super::events::open(guild, window, cx))
        .child(
            div()
                .h(px(34.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .child(Icon::new(IconName::CalendarDays).size(px(20.)))
                .child(div().flex_1().font_weight(FontWeight::MEDIUM).child(match count {
                    0 => "Events".to_owned(),
                    1 => "1 Event".to_owned(),
                    count => format!("{count} Events"),
                })),
        )
        .when_some(live, |this, name| {
            this.child(
                div()
                    .mx_2()
                    .mb_2()
                    .px_2()
                    .py_1()
                    .rounded(px(6.))
                    .bg(c.success.opacity(0.15))
                    .flex()
                    .items_center()
                    .gap_2()
                    .text_size(px(13.))
                    .child(Icon::new(IconName::RadioTower).size(px(14.)).text_color(c.success))
                    .child(div().flex_1().min_w_0().truncate().text_color(c.text).child(name))
                    .child(div().text_size(px(11.)).font_weight(FontWeight::BOLD).text_color(c.success).child("LIVE")),
            )
        })
        .child(div().h(px(1.)).mx_2().bg(c.border))
}

/// The home screen's sidebar: the bot's DMs, newest first.
fn dm_sidebar(session: Entity<SessionModel>, cx: &App) -> impl IntoElement + use<> {
    let c = cx.colors();
    let model = session.read(cx);
    let selected = model.selected_dm;
    let rows: Vec<AnyElement> = model
        .dms
        .list()
        .iter()
        .map(|dm| {
            let channel = Id::new(dm.channel);
            let (servers, presence) = match model.cache() {
                Some(cache) => members::mutual(cache, &model.guild_order, Id::new(dm.user.max(1))),
                None => (Vec::new(), None),
            };
            let subtitle = if servers.is_empty() { dm.username.clone() } else { servers.join(", ") };
            let unread = model.channel_unread(Id::new(dm.channel));
            dm_row(dm, subtitle, presence, selected == Some(channel), unread, session.clone(), cx).into_any_element()
        })
        .collect();
    let empty = rows.is_empty().then(|| {
        div().px_2().pt_1().text_size(px(13.)).text_color(c.text_muted).child("No DMs yet. Start one, or wait for someone to message the bot.")
    });
    div()
        .w(AppSettings::width(Column::Sidebar, cx))
        .h_full()
        .flex()
        .flex_col()
        .bg(c.layer_sidebar)
        .border_t_1()
        .border_l_1()
        .border_color(c.border)
        .rounded_tl(px(10.))
        .child(
            div().h(px(48.)).flex_none().flex().items_center().px(px(10.)).border_b_1().border_color(c.border).child(
                div()
                    .id("find-dm")
                    .flex_1()
                    .h(px(30.))
                    .px(px(10.))
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .bg(c.base)
                    .cursor_pointer()
                    .text_size(px(13.))
                    .text_color(c.text_muted)
                    .on_click(|_, window, cx| new_dm::open(window, cx))
                    .child("Find or start a conversation"),
            ),
        )
        .child(
            div().flex_1().min_h_0().mb(px(super::left_column_bottom_space(cx))).child(ScrollList::new(
                "dms",
                div()
                    .px_2()
                    .pt_3()
                    .pb_2()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .px_2()
                            .pb_1()
                            .flex()
                            .items_center()
                            .justify_between()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.text_muted)
                            .child("Direct Messages")
                            .child(
                                div()
                                    .id("new-dm")
                                    .cursor_pointer()
                                    .hover(|style| style.text_color(c.text))
                                    .on_click(|_, window, cx| new_dm::open(window, cx))
                                    .child(Icon::new(IconName::Plus).size(px(16.)))
                                    .with_tooltip("new-dm-tip", Tooltip::text("Start a DM")),
                            ),
                    )
                    .children(rows)
                    .children(empty)
                    .child(
                        div()
                            .px_2()
                            .pt_3()
                            .text_size(px(12.))
                            .text_color(c.text_muted)
                            .child("Discord doesn't give bots a list of their DMs. These are the ones BotCord has seen, plus any you start."),
                    ),
            )),
        )
}

fn dm_row(
    dm: &DmChannel,
    subtitle: String,
    presence: Option<Presence>,
    selected: bool,
    (unread, mentions): (bool, u32),
    session: Entity<SessionModel>,
    cx: &App,
) -> impl IntoElement + use<> {
    let c = cx.colors();
    let channel: Id<ChannelMarker> = Id::new(dm.channel);
    let unread = !selected && (unread || mentions > 0);
    let ring = if selected { c.selected } else { c.sidebar };
    let status = presence.and_then(profile::status_color);
    let close_session = session.clone();
    let menu_session = session.clone();
    let user: Id<UserMarker> = Id::new(dm.user.max(1));
    div()
        .id(ElementId::Name(format!("dm-{channel}").into()))
        .group("dm-row")
        .relative()
        .flex()
        .items_center()
        .gap_3()
        .px_2()
        .py(px(6.))
        .rounded(px(6.))
        .cursor_pointer()
        .when(selected, |row| row.bg(c.selected))
        .when(!selected, |row| row.hover(|style| style.bg(c.hover)))
        .on_click(move |_, _, cx| session.update(cx, |session, cx| session.open_dm(channel, cx)))
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            let session = menu_session.clone();
            let close = session.clone();
            let muted = close.read(cx).mutes.channel(channel.get());
            let mute = close.clone();
            let extra = vec![
                MenuItem::action(if muted { "Unmute DM" } else { "Mute DM" }, move |_, cx| mute.update(cx, |session, cx| session.set_channel_muted(channel, !muted, cx)))
                    .icon(if muted { IconName::Bell } else { IconName::BellOff }),
                MenuItem::action("Close DM", move |_, cx| close.update(cx, |session, cx| session.close_dm(channel, cx))).icon(IconName::X),
            ];
            let at = point(event.position.x + px(16.), event.position.y - px(20.));
            let menu = UserMenu { session, profile: profile::popout(cx), guild: None, user, at, side: profile::Side::Right };
            context_menu::open(menu.items(extra, cx), event.position, window, cx);
        })
        .child(
            div()
                .relative()
                .flex_none()
                .size(px(32.))
                .child(Avatar::new(dm.avatar_url(64), dm.name.clone(), dm.user).size(px(32.)))
                .when_some(status, |this, color| {
                    this.child(
                        div()
                            .absolute()
                            .right(px(-3.))
                            .bottom(px(-3.))
                            .size(px(16.))
                            .rounded_full()
                            .bg(ring)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(div().size(px(10.)).rounded_full().bg(color)),
                    )
                }),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_1()
                        .child(
                            div()
                                .truncate()
                                .font_weight(if unread { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                                .text_color(if selected || unread { c.text } else { c.text_muted })
                                .child(dm.name.clone()),
                        )
                        .when(dm.bot, |this| this.child(app_tag(dm.verified, ("dm-app-tag", dm.channel)))),
                )
                .child(div().truncate().text_size(px(12.)).text_color(c.text_muted).child(subtitle)),
        )
        .when(unread, |row| row.child(div().absolute().left(px(-8.)).top(px(18.)).w(px(4.)).h(px(8.)).rounded_r(px(4.)).bg(c.text)))
        .when(mentions > 0 && !selected, |row| row.child(mention_count(mentions, cx)))
        .child(
            div()
                .id(ElementId::Name(format!("close-dm-{channel}").into()))
                .flex_none()
                .invisible()
                .group_hover("dm-row", |style| style.visible())
                .text_color(c.text_muted)
                .hover(|style| style.text_color(c.text))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    close_session.update(cx, |session, cx| session.close_dm(channel, cx));
                })
                .child(Icon::new(IconName::X).size(px(16.)))
                .with_tooltip(ElementId::Name(format!("close-dm-tip-{channel}").into()), Tooltip::text("Close DM")),
        )
}


fn category_row(category: &SidebarChannel, collapsed: bool, session: Entity<SessionModel>, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let id = category.id;
    let guild = session.read(cx).selected_guild;
    let manages = manages_channels(&session, cx);
    div()
        .id(ElementId::Name(format!("category-{id}").into()))
        .flex()
        .items_center()
        .gap_1()
        .pt_4()
        .pb_1()
        .px_1()
        .cursor_pointer()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c.text_muted)
        .hover(|style| style.text_color(c.text))
        .group("category-row")
        .when_some(session.read(cx).selected_guild, |row, guild| {
            row.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                cx.stop_propagation();
                let mut items = vec![MenuItem::action("Edit Category", move |window, cx| super::server_settings::open_channel(guild, id, window, cx)).icon(IconName::Settings)];
                if manages {
                    items.push(MenuItem::action("Create Channel", move |window, cx| super::channel_admin::create(guild, Some(id), false, window, cx)).icon(IconName::Plus));
                    items.push(MenuItem::action("Delete Category", move |window, cx| super::channel_admin::delete(id, window, cx)).icon(IconName::Trash).danger());
                }
                items.push(MenuItem::Separator);
                items.push(MenuItem::copy("Copy Category ID", id.to_string()).icon(IconName::IdCard));
                context_menu::open(items, event.position, window, cx);
            })
        })
        .when_some(guild.filter(|_| manages), |row, guild| draggable(row, id, category.name.clone(), category.kind, guild, session.clone(), cx))
        .on_click(move |_, _, cx| session.update(cx, |session, cx| session.toggle_category(id, cx)))
        .child(
            Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown })
                .size(px(12.)),
        )
        .child(div().flex_1().truncate().child(category.name.clone()))
        .when_some(guild.filter(|_| manages), |row, guild| {
            row.child(
                div()
                    .id(ElementId::Name(format!("category-add-{id}").into()))
                    .flex_none()
                    .invisible()
                    .group_hover("category-row", |style| style.visible())
                    .hover(move |style| style.text_color(c.text))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        super::channel_admin::create(guild, Some(id), false, window, cx);
                    })
                    .child(Icon::new(IconName::Plus).size(px(16.))),
            )
        })
}

/// `unread` is whether there's something new, and how many times it pings
/// the bot.
fn channel_row(channel: SidebarChannel, selected: bool, (unread, mentions): (bool, u32), muted: bool, session: Entity<SessionModel>, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let id = channel.id;
    let guild = session.read(cx).selected_guild;
    let menu_session = session.clone();
    let is_voice = channel.is_voice();
    let unread = !selected && (unread || mentions > 0);
    div()
        .id(ElementId::Name(format!("channel-{id}").into()))
        .group("channel-row")
        .relative()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py(px(6.))
        .rounded(px(6.))
        .cursor_pointer()
        // Same weight either way, or the name reflows when it's selected.
        .font_weight(FontWeight::MEDIUM)
        // Muted ones fade back, like Discord's.
        .text_color(if selected || unread { c.text } else if muted { c.text_muted.opacity(0.5) } else { c.text_muted })
        .when(selected, |row| row.bg(c.selected))
        .when(!selected, |row| row.hover(|style| style.bg(c.hover).text_color(if muted { c.text_muted } else { c.text })))
        .when_some(guild.filter(|_| manages_channels(&session, cx)), |row, guild| draggable(row, id, channel.name.clone(), channel.kind, guild, session.clone(), cx))
        // Like Discord, clicking a voice channel joins it, and opens its chat.
        .on_click(move |_, _, cx| {
            session.update(cx, |session, cx| if is_voice { session.join_voice(id, cx) } else { session.select_channel(id, cx) })
        })
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            cx.stop_propagation();
            let items = channel_menu(&menu_session, guild, id, cx);
            context_menu::open(items, event.position, window, cx);
        })
        .child(Icon::new(channel_icon(channel.kind)).size(px(18.)).text_color(c.text_muted))
        .child(div().flex_1().truncate().child(channel.name))
        .when_some(guild, |row, guild| {
            row.child(
                div()
                    .id(ElementId::Name(format!("channel-gear-{id}").into()))
                    .flex_none()
                    .when(!selected, |this| this.invisible().group_hover("channel-row", |style| style.visible()))
                    .text_color(c.text_muted)
                    .hover(move |style| style.text_color(c.text))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        super::server_settings::open_channel(guild, id, window, cx);
                    })
                    .child(Icon::new(IconName::Settings).size(px(16.))),
            )
        })
        // At the sidebar's edge, past the row's own padding.
        .when(unread, |row| row.child(div().absolute().left(px(-8.)).top(px(12.)).w(px(4.)).h(px(8.)).rounded_r(px(4.)).bg(c.text)))
        .when(mentions > 0 && !selected, |row| row.child(mention_count(mentions, cx)))
}

/// Someone in a voice channel, under it.
fn voice_member_row(member: VoiceMember, channel: Id<ChannelMarker>, session: Entity<SessionModel>, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let user = member.user;
    let guild = session.read(cx).selected_guild;
    let speaking = crate::voice::is_speaking(user, cx);
    // A sound they just played shows its emoji by their name for a moment.
    let effect = cx.try_global::<crate::soundboard::AppSoundboard>().and_then(|board| board.0.read(cx).effect(user).cloned());
    let state_icon = |icon: IconName, by_server: bool, tip: &'static str, key: &'static str| {
        div()
            .id(ElementId::Name(format!("voice-{key}-{channel}-{user}").into()))
            .flex_none()
            .text_color(if by_server { c.danger } else { c.text_muted })
            .child(Icon::new(icon).size(px(14.)))
            .with_tooltip(ElementId::Name(format!("voice-{key}-tip-{channel}-{user}").into()), Tooltip::text(tip))
    };
    div()
        .id(ElementId::Name(format!("voice-member-{channel}-{user}").into()))
        .ml(px(32.))
        .px_2()
        .h(px(32.))
        .flex()
        .items_center()
        .gap_2()
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(if speaking { c.text } else { c.text_muted })
        .hover(|style| style.bg(c.hover).text_color(c.text))
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            cx.stop_propagation();
            let at = point(event.position.x + px(16.), event.position.y - px(20.));
            let menu = UserMenu { session: session.clone(), profile: profile::popout(cx), guild, user, at, side: profile::Side::Right };
            context_menu::open(menu.items(Vec::new(), cx), event.position, window, cx);
        })
        .child(
            // Discord's green ring around whoever is talking.
            div()
                .flex_none()
                .size(px(24.))
                .rounded_full()
                .border_2()
                .border_color(if speaking { c.success } else { transparent_black() })
                // A gap between the ring and the picture, so it shows on green ones too.
                .p(px(1.5))
                .child(Avatar::new(member.avatar.clone(), member.name.clone(), user.get()).size(px(17.))),
        )
        .child(div().flex_1().truncate().child(member.name))
        .when_some(effect, |row, sound| {
            row.child(super::soundboard::emoji(&sound, 16.).unwrap_or_else(|| Icon::new(IconName::Volume2).size(px(14.)).text_color(c.text_muted).into_any_element()))
        })
        .when(member.streaming, |row| {
            row.child(div().flex_none().px(px(4.)).rounded(px(4.)).bg(c.danger).text_color(white()).text_size(px(10.)).font_weight(FontWeight::BOLD).child("LIVE"))
        })
        .when(member.video, |row| row.child(state_icon(IconName::Video, false, "Camera On", "video")))
        .when(member.muted, |row| row.child(state_icon(IconName::MicOff, member.server_muted, if member.server_muted { "Server Muted" } else { "Muted" }, "mute")))
        .when(member.deafened, |row| row.child(state_icon(IconName::HeadphoneOff, member.server_deafened, if member.server_deafened { "Server Deafened" } else { "Deafened" }, "deaf")))
}

/// A thread under its channel, joined to it by a line like in Discord.
fn thread_row(thread: Thread, open: bool, last: bool, (unread, mentions): (bool, u32), session: Entity<SessionModel>, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let id = thread.id;
    let unread = !open && (unread || mentions > 0);
    let line = c.border;
    div()
        .relative()
        .pl(px(30.))
        .h(px(28.))
        .flex()
        .items_center()
        // The line down from the channel, ending in a curve at the last thread.
        .child(div().absolute().left(px(17.)).top(px(-2.)).when(last, |this| this.h(px(16.))).when(!last, |this| this.bottom_0()).w(px(1.5)).bg(line))
        .child(div().absolute().left(px(17.)).top(px(14.)).w(px(9.)).h(px(1.5)).bg(line))
        .child(
            div()
                .id(ElementId::Name(format!("thread-{id}").into()))
                .flex_1()
                .min_w_0()
                .h_full()
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(6.))
                .cursor_pointer()
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if open || unread { c.text } else { c.text_muted })
                .when(open, |row| row.bg(c.selected))
                .when(!open, |row| row.hover(|style| style.bg(c.hover).text_color(c.text)))
                .on_mouse_down(MouseButton::Right, {
                    let session = session.clone();
                    move |event, window, cx| {
                        cx.stop_propagation();
                        let guild = session.read(cx).selected_guild;
                        let items = channel_menu(&session, guild, id, cx);
                        context_menu::open(items, event.position, window, cx);
                    }
                })
                .on_click(move |_, _, cx| session.update(cx, |session, cx| session.open_thread(id, cx)))
                .child(div().flex_1().truncate().child(thread.name))
                .when(mentions > 0 && !open, |row| row.child(mention_count(mentions, cx))),
        )
        .when(unread, |row| row.child(div().absolute().left(px(-8.)).top(px(10.)).w(px(4.)).h(px(8.)).rounded_r(px(4.)).bg(c.text)))
}

/// Right-clicking a channel or thread: mark it read, mute it, copy it.
pub fn channel_menu(session: &Entity<SessionModel>, guild: Option<Id<GuildMarker>>, channel: Id<ChannelMarker>, cx: &App) -> Vec<MenuItem> {
    let muted = session.read(cx).mutes.channel(channel.get());
    let unread = session.read(cx).unread.is_unread(channel.get()) || session.read(cx).unread.mentions(channel.get()) > 0;
    let mut items = Vec::new();
    if unread {
        let session = session.clone();
        items.push(MenuItem::action("Mark As Read", move |_, cx| session.update(cx, |session, cx| session.mark_read(channel, cx))).icon(IconName::Check));
        items.push(MenuItem::Separator);
    }
    let thread = session.read(cx).cache().and_then(|cache| cache.channel(channel)).is_some_and(|channel| channel.kind.is_thread());
    if let Some(guild) = guild {
        items.push(MenuItem::action(if thread { "Edit Thread" } else { "Edit Channel" }, move |window, cx| super::server_settings::open_channel(guild, channel, window, cx)).icon(IconName::Settings));
        items.push(MenuItem::Separator);
    }
    if let Some(follow) = follow_menu(session, channel, cx) {
        items.push(follow);
        items.push(MenuItem::Separator);
    }
    let mute = session.clone();
    items.push(
        MenuItem::action(if muted { "Unmute Channel" } else { "Mute Channel" }, move |_, cx| mute.update(cx, |session, cx| session.set_channel_muted(channel, !muted, cx)))
            .icon(if muted { IconName::Bell } else { IconName::BellOff }),
    );
    items.push(MenuItem::Separator);
    if let Some(guild) = guild {
        items.push(MenuItem::copy("Copy Link", format!("https://discord.com/channels/{guild}/{channel}")).icon(IconName::Link));
    }
    items.push(MenuItem::copy("Copy Channel ID", channel.to_string()).icon(IconName::IdCard));
    if guild.is_some() && !thread && manages_channels(session, cx) {
        items.push(MenuItem::Separator);
        items.push(MenuItem::action("Delete Channel", move |window, cx| super::channel_admin::delete(channel, window, cx)).icon(IconName::Trash).danger());
    }
    items
}

/// A channel or category being dragged to a new place.
#[derive(Clone)]
struct DraggedChannel {
    id: Id<ChannelMarker>,
    name: SharedString,
    kind: ChannelType,
}

impl Render for DraggedChannel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        div()
            .px_2()
            .py(px(6.))
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(6.))
            .bg(c.selected)
            .shadow_lg()
            .font_weight(FontWeight::MEDIUM)
            .opacity(0.9)
            .when(self.kind != ChannelType::GuildCategory, |this| this.child(Icon::new(channel_icon(self.kind)).size(px(18.)).text_color(c.text_muted)))
            .child(self.name.clone())
    }
}

/// Lets a row be dragged, and dropped on to put what's dragged above it,
/// as in Discord.
fn draggable(row: Stateful<Div>, id: Id<ChannelMarker>, name: String, kind: ChannelType, guild: Id<GuildMarker>, session: Entity<SessionModel>, cx: &App) -> Stateful<Div> {
    let accent = cx.colors().accent;
    let dragged = DraggedChannel { id, name: name.into(), kind };
    row.on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
        .drag_over::<DraggedChannel>(move |style, _, _, _| style.border_t_2().border_color(accent))
        .on_drop(move |dragged: &DraggedChannel, _, cx| {
            let model = session.read(cx);
            let (Some(cache), Some(api)) = (model.cache(), model.api()) else { return };
            let moves = botcord_core::channel_settings::moves(&botcord_core::channel_settings::slots(cache, guild), dragged.id, id);
            if moves.is_empty() {
                return;
            }
            let request = botcord_core::session::runtime().spawn(botcord_core::channel_settings::reorder(&api, guild, &moves));
            cx.background_spawn(async move {
                if let Ok(Err(error)) = request.await {
                    tracing::warn!(%error, "couldn't move the channel");
                }
            })
            .detach();
        })
}

/// Whether the bot can add, move and delete channels in the open server.
fn manages_channels(session: &Entity<SessionModel>, cx: &App) -> bool {
    let model = session.read(cx);
    match (model.cache(), model.viewer(), model.selected_guild) {
        (Some(cache), Some(viewer), Some(guild)) => botcord_core::channel_settings::can_manage_channels(cache, guild, viewer),
        _ => false,
    }
}

/// For an announcement channel: a Follow submenu of the channels the bot
/// could send its published messages to.
fn follow_menu(session: &Entity<SessionModel>, channel: Id<ChannelMarker>, cx: &App) -> Option<MenuItem> {
    let model = session.read(cx);
    let (cache, viewer) = (model.cache()?, model.viewer()?);
    if cache.channel(channel)?.kind != twilight_model::channel::ChannelType::GuildAnnouncement {
        return None;
    }
    let targets = botcord_core::message_actions::follow_targets(cache, &model.guild_order, viewer, channel);
    if targets.is_empty() {
        return None;
    }
    let items = targets
        .into_iter()
        .take(12)
        .map(|(target, name, server)| {
            let session = session.clone();
            MenuItem::action(format!("#{name} ({server})"), move |_, cx| {
                let Some(api) = session.read(cx).api() else { return };
                let request = botcord_core::session::runtime().spawn(botcord_core::message_actions::follow(&api, channel, target));
                cx.background_spawn(async move {
                    if let Ok(Err(error)) = request.await {
                        tracing::warn!(%error, "couldn't follow the channel");
                    }
                })
                .detach();
            })
        })
        .collect();
    Some(MenuItem::submenu("Follow", items).icon(IconName::Megaphone))
}

fn mention_count(count: u32, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .flex_none()
        .h(px(16.))
        .min_w(px(16.))
        .px(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(c.danger)
        .text_color(white())
        .text_size(px(12.))
        .font_weight(FontWeight::BOLD)
        .child(if count > 99 { "99+".to_string() } else { count.to_string() })
}
