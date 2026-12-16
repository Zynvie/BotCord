//! Members, the server's invites, and the widget.

use botcord_core::{
    channel_settings::{self, Widget},
    guilds, members,
    messages::{self, avatar_url},
    server_settings,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use jiff::tz::TimeZone;
use twilight_model::{
    channel::ChannelType,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, UserMarker},
    },
};

use super::{ServerSettings, channel::invite_row, divider, label, solid_button, switch_row};
use crate::{
    theme::ActiveColors,
    ui::{avatar::Avatar, context_menu::{self, MenuItem}, menus::UserMenu, profile},
};

pub(super) struct PeoplePage {
    search: Entity<InputState>,
    /// The widget as Discord has it, and as the page shows it.
    widget: Option<Widget>,
    widget_draft: Option<(bool, Option<Id<ChannelMarker>>)>,
}

impl PeoplePage {
    pub fn new(window: &mut Window, cx: &mut Context<ServerSettings>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search by username, nickname or ID"));
        cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        })
        .detach();
        Self { search, widget: None, widget_draft: None }
    }

    pub fn clear(&mut self) {
        self.widget = None;
        self.widget_draft = None;
    }

    fn widget_now(&self) -> Option<(bool, Option<Id<ChannelMarker>>)> {
        let widget = self.widget.as_ref()?;
        Some((widget.enabled, widget.channel_id.as_deref().and_then(|id| id.parse().ok()).filter(|id: &u64| *id != 0).map(Id::new)))
    }

    pub fn widget_dirty(&self) -> bool {
        self.widget_draft.is_some() && self.widget_draft != self.widget_now()
    }
}

/// One member, as the table shows them.
struct Row {
    user: Id<UserMarker>,
    name: String,
    username: String,
    avatar: String,
    color: Option<u32>,
    joined: Option<i64>,
    roles: Vec<(String, u32)>,
}

impl ServerSettings {
    pub(super) fn load_server_invites(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        self.server_invites = None;
        if !self.allowed(super::Section::Invites, cx) {
            return;
        }
        self.run(channel_settings::guild_invites(&api, guild), |this, invites, _, _| this.server_invites = Some(invites), window, cx);
        self.load_incidents(window, cx);
    }

    pub(super) fn load_widget(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        self.people.clear();
        if !self.allowed(super::Section::Widget, cx) {
            return;
        }
        self.run(channel_settings::widget(&api, guild), |this, widget, _, _| {
            this.people.widget = Some(widget);
            this.people.widget_draft = this.people.widget_now();
        }, window, cx);
    }

    pub(super) fn save_widget(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(guild), Some((enabled, channel))) = (self.guild, self.people.widget_draft) else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        self.saving = true;
        self.run(channel_settings::edit_widget(&api, guild, enabled, channel), |this, widget, _, _| {
            this.nag = false;
            this.people.widget = Some(widget);
            this.people.widget_draft = this.people.widget_now();
        }, window, cx);
    }

    pub(super) fn reset_widget(&mut self) {
        self.people.widget_draft = self.people.widget_now();
    }

    pub(super) fn render_members(&self, guild: Id<GuildMarker>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let model = self.session.read(cx);
        let Some(cache) = model.cache().cloned() else { return div().into_any_element() };
        let query = self.people.search.read(cx).value().trim().to_lowercase();
        let roles = server_settings::roles(&cache, guild);
        let mut rows: Vec<Row> = cache
            .guild_members(guild)
            .map(|ids| ids.iter().copied().collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .filter_map(|user| {
                let member = cache.member(guild, user)?;
                let account = cache.user(user)?;
                let name = member.nick().map(str::to_owned).or_else(|| account.global_name.clone()).unwrap_or_else(|| account.name.clone());
                let username = members::username(&account.name, account.discriminator);
                let mine: Vec<(String, u32)> = roles.iter().filter(|role| member.roles().contains(&role.id)).map(|role| (role.name.clone(), role.colors.primary_color)).collect();
                Some(Row {
                    user,
                    color: members::role_color(&cache, member.roles()),
                    joined: member.joined_at().map(|joined| joined.as_micros()),
                    avatar: avatar_url(user, account.avatar, 64),
                    roles: mine,
                    name,
                    username,
                })
            })
            .filter(|row| query.is_empty() || row.name.to_lowercase().contains(&query) || row.username.to_lowercase().contains(&query) || row.user.to_string() == query)
            .collect();
        rows.sort_by(|a, b| b.joined.cmp(&a.joined).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
        let count = rows.len();
        let tz = TimeZone::system();
        let header = |text: &'static str| div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child(text);

        let list: Vec<AnyElement> = rows
            .into_iter()
            .map(|row| {
                let user = row.user;
                let session = self.session.clone();
                let shown: Vec<AnyElement> = row
                    .roles
                    .iter()
                    .take(2)
                    .map(|(name, color)| {
                        div()
                            .px(px(6.))
                            .py(px(2.))
                            .rounded(px(4.))
                            .bg(c.base)
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .text_size(px(12.))
                            .max_w(px(90.))
                            .child(div().size(px(8.)).flex_none().rounded_full().bg(if *color == 0 { Hsla::from(rgb(0x99aab5)) } else { rgb(*color).into() }))
                            .child(div().truncate().child(name.clone()))
                            .into_any_element()
                    })
                    .collect();
                let more = row.roles.len().saturating_sub(2);
                div()
                    .id(SharedString::from(format!("member-{user}")))
                    .px(px(12.))
                    .py(px(8.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(c.border)
                    .hover(move |style| style.bg(c.hover))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(Avatar::new(row.avatar, row.name.clone(), user.get()).size(px(32.)))
                            .child(
                                div()
                                    .min_w_0()
                                    .flex()
                                    .flex_col()
                                    .child(div().truncate().text_size(px(14.)).font_weight(FontWeight::MEDIUM).text_color(row.color.map(|color| Hsla::from(rgb(color))).unwrap_or(c.text)).child(row.name))
                                    .child(div().truncate().text_size(px(12.)).text_color(c.text_muted).child(row.username)),
                            ),
                    )
                    .child(div().w(px(110.)).text_size(px(13.)).text_color(c.text_muted).child(row.joined.map(|joined| messages::format_date(joined, &tz)).unwrap_or_default()))
                    .child(div().w(px(110.)).text_size(px(13.)).text_color(c.text_muted).child(messages::format_date(messages::snowflake_micros(user.get()), &tz)))
                    .child(
                        div()
                            .w(px(200.))
                            .flex()
                            .items_center()
                            .gap(px(4.))
                            .overflow_hidden()
                            .children(shown)
                            .when(more > 0, |this| this.child(div().px(px(6.)).py(px(2.)).rounded(px(4.)).bg(c.base).text_size(px(12.)).child(format!("+{more}"))))
                            .when(row.roles.is_empty(), |this| this.child(div().text_size(px(12.)).text_color(c.text_muted).child("No roles"))),
                    )
                    .child(
                        div()
                            .id(SharedString::from(format!("member-more-{user}")))
                            .size(px(28.))
                            .flex_none()
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(move |style| style.bg(c.selected).text_color(c.text))
                            .on_click(move |event, window, cx| {
                                let at = event.position();
                                let menu = UserMenu { session: session.clone(), profile: profile::popout(cx), guild: Some(guild), user, at, side: profile::Side::Left };
                                let items = menu.items(Vec::new(), cx);
                                context_menu::open(items, at, window, cx);
                            })
                            .child(Icon::new(IconName::Ellipsis).size(px(16.))),
                    )
                    .into_any_element()
            })
            .collect();
        let empty = list.is_empty();

        div()
            .flex()
            .flex_col()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).mb(px(8.)).child("Server Members"))
            .child(div().mb(px(20.)).text_size(px(14.)).text_color(c.text_muted).child("Everyone in the server the bot knows about, newest first. Use ⋯ to moderate someone."))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .mb(px(12.))
                    .child(div().flex_1().child(Input::new(&self.people.search).h(px(36.)).cleanable(true).prefix(Icon::new(IconName::Search).size(px(14.)).text_color(c.text_muted)).aria_label("Search members")))
                    .child(div().flex_none().text_size(px(14.)).text_color(c.text_muted).child(format!("{count} {}", if count == 1 { "member" } else { "members" }))),
            )
            .child(
                div()
                    .px(px(12.))
                    .pb(px(8.))
                    .flex()
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(c.border)
                    .child(div().flex_1().child(header("NAME")))
                    .child(div().w(px(110.)).child(header("MEMBER SINCE")))
                    .child(div().w(px(110.)).child(header("JOINED DISCORD")))
                    .child(div().w(px(200.)).child(header("ROLES")))
                    .child(div().w(px(28.))),
            )
            .children(list)
            .when(empty, |this| this.child(div().py(px(32.)).flex().justify_center().text_size(px(14.)).text_color(c.text_muted).child("No members match your search.")))
            .into_any_element()
    }

    pub(super) fn render_server_invites(&self, guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let Some(cache) = self.session.read(cx).cache().cloned() else { return div().into_any_element() };
        let invites = self.server_invites.clone();
        let loading = allowed && invites.is_none();
        let now_ms = messages::now_micros() / 1000;
        let rows: Vec<AnyElement> = invites.unwrap_or_default().into_iter().map(|invite| invite_row(invite, guild, &cache, now_ms, allowed, true, cx).into_any_element()).collect();
        let empty = rows.is_empty() && !loading && allowed;
        let pauses = self.render_pauses(allowed, cx);
        let header = |text: &'static str| div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child(text);
        div()
            .flex()
            .flex_col()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).mb(px(8.)).child("Invites"))
            .child(div().mb(px(20.)).text_size(px(14.)).text_color(c.text_muted).child("Every active invite link to this server. Make new ones from a channel's settings."))
            .child(pauses)
            .child(
                div()
                    .px(px(12.))
                    .pb(px(8.))
                    .flex()
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(c.border)
                    .child(div().flex_1().child(header("INVITER")))
                    .child(div().w(px(130.)).child(header("CHANNEL")))
                    .child(div().w(px(120.)).child(header("INVITE CODE")))
                    .child(div().w(px(70.)).child(header("USES")))
                    .child(div().w(px(90.)).child(header("EXPIRES")))
                    .child(div().w(px(28.))),
            )
            .children(rows)
            .when(loading, |this| this.child(div().py(px(20.)).flex().justify_center().text_size(px(14.)).text_color(c.text_muted).child("Loading…")))
            .when(empty, |this| this.child(div().py(px(32.)).flex().justify_center().text_size(px(14.)).text_color(c.text_muted).child("No invites yet.")))
            .into_any_element()
    }

    pub(super) fn render_widget(&self, guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let model = self.session.read(cx);
        let Some(cache) = model.cache().cloned() else { return div().into_any_element() };
        let channels: Vec<(Id<ChannelMarker>, String)> = match model.viewer() {
            Some(viewer) => guilds::sidebar(&cache, guild, viewer)
                .into_iter()
                .flat_map(|group| group.channels)
                .filter(|channel| matches!(channel.kind, ChannelType::GuildText | ChannelType::GuildAnnouncement))
                .map(|channel| (channel.id, channel.name))
                .collect(),
            None => Vec::new(),
        };
        let loaded = self.people.widget_draft;
        let (enabled, channel) = loaded.unwrap_or((false, None));
        let ready = allowed && loaded.is_some();
        let entity = cx.entity().downgrade();
        let toggle_entity = entity.clone();
        let toggle = switch_row(
            "widget-enabled",
            "Enable Server Widget",
            Some("Lets websites show who's online in this server, with a button to join it."),
            enabled,
            ready,
            move |on, _, cx| {
                toggle_entity
                    .update(cx, |this, cx| {
                        if let Some(draft) = this.people.widget_draft.as_mut() {
                            draft.0 = on;
                        }
                        cx.notify();
                    })
                    .ok();
            },
            cx,
        )
        .into_any_element();
        let name_of = |id: Option<Id<ChannelMarker>>| id.and_then(|id| channels.iter().find(|(channel, _)| *channel == id)).map(|(_, name)| format!("#{name}")).unwrap_or_else(|| "No Invite".into());
        let select_entity = entity.clone();
        let options: Vec<(Option<Id<ChannelMarker>>, String)> = std::iter::once((None, "No Invite".to_owned())).chain(channels.iter().map(|(id, name)| (Some(*id), format!("#{name}")))).collect();
        let select = self.select(
            "widget-channel",
            name_of(channel),
            move |_| {
                options
                    .iter()
                    .map(|(id, name)| {
                        let (id, entity) = (*id, select_entity.clone());
                        MenuItem::action(name.clone(), move |_, cx| {
                            entity
                                .update(cx, |this, cx| {
                                    if let Some(draft) = this.people.widget_draft.as_mut() {
                                        draft.1 = id;
                                    }
                                    cx.notify();
                                })
                                .ok();
                        })
                    })
                    .collect()
            },
            ready,
            cx,
        );
        let copy_row = |id: &'static str, value: String, cx: &mut Context<Self>| {
            let copied = value.clone();
            div()
                .flex()
                .gap(px(8.))
                .child(div().flex_1().min_w_0().h(px(40.)).px(px(12.)).rounded(px(8.)).bg(c.base).border_1().border_color(c.border).flex().items_center().text_size(px(14.)).child(div().truncate().child(value)))
                .child(solid_button(id, "Copy", c.accent).on_click(cx.listener(move |_, _, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone())))))
        };
        div()
            .flex()
            .flex_col()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).mb(px(20.)).child("Server Widget"))
            .child(toggle)
            .child(divider(cx))
            .child(label("SERVER ID", cx))
            .child(copy_row("widget-copy-id", guild.to_string(), cx))
            .child(div().h(px(16.)))
            .child(label("JSON API", cx))
            .child(copy_row("widget-copy-json", format!("https://discord.com/api/guilds/{guild}/widget.json"), cx))
            .child(divider(cx))
            .child(label("INVITE CHANNEL", cx))
            .child(div().w(px(320.)).child(select))
            .child(div().mt(px(8.)).text_size(px(14.)).text_color(c.text_muted).child("The widget's Join button makes an invite to this channel."))
            .into_any_element()
    }
}
