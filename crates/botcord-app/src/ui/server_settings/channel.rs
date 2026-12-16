//! Channel settings, in the same dialog as the server's: the channel's
//! name and topic, its permission overrides with a tri-state per
//! permission, its invites, and deleting it.

use botcord_core::{
    channel_settings::{self, BITRATES, Invite, SLOWMODES},
    messages,
    server_settings::{self, Override, PermissionInfo},
    session::Cache,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use serde_json::{Value, json};
use twilight_model::{
    channel::{
        Channel, ChannelFlags, ChannelType,
        permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
    },
    guild::Permissions,
    id::{
        Id,
        marker::{ChannelMarker, EmojiMarker, GenericMarker, GuildMarker, TagMarker},
    },
};

use super::{ServerSettings, audit_log::person, community::Editing, divider, label, solid_button, switch_row, text_button};
use crate::{
    session::SessionModel,
    theme::ActiveColors,
    ui::{avatar::Avatar, context_menu::{self, MenuItem}},
};

/// A forum's tag as the page edits it; new ones have no ID yet.
#[derive(Clone, PartialEq, Eq)]
pub(super) struct Tag {
    id: Option<Id<TagMarker>>,
    name: String,
    moderated: bool,
    emoji_id: Option<Id<EmojiMarker>>,
    emoji_name: Option<String>,
}

/// A forum can have this many tags.
const MOST_TAGS: usize = 20;

/// How long threads stay in the list without messages, in minutes.
const ARCHIVE_AFTER: &[(u16, &str)] = &[(60, "1 Hour"), (1440, "24 Hours"), (4320, "3 Days"), (10080, "1 Week")];

#[derive(Clone, PartialEq, Eq)]
pub(super) struct Values {
    slowmode: u16,
    nsfw: bool,
    bitrate: u32,
    user_limit: u32,
    /// Slow mode new threads start with.
    thread_slowmode: u16,
    /// Minutes until threads hide: the default for a channel, a thread's own
    /// for a thread.
    archive: u16,
    /// Forums: 0 by recent activity, 1 by creation time.
    sort: Option<u8>,
    /// Forums: 0 not set, 1 list, 2 gallery.
    layout: u8,
    require_tag: bool,
    reaction: Option<(Option<Id<EmojiMarker>>, Option<String>)>,
    tags: Vec<Tag>,
    /// Threads.
    locked: bool,
    archived: bool,
    invitable: bool,
}

impl Values {
    fn of(channel: &Channel) -> Self {
        let thread = channel.thread_metadata.as_ref();
        Self {
            slowmode: channel.rate_limit_per_user.unwrap_or(0),
            nsfw: channel.nsfw.unwrap_or(false),
            bitrate: channel.bitrate.unwrap_or(64000),
            user_limit: channel.user_limit.unwrap_or(0),
            thread_slowmode: channel.default_thread_rate_limit_per_user.unwrap_or(0),
            archive: match thread {
                Some(thread) => thread.auto_archive_duration.number(),
                None => channel.default_auto_archive_duration.map_or(4320, |duration| duration.number()),
            },
            sort: channel.default_sort_order.map(u8::from),
            layout: channel.default_forum_layout.map_or(0, u8::from),
            require_tag: channel.flags.is_some_and(|flags| flags.contains(ChannelFlags::REQUIRE_TAG)),
            reaction: channel.default_reaction_emoji.as_ref().map(|reaction| (reaction.emoji_id, reaction.emoji_name.clone())),
            tags: channel
                .available_tags
                .iter()
                .flatten()
                .map(|tag| Tag { id: Some(tag.id), name: tag.name.clone(), moderated: tag.moderated, emoji_id: tag.emoji_id, emoji_name: tag.emoji_name.clone() })
                .collect(),
            locked: thread.is_some_and(|thread| thread.locked),
            archived: thread.is_some_and(|thread| thread.archived),
            invitable: thread.and_then(|thread| thread.invitable).unwrap_or(true),
        }
    }

    pub(super) fn set_reaction(&mut self, chosen: Option<&super::community::Chosen>) {
        self.reaction = chosen.map(|chosen| (chosen.id.as_deref().and_then(|id| id.parse().ok()).and_then(Id::new_checked), chosen.id.is_none().then(|| chosen.name.clone())));
    }

    pub(super) fn set_tag_emoji(&mut self, ix: usize, chosen: Option<&super::community::Chosen>) {
        if let Some(tag) = self.tags.get_mut(ix) {
            tag.emoji_id = chosen.and_then(|chosen| chosen.id.as_deref()?.parse().ok()).and_then(Id::new_checked);
            tag.emoji_name = chosen.filter(|chosen| chosen.id.is_none()).map(|chosen| chosen.name.clone());
        }
    }
}

fn is_forum(kind: ChannelType) -> bool {
    matches!(kind, ChannelType::GuildForum | ChannelType::GuildMedia)
}

/// What a tag or reaction emoji looks like, if it has one.
fn emoji_of(id: Option<Id<EmojiMarker>>, name: Option<&str>, side: Pixels) -> Option<AnyElement> {
    super::community::emoji_view(id.map(|id| id.to_string()).as_deref(), name, false, side)
}

pub(super) struct ChannelPage {
    name: Entity<InputState>,
    topic: Entity<InputState>,
    values: Option<Values>,
    /// The overrides as the page shows them, saved together.
    overrides: Vec<PermissionOverwrite>,
    /// Whose overrides the right side shows.
    selected: Option<Id<GenericMarker>>,
    /// None until the list comes in.
    invites: Option<Vec<Invite>>,
    /// The name of the forum tag being edited.
    tag_name: Entity<InputState>,
}

fn input(placeholder: &'static str, window: &mut Window, cx: &mut Context<ServerSettings>) -> Entity<InputState> {
    let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
    cx.subscribe(&state, |_, _, event: &InputEvent, cx| {
        if let InputEvent::Change = event {
            cx.notify();
        }
    })
    .detach();
    state
}

fn channel_of(channel: Id<ChannelMarker>, session: &Entity<SessionModel>, cx: &App) -> Option<Channel> {
    session.read(cx).cache()?.channel(channel).map(|channel| channel.clone())
}

fn is_voice(kind: ChannelType) -> bool {
    matches!(kind, ChannelType::GuildVoice | ChannelType::GuildStageVoice)
}

fn is_category(kind: ChannelType) -> bool {
    kind == ChannelType::GuildCategory
}

/// Overrides that set something; empty ones are left out when saving.
fn meaningful(list: &[PermissionOverwrite]) -> Vec<PermissionOverwrite> {
    list.iter().filter(|entry| !entry.allow.is_empty() || !entry.deny.is_empty()).cloned().collect()
}

impl ChannelPage {
    pub fn new(window: &mut Window, cx: &mut Context<ServerSettings>) -> Self {
        Self {
            name: input("new-channel", window, cx),
            topic: input("Let everyone know how to use this channel!", window, cx),
            values: None,
            overrides: Vec::new(),
            selected: None,
            invites: None,
            tag_name: {
                let state = cx.new(|cx| InputState::new(window, cx).placeholder("Tag name"));
                cx.subscribe(&state, |this, input, event: &InputEvent, cx| {
                    if let InputEvent::Change = event
                        && let Some(Editing::ForumTag(ix)) = this.community.editing
                    {
                        let name = input.read(cx).value().to_string();
                        this.channel_values(cx, |values| {
                            if let Some(tag) = values.tags.get_mut(ix) {
                                tag.name = name;
                            }
                        });
                    }
                })
                .detach();
                state
            },
        }
    }

    /// Fills the pages from the channel as it is now.
    pub fn load(&mut self, channel: Id<ChannelMarker>, session: &Entity<SessionModel>, window: &mut Window, cx: &mut Context<ServerSettings>) {
        let Some(channel) = channel_of(channel, session, cx) else { return };
        let (name, topic) = (channel.name.clone().unwrap_or_default(), channel.topic.clone().unwrap_or_default());
        self.name.update(cx, |input, cx| input.set_value(name, window, cx));
        self.topic.update(cx, |input, cx| input.set_value(topic, window, cx));
        self.values = Some(Values::of(&channel));
        self.overrides = channel.permission_overwrites.clone().unwrap_or_default();
        if self.selected.is_none_or(|selected| !self.overrides.iter().any(|entry| entry.id == selected)) {
            self.selected = channel.guild_id.map(|guild| guild.cast());
        }
    }

    pub fn clear(&mut self) {
        self.values = None;
        self.selected = None;
        self.invites = None;
    }

    /// The overview fields that differ from the channel.
    fn changes(&self, channel: Id<ChannelMarker>, session: &Entity<SessionModel>, cx: &App) -> Option<serde_json::Map<String, Value>> {
        let channel = channel_of(channel, session, cx)?;
        let values = self.values.as_ref()?;
        let now = Values::of(&channel);
        let mut changes = serde_json::Map::new();
        let name = self.name.read(cx).value().trim().to_owned();
        if name != channel.name.clone().unwrap_or_default() {
            changes.insert("name".into(), json!(name));
        }
        let topic = self.topic.read(cx).value().trim().to_owned();
        if !is_voice(channel.kind) && !is_category(channel.kind) && topic != channel.topic.clone().unwrap_or_default() {
            changes.insert("topic".into(), json!(topic));
        }
        if values.slowmode != now.slowmode {
            changes.insert("rate_limit_per_user".into(), json!(values.slowmode));
        }
        if values.nsfw != now.nsfw {
            changes.insert("nsfw".into(), json!(values.nsfw));
        }
        if values.bitrate != now.bitrate {
            changes.insert("bitrate".into(), json!(values.bitrate));
        }
        if values.user_limit != now.user_limit {
            changes.insert("user_limit".into(), json!(values.user_limit));
        }
        if channel.kind.is_thread() {
            if values.archive != now.archive {
                changes.insert("auto_archive_duration".into(), json!(values.archive));
            }
            if values.locked != now.locked {
                changes.insert("locked".into(), json!(values.locked));
            }
            if values.archived != now.archived {
                changes.insert("archived".into(), json!(values.archived));
            }
            if values.invitable != now.invitable {
                changes.insert("invitable".into(), json!(values.invitable));
            }
            return Some(changes);
        }
        if values.thread_slowmode != now.thread_slowmode {
            changes.insert("default_thread_rate_limit_per_user".into(), json!(values.thread_slowmode));
        }
        if values.archive != now.archive && !is_voice(channel.kind) && !is_category(channel.kind) {
            changes.insert("default_auto_archive_duration".into(), json!(values.archive));
        }
        if values.sort != now.sort {
            changes.insert("default_sort_order".into(), json!(values.sort));
        }
        if values.layout != now.layout {
            changes.insert("default_forum_layout".into(), json!(values.layout));
        }
        if values.require_tag != now.require_tag {
            let flags = channel.flags.unwrap_or(ChannelFlags::empty()).difference(ChannelFlags::REQUIRE_TAG);
            let flags = if values.require_tag { flags | ChannelFlags::REQUIRE_TAG } else { flags };
            changes.insert("flags".into(), json!(flags.bits()));
        }
        if values.reaction != now.reaction {
            changes.insert(
                "default_reaction_emoji".into(),
                match &values.reaction {
                    Some((id, name)) => json!({ "emoji_id": id.map(|id| id.to_string()), "emoji_name": name }),
                    None => Value::Null,
                },
            );
        }
        if values.tags != now.tags {
            let tags: Vec<Value> = values
                .tags
                .iter()
                .map(|tag| {
                    let mut entry = json!({
                        "name": tag.name.trim(),
                        "moderated": tag.moderated,
                        "emoji_id": tag.emoji_id.map(|id| id.to_string()),
                        "emoji_name": tag.emoji_name,
                    });
                    if let Some(id) = tag.id {
                        entry["id"] = json!(id.to_string());
                    }
                    entry
                })
                .collect();
            changes.insert("available_tags".into(), Value::Array(tags));
        }
        Some(changes)
    }

    pub fn overview_dirty(&self, channel: Id<ChannelMarker>, session: &Entity<SessionModel>, cx: &App) -> bool {
        self.changes(channel, session, cx).is_some_and(|changes| !changes.is_empty())
    }

    pub fn permissions_dirty(&self, channel: Id<ChannelMarker>, session: &Entity<SessionModel>, cx: &App) -> bool {
        channel_of(channel, session, cx).is_some_and(|channel| !channel_settings::same_overrides(&self.overrides, channel.permission_overwrites.as_deref().unwrap_or_default()))
    }

    /// Why the overview can't be saved as it is.
    pub fn overview_problem(&self) -> Option<&'static str> {
        let values = self.values.as_ref()?;
        if values.tags.iter().any(|tag| tag.name.trim().is_empty()) {
            return Some("Every tag needs a name.");
        }
        None
    }

    pub fn save_overview(&self, channel: Id<ChannelMarker>, session: &Entity<SessionModel>, cx: &App) -> Option<botcord_core::session::ApiFuture<()>> {
        let changes = self.changes(channel, session, cx)?;
        let api = session.read(cx).api()?;
        Some(channel_settings::edit_channel(&api, channel, Value::Object(changes)))
    }

    pub fn save_permissions(&self, channel: Id<ChannelMarker>, session: &Entity<SessionModel>, cx: &App) -> Option<botcord_core::session::ApiFuture<()>> {
        let before = channel_of(channel, session, cx)?.permission_overwrites.unwrap_or_default();
        let api = session.read(cx).api()?;
        Some(channel_settings::save_overrides(&api, channel, &before, &meaningful(&self.overrides)))
    }

    /// The override for `target`, made empty if it isn't there.
    fn entry(&mut self, target: Id<GenericMarker>, kind: PermissionOverwriteType) -> &mut PermissionOverwrite {
        let index = match self.overrides.iter().position(|entry| entry.id == target) {
            Some(index) => index,
            None => {
                self.overrides.push(PermissionOverwrite { id: target, kind, allow: Permissions::empty(), deny: Permissions::empty() });
                self.overrides.len() - 1
            }
        };
        &mut self.overrides[index]
    }
}

impl ServerSettings {
    pub(super) fn channel_values(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Values)) {
        if let Some(values) = self.channel_page.values.as_mut() {
            change(values);
        }
        cx.notify();
    }

    pub(super) fn load_invites(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        self.channel_page.invites = None;
        if !self.channel_can(Permissions::MANAGE_CHANNELS, cx) {
            return;
        }
        self.run(channel_settings::invites(&api, channel), |this, invites, _, _| this.channel_page.invites = Some(invites), window, cx);
    }

    /// Whether the bot has `permission` in the open channel.
    pub(super) fn channel_can(&self, permission: Permissions, cx: &App) -> bool {
        let model = self.session.read(cx);
        match (model.cache(), self.channel, model.viewer()) {
            (Some(cache), Some(channel), Some(bot)) => channel_settings::permissions_in(cache, channel, bot).contains(permission),
            _ => false,
        }
    }

    pub(super) fn delete_channel(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.and_then(|channel| channel_of(channel, &self.session, cx)) else { return };
        let name = channel.name.clone().unwrap_or_default();
        let (title, body) = if is_category(channel.kind) {
            ("Delete Category", format!("Are you sure you want to delete {name}? The channels in it will stay, without a category."))
        } else {
            ("Delete Channel", format!("Are you sure you want to delete #{name}? This cannot be undone."))
        };
        let id = channel.id;
        self.ask(title, body, title, move |this, window, cx| {
            let Some(api) = this.session.read(cx).api() else { return };
            this.run(channel_settings::delete_channel(&api, id), |this, _, _, _| this.guild = None, window, cx);
        });
    }

    pub(super) fn channel_name_label(&self, cx: &App) -> (SharedString, SharedString) {
        let model = self.session.read(cx);
        let Some(channel) = self.channel.and_then(|channel| model.cache()?.channel(channel).map(|channel| channel.clone())) else { return Default::default() };
        let name = channel.name.clone().unwrap_or_default();
        let kind = match channel.kind {
            ChannelType::GuildCategory => "Category",
            ChannelType::GuildVoice | ChannelType::GuildStageVoice => "Voice Channel",
            ChannelType::GuildForum => "Forum Channel",
            ChannelType::GuildMedia => "Media Channel",
            ChannelType::GuildAnnouncement => "Announcement Channel",
            ChannelType::PrivateThread => "Private Thread",
            kind if kind.is_thread() => "Thread",
            _ => "Text Channel",
        };
        let shown = if matches!(channel.kind, ChannelType::GuildCategory | ChannelType::GuildVoice | ChannelType::GuildStageVoice) { name.to_uppercase() } else if channel.kind.is_thread() { name } else { format!("# {name}") };
        (shown.into(), kind.into())
    }

    /// Whether these are a thread's settings.
    pub(super) fn in_thread(&self, cx: &App) -> bool {
        self.channel.and_then(|channel| channel_of(channel, &self.session, cx)).is_some_and(|channel| channel.kind.is_thread())
    }

    pub(super) fn stop_forum_editing(&mut self) {
        if matches!(self.community.editing, Some(Editing::ForumReaction | Editing::ForumTag(_))) {
            self.community.editing = None;
            self.community.choosing_emoji = false;
        }
    }

    fn edit_tag(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let name = self.channel_page.values.as_ref().and_then(|values| values.tags.get(ix)).map(|tag| tag.name.clone()).unwrap_or_default();
        // Its name box first, so filling it doesn't rename another tag.
        self.community.editing = None;
        self.channel_page.tag_name.update(cx, |input, cx| input.set_value(name, window, cx));
        self.community.editing = Some(Editing::ForumTag(ix));
        self.community.choosing_emoji = false;
        self.channel_page.tag_name.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn add_tag(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(values) = self.channel_page.values.as_mut() else { return };
        if values.tags.len() >= MOST_TAGS {
            return;
        }
        values.tags.push(Tag { id: None, name: String::new(), moderated: false, emoji_id: None, emoji_name: None });
        let ix = values.tags.len() - 1;
        self.edit_tag(ix, window, cx);
    }

    fn remove_tag(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.community.editing = None;
        self.community.choosing_emoji = false;
        self.channel_values(cx, |values| {
            if ix < values.tags.len() {
                values.tags.remove(ix);
            }
        });
    }

    fn open_emoji_choices(&mut self, editing: Editing, window: &mut Window, cx: &mut Context<Self>) {
        let same = self.community.editing.as_ref() == Some(&editing);
        self.community.editing = Some(editing);
        self.community.choosing_emoji = !(same && self.community.choosing_emoji);
        self.community.emoji_search.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    /// A forum's tags and default reaction.
    fn render_forum_parts(&self, values: &Values, allowed: bool, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let Some(guild) = self.guild else { return div().into_any_element() };
        let editing = self.community.editing.clone();
        let choosing = self.community.choosing_emoji;
        let emoji_box = |id: SharedString, emoji: Option<AnyElement>| {
            div()
                .id(id)
                .size(px(40.))
                .flex_none()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .bg(c.base)
                .when(allowed, |this| this.cursor_pointer().hover(move |style| style.bg(c.hover)))
                .child(emoji.unwrap_or_else(|| Icon::new(IconName::FaceSlightlySmiling).size(px(20.)).text_color(c.text_muted).into_any_element()))
        };

        let mut tags = div().flex().flex_col().gap(px(8.));
        for (ix, tag) in values.tags.iter().enumerate() {
            let open = editing == Some(Editing::ForumTag(ix));
            let emoji = emoji_of(tag.emoji_id, tag.emoji_name.as_deref(), px(18.));
            if !open {
                tags = tags.child(
                    div()
                        .id(("forum-tag", ix))
                        .px(px(12.))
                        .py(px(10.))
                        .rounded(px(8.))
                        .bg(c.sidebar)
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .when(allowed, |this| {
                            this.cursor_pointer().hover(move |style| style.bg(c.hover)).on_click(cx.listener(move |this, _, window, cx| this.edit_tag(ix, window, cx)))
                        })
                        .children(emoji)
                        .child(div().flex_1().min_w_0().truncate().text_size(px(14.)).child(if tag.name.trim().is_empty() { "Untitled tag".to_owned() } else { tag.name.clone() }))
                        .when(tag.moderated, |this| this.child(div().text_size(px(12.)).text_color(c.text_muted).child("Moderators only")))
                        .when(allowed, |this| this.child(Icon::new(IconName::ChevronRight).size(px(16.)).text_color(c.text_muted))),
                );
                continue;
            }
            let entity = cx.entity().downgrade();
            let moderated = tag.moderated;
            let editor = div()
                .p(px(12.))
                .rounded(px(8.))
                .bg(c.sidebar)
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .child(emoji_box(SharedString::from(format!("forum-tag-emoji-{ix}")), emoji).on_click(cx.listener(move |this, _, window, cx| this.open_emoji_choices(Editing::ForumTag(ix), window, cx))))
                        .child(div().flex_1().child(Input::new(&self.channel_page.tag_name).h(px(40.)).aria_label("Tag name")))
                        .child(text_button(("forum-tag-remove", ix), "Remove", c.danger).on_click(cx.listener(move |this, _, _, cx| this.remove_tag(ix, cx))))
                        .child(solid_button(("forum-tag-done", ix), "Done", c.accent).on_click(cx.listener(|this, _, _, cx| {
                            this.stop_forum_editing();
                            cx.notify();
                        }))),
                )
                .when(choosing, |this| this.child(self.render_emoji_choices(guild, true, cx)))
                .child(switch_row(
                    ("forum-tag-moderated", ix),
                    "Only moderators can use this tag",
                    Some("People who can manage threads can still add and remove it."),
                    moderated,
                    true,
                    move |on, _, cx| {
                        entity
                            .update(cx, |this, cx| {
                                this.channel_values(cx, |values| {
                                    if let Some(tag) = values.tags.get_mut(ix) {
                                        tag.moderated = on;
                                    }
                                })
                            })
                            .ok();
                    },
                    cx,
                ));
            tags = tags.child(editor);
        }
        let can_add = allowed && values.tags.len() < MOST_TAGS;

        let reaction = values.reaction.as_ref().and_then(|(id, name)| emoji_of(*id, name.as_deref(), px(24.)));
        let has_reaction = reaction.is_some();
        let reaction_open = editing == Some(Editing::ForumReaction) && choosing;
        let reaction_box = emoji_box("forum-reaction".into(), reaction).when(allowed, |this| {
            this.on_click(cx.listener(|this, _, window, cx| this.open_emoji_choices(Editing::ForumReaction, window, cx)))
        });
        let reaction_choices = reaction_open.then(|| self.render_emoji_choices(guild, has_reaction, cx));

        div()
            .flex()
            .flex_col()
            .child(divider(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .child(div().flex_1().child(label("TAGS", cx)))
                    .when(can_add, |this| this.child(text_button("forum-tag-add", "+ Add Tag", c.link).on_click(cx.listener(|this, _, window, cx| this.add_tag(window, cx))))),
            )
            .child(div().mb(px(10.)).text_size(px(14.)).text_color(c.text_muted).child(format!("Tags help people find posts. Up to {MOST_TAGS}.")))
            .when(values.tags.is_empty(), |this| this.child(div().text_size(px(14.)).text_color(c.text_muted).child("No tags yet.")))
            .child(tags)
            .child(divider(cx))
            .child(label("DEFAULT REACTION", cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(reaction_box)
                    .child(div().text_size(px(14.)).text_color(c.text_muted).child(if has_reaction { "Added to every new post." } else { "Choose an emoji added to every new post." })),
            )
            .children(reaction_choices.map(|choices| div().mt(px(8.)).child(choices)))
            .into_any_element()
    }

    pub(super) fn render_channel_overview(&self, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let Some(channel) = self.channel.and_then(|channel| channel_of(channel, &self.session, cx)) else { return div().into_any_element() };
        let Some(values) = self.channel_page.values.clone() else { return div().into_any_element() };
        let entity = cx.entity().downgrade();
        let texty = !is_voice(channel.kind) && !is_category(channel.kind);
        let thread = channel.kind.is_thread();
        let forum = is_forum(channel.kind);
        // Made first: these need the context for clicks.
        let forum_parts = forum.then(|| self.render_forum_parts(&values, allowed, cx));

        let pick = |id: &'static str, now: String, choices: Vec<(u16, String)>, set: fn(&mut Values, u16)| {
            let entity = entity.clone();
            self.select(
                id,
                now,
                move |_| {
                    choices
                        .iter()
                        .map(|(value, name)| {
                            let (value, entity) = (*value, entity.clone());
                            MenuItem::action(name.clone(), move |_, cx| {
                                entity.update(cx, |this, cx| this.channel_values(cx, |values| set(values, value))).ok();
                            })
                        })
                        .collect()
                },
                allowed,
                cx,
            )
        };
        let slowmode_name = |secs: u16| SLOWMODES.iter().find(|(value, _)| *value == secs).map_or_else(|| channel_settings::slowmode_words(secs), |(_, name)| (*name).to_owned());
        let slowmodes = || SLOWMODES.iter().map(|(secs, name)| (*secs, (*name).to_owned())).collect::<Vec<_>>();
        let archive_name = ARCHIVE_AFTER.iter().find(|(minutes, _)| *minutes == values.archive).map_or_else(|| format!("{} minutes", values.archive), |(_, name)| (*name).to_owned());
        let archive = pick("channel-archive", archive_name, ARCHIVE_AFTER.iter().map(|(minutes, name)| (*minutes, (*name).to_owned())).collect(), |values, minutes| values.archive = minutes);
        let thread_slowmode = pick("channel-thread-slowmode", slowmode_name(values.thread_slowmode), slowmodes(), |values, secs| values.thread_slowmode = secs);
        let sort = pick(
            "channel-sort",
            match values.sort {
                Some(1) => "Creation Time",
                Some(_) => "Recent Activity",
                None => "Not set",
            }
            .to_owned(),
            vec![(0, "Recent Activity".to_owned()), (1, "Creation Time".to_owned())],
            |values, sort| values.sort = Some(sort as u8),
        );
        let layout = pick(
            "channel-layout",
            match values.layout {
                1 => "List View",
                2 => "Gallery View",
                _ => "Not set",
            }
            .to_owned(),
            vec![(0, "Not set".to_owned()), (1, "List View".to_owned()), (2, "Gallery View".to_owned())],
            |values, layout| values.layout = layout as u8,
        );
        let switch = |id: &'static str, title: &'static str, note: &'static str, on: bool, set: fn(&mut Values, bool)| {
            let entity = entity.clone();
            switch_row(id, title, Some(note), on, allowed, move |on, _, cx| {
                entity.update(cx, |this, cx| this.channel_values(cx, |values| set(values, on))).ok();
            }, cx)
        };
        let require_tag = forum.then(|| switch(
            "channel-require-tag",
            "Require people to tag their posts",
            "Posts will need at least one tag.",
            values.require_tag,
            |values, on| values.require_tag = on,
        ));
        let thread_switches = thread.then(|| {
            div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .child(switch("thread-locked", "Lock Thread", "Only people who can manage threads can send messages or reopen it.", values.locked, |values, on| values.locked = on))
                .child(switch("thread-archived", "Close Thread", "It's hidden from the list until someone sends a message, unless it's locked.", values.archived, |values, on| values.archived = on))
                .when(channel.kind == ChannelType::PrivateThread, |this| {
                    this.child(switch("thread-invitable", "Allow Anyone to Invite", "Anyone in the thread can add others to it, not only moderators.", values.invitable, |values, on| values.invitable = on))
                })
        });

        let slowmode_entity = entity.clone();
        let slowmode = self.select(
            "channel-slowmode",
            SLOWMODES.iter().find(|(secs, _)| *secs == values.slowmode).map(|(_, name)| *name).unwrap_or("Custom"),
            move |_| {
                SLOWMODES
                    .iter()
                    .map(|(secs, name)| {
                        let (secs, entity) = (*secs, slowmode_entity.clone());
                        MenuItem::action(*name, move |_, cx| {
                            entity.update(cx, |this, cx| this.channel_values(cx, |values| values.slowmode = secs)).ok();
                        })
                    })
                    .collect()
            },
            allowed,
            cx,
        );
        let bitrate_entity = entity.clone();
        let bitrate = self.select(
            "channel-bitrate",
            BITRATES.iter().find(|(rate, _)| *rate == values.bitrate).map(|(_, name)| (*name).to_owned()).unwrap_or_else(|| format!("{}kbps", values.bitrate / 1000)),
            move |_| {
                BITRATES
                    .iter()
                    .map(|(rate, name)| {
                        let (rate, entity) = (*rate, bitrate_entity.clone());
                        MenuItem::action(*name, move |_, cx| {
                            entity.update(cx, |this, cx| this.channel_values(cx, |values| values.bitrate = rate)).ok();
                        })
                    })
                    .collect()
            },
            allowed,
            cx,
        );
        let limit_entity = entity.clone();
        let user_limit = self.select(
            "channel-user-limit",
            if values.user_limit == 0 { "No limit".to_owned() } else { format!("{} users", values.user_limit) },
            move |_| {
                [0u32, 2, 3, 4, 5, 10, 15, 20, 25, 50, 99]
                    .into_iter()
                    .map(|limit| {
                        let entity = limit_entity.clone();
                        MenuItem::action(if limit == 0 { "No limit".to_owned() } else { format!("{limit} users") }, move |_, cx| {
                            entity.update(cx, |this, cx| this.channel_values(cx, |values| values.user_limit = limit)).ok();
                        })
                    })
                    .collect()
            },
            allowed,
            cx,
        );
        let nsfw_entity = entity.clone();
        let nsfw = switch_row(
            "channel-nsfw",
            "Age-Restricted Channel",
            Some("Users will need to confirm they are of over legal age to view the content in this channel."),
            values.nsfw,
            allowed,
            move |on, _, cx| {
                nsfw_entity.update(cx, |this, cx| this.channel_values(cx, |values| values.nsfw = on)).ok();
            },
            cx,
        );

        div()
            .flex()
            .flex_col()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).mb(px(20.)).child("Overview"))
            .child(label(if is_category(channel.kind) { "CATEGORY NAME" } else if thread { "THREAD NAME" } else { "CHANNEL NAME" }, cx))
            .child(Input::new(&self.channel_page.name).h(px(40.)).disabled(!allowed).aria_label("Channel name"))
            .when(texty && !thread, |this| {
                this.child(divider(cx))
                    .child(label(if forum { "POST GUIDELINES" } else { "CHANNEL TOPIC" }, cx))
                    .child(Input::new(&self.channel_page.topic).h(px(40.)).disabled(!allowed).aria_label("Channel topic"))
                    .child(div().mt(px(6.)).text_size(px(12.)).text_color(c.text_muted).child(format!("{} / {}", self.channel_page.topic.read(cx).value().chars().count(), if forum { 4096 } else { 1024 })))
            })
            .children(forum_parts)
            .when(texty, |this| {
                this.child(divider(cx))
                    .child(label(if forum { "POST SLOWMODE" } else { "SLOWMODE" }, cx))
                    .child(div().w(px(240.)).child(slowmode))
                    .child(div().mt(px(8.)).text_size(px(14.)).text_color(c.text_muted).child(if thread {
                        "Members will only be able to send one message per this interval, unless they have Bypass Slowmode, Manage Threads or Manage Messages."
                    } else if forum {
                        "Members will only be able to make one post per this interval, unless they have Bypass Slowmode, Manage Channel or Manage Messages."
                    } else {
                        "Members will only be able to send one message and create one thread per this interval, unless they have Bypass Slowmode, Manage Channel or Manage Messages."
                    }))
            })
            .when(texty && !thread && channel.kind != ChannelType::GuildAnnouncement || forum, |this| {
                this.child(divider(cx))
                    .child(label(if forum { "DEFAULT SLOWMODE IN POSTS" } else { "DEFAULT SLOWMODE IN THREADS" }, cx))
                    .child(div().w(px(240.)).child(thread_slowmode))
                    .child(div().mt(px(8.)).text_size(px(14.)).text_color(c.text_muted).child("New threads start with this slowmode."))
            })
            .when(texty, |this| {
                this.child(divider(cx))
                    .child(label("HIDE AFTER INACTIVITY", cx))
                    .child(div().w(px(240.)).child(archive))
                    .child(div().mt(px(8.)).text_size(px(14.)).text_color(c.text_muted).child(if thread {
                        "The thread stops showing in the channel list after this long without new messages."
                    } else {
                        "New threads stop showing in the channel list after this long without new messages."
                    }))
            })
            .when(forum, |this| {
                this.child(divider(cx))
                    .child(label("DEFAULT SORT ORDER", cx))
                    .child(div().w(px(240.)).child(sort))
                    .when(channel.kind == ChannelType::GuildForum, |this| {
                        this.child(divider(cx)).child(label("DEFAULT LAYOUT", cx)).child(div().w(px(240.)).child(layout))
                    })
            })
            .when_some(require_tag, |this, row| this.child(divider(cx)).child(row))
            .when_some(thread_switches, |this, rows| this.child(divider(cx)).child(rows))
            .when(texty && !thread, |this| this.child(divider(cx)).child(nsfw))
            .when(is_voice(channel.kind), |this| {
                this.child(divider(cx))
                    .child(div().flex().gap(px(16.)).child(div().flex_1().flex().flex_col().child(label("BITRATE", cx)).child(bitrate)).child(div().flex_1().flex().flex_col().child(label("USER LIMIT", cx)).child(user_limit)))
                    .child(div().mt(px(8.)).text_size(px(14.)).text_color(c.text_muted).child("Higher bitrates sound better but use more data. Boosted servers can go above 96kbps."))
            })
            .into_any_element()
    }

    pub(super) fn render_channel_permissions(&self, guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let model = self.session.read(cx);
        let (Some(cache), Some(bot)) = (model.cache().cloned(), model.viewer()) else { return div().into_any_element() };
        let Some(channel) = self.channel.and_then(|channel| cache.channel(channel).map(|channel| channel.clone())) else { return div().into_any_element() };
        let page = &self.channel_page;
        let everyone: Id<GenericMarker> = guild.cast();
        let mine = channel_settings::permissions_in(&cache, channel.id, bot);
        let admin = mine.contains(Permissions::ADMINISTRATOR);

        // Synced with the category, or not.
        let parent = channel.parent_id.and_then(|parent| cache.channel(parent).map(|parent| parent.clone()));
        let sync = parent.map(|parent| {
            let synced = channel_settings::same_overrides(&page.overrides, parent.permission_overwrites.as_deref().unwrap_or_default());
            let parent_name = parent.name.clone().unwrap_or_default().to_uppercase();
            let theirs = parent.permission_overwrites.clone().unwrap_or_default();
            div()
                .mb(px(20.))
                .px(px(16.))
                .py(px(12.))
                .rounded(px(8.))
                .bg(c.sidebar)
                .flex()
                .items_center()
                .gap(px(12.))
                .child(Icon::new(if synced { IconName::Link } else { IconName::Unlink }).size(px(18.)).text_color(if synced { c.success } else { c.text_muted }))
                .child(
                    div()
                        .flex_1()
                        .flex()
                        .flex_wrap()
                        .gap_x(px(4.))
                        .text_size(px(14.))
                        .child(if synced { "Permissions synced with category: " } else { "Permissions not synced with category: " })
                        .child(div().font_weight(FontWeight::SEMIBOLD).child(parent_name)),
                )
                .when(!synced && allowed, |this| {
                    this.child(solid_button("channel-sync", "Sync Now", c.accent).on_click(cx.listener(move |this, _, _, cx| {
                        this.channel_page.overrides = theirs.clone();
                        cx.notify();
                    })))
                })
        });

        // The private switch: @everyone can't see it.
        let private = channel_settings::is_private(&page.overrides, everyone);
        let entity = cx.entity().downgrade();
        let private_entity = entity.clone();
        let private_row = switch_row(
            "channel-private",
            if is_category(channel.kind) { "Private Category" } else { "Private Channel" },
            Some("By making a channel private, only select members and roles will be able to view this channel."),
            private,
            allowed && (admin || mine.contains(Permissions::VIEW_CHANNEL)),
            move |on, _, cx| {
                private_entity
                    .update(cx, |this, cx| {
                        let entry = this.channel_page.entry(everyone, PermissionOverwriteType::Role);
                        Override::apply(if on { Override::Deny } else { Override::Inherit }, &mut entry.allow, &mut entry.deny, Permissions::VIEW_CHANNEL);
                        // So the bot doesn't lock itself out.
                        if on && !admin {
                            let entry = this.channel_page.entry(bot.cast(), PermissionOverwriteType::Member);
                            Override::apply(Override::Allow, &mut entry.allow, &mut entry.deny, Permissions::VIEW_CHANNEL);
                        }
                        cx.notify();
                    })
                    .ok();
            },
            cx,
        )
        .into_any_element();

        // Who has overrides: roles highest first, @everyone, then members.
        let roles = server_settings::roles(&cache, guild);
        let mut targets: Vec<(Id<GenericMarker>, PermissionOverwriteType)> = roles
            .iter()
            .filter(|role| role.id.cast() == everyone || page.overrides.iter().any(|entry| entry.id == role.id.cast()))
            .map(|role| (role.id.cast(), PermissionOverwriteType::Role))
            .collect();
        targets.extend(page.overrides.iter().filter(|entry| entry.kind == PermissionOverwriteType::Member).map(|entry| (entry.id, entry.kind)));
        let selected = page.selected.filter(|selected| targets.iter().any(|(id, _)| id == selected)).unwrap_or(everyone);

        let list: Vec<AnyElement> = targets
            .iter()
            .map(|(id, kind)| {
                let id = *id;
                let is_selected = id == selected;
                let (name, color, avatar): (String, Hsla, Option<String>) = match kind {
                    PermissionOverwriteType::Member => {
                        let (name, color, avatar) = person(&cache, guild, &Default::default(), id.cast());
                        (name, color.map(|color| rgb(color).into()).unwrap_or(c.text), Some(avatar))
                    }
                    _ => match roles.iter().find(|role| role.id.cast() == id) {
                        Some(role) if role.id.cast() == everyone => ("@everyone".into(), c.text, None),
                        Some(role) => (role.name.clone(), if role.colors.primary_color == 0 { c.text } else { rgb(role.colors.primary_color).into() }, None),
                        None => ("deleted-role".into(), c.text_muted, None),
                    },
                };
                let removable = allowed && id != everyone;
                div()
                    .id(SharedString::from(format!("override-{id}")))
                    .group("override-row")
                    .h(px(34.))
                    .px(px(8.))
                    .rounded(px(6.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .text_size(px(14.))
                    .when(is_selected, |this| this.bg(c.selected))
                    .when(!is_selected, |this| this.hover(move |style| style.bg(c.hover)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.channel_page.selected = Some(id);
                        cx.notify();
                    }))
                    .map(|this| match &avatar {
                        Some(avatar) => this.child(Avatar::new(avatar.clone(), name.clone(), id.get()).size(px(20.))),
                        None => this.child(div().size(px(12.)).flex_none().rounded_full().bg(color)),
                    })
                    .child(div().flex_1().min_w_0().truncate().text_color(if is_selected { c.text } else { c.text_muted }).child(name))
                    .when(removable, |this| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("override-remove-{id}")))
                                .invisible()
                                .group_hover("override-row", |style| style.visible())
                                .text_color(c.text_muted)
                                .hover(move |style| style.text_color(c.text))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.channel_page.overrides.retain(|entry| entry.id != id);
                                    if this.channel_page.selected == Some(id) {
                                        this.channel_page.selected = Some(everyone);
                                    }
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::X).size(px(14.))),
                        )
                    })
                    .into_any_element()
            })
            .collect();

        // Adding a role or member to the list.
        let taken: Vec<Id<GenericMarker>> = targets.iter().map(|(id, _)| *id).collect();
        let add_roles: Vec<(Id<GenericMarker>, String)> = roles.iter().filter(|role| !taken.contains(&role.id.cast())).map(|role| (role.id.cast(), role.name.clone())).collect();
        let mut add_members: Vec<(Id<GenericMarker>, String)> = cache
            .guild_members(guild)
            .map(|ids| ids.iter().copied().collect::<Vec<_>>())
            .unwrap_or_default()
            .into_iter()
            .filter(|user| !taken.contains(&user.cast()))
            .map(|user| (user.cast(), person(&cache, guild, &Default::default(), user).0))
            .collect();
        add_members.sort_by_key(|(_, name)| name.to_lowercase());
        add_members.truncate(25);
        let add_entity = entity.clone();
        let add_spot: super::Spot = Default::default();
        let add_at = add_spot.clone();
        let add = div()
            .id("override-add")
            .relative()
            .size(px(24.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .text_color(c.text_muted)
            .when(allowed, |this| {
                this.cursor_pointer().hover(move |style| style.bg(c.hover).text_color(c.text)).on_click(move |_, window, cx| {
                    let pick = |list: &Vec<(Id<GenericMarker>, String)>, kind: PermissionOverwriteType| -> Vec<MenuItem> {
                        list.iter()
                            .map(|(id, name)| {
                                let (id, entity) = (*id, add_entity.clone());
                                MenuItem::action(name.clone(), move |_, cx| {
                                    entity
                                        .update(cx, |this, cx| {
                                            this.channel_page.entry(id, kind);
                                            this.channel_page.selected = Some(id);
                                            cx.notify();
                                        })
                                        .ok();
                                })
                            })
                            .collect()
                    };
                    let mut items = vec![MenuItem::submenu("Roles", pick(&add_roles, PermissionOverwriteType::Role)), MenuItem::submenu("Members", pick(&add_members, PermissionOverwriteType::Member))];
                    if add_roles.is_empty() {
                        items.remove(0);
                    }
                    if let Some(bounds) = add_at.get() {
                        context_menu::open(items, bounds.bottom_left() + point(px(0.), px(4.)), window, cx);
                    }
                })
            })
            .child(Icon::new(IconName::Plus).size(px(16.)))
            .child(canvas(move |bounds, _, _| add_spot.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0());

        // The selected one's settings, per permission.
        let entry = page.overrides.iter().find(|entry| entry.id == selected).cloned();
        let (allow, deny) = entry.as_ref().map(|entry| (entry.allow, entry.deny)).unwrap_or((Permissions::empty(), Permissions::empty()));
        let selected_kind = targets.iter().find(|(id, _)| *id == selected).map(|(_, kind)| *kind).unwrap_or(PermissionOverwriteType::Role);
        let groups = channel_settings::permission_groups(channel.kind);
        let mut rows: Vec<AnyElement> = Vec::new();
        for (group, list) in groups {
            rows.push(div().mt(px(20.)).mb(px(4.)).text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child(group.to_uppercase()).into_any_element());
            for info in list {
                rows.push(self.override_row(info, Override::of(allow, deny, info.flag), allowed && (admin || mine.contains(info.flag)), selected, selected_kind, cx).into_any_element());
            }
        }

        div()
            .flex()
            .flex_col()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).mb(px(8.)).child("Channel Permissions"))
            .child(div().mb(px(20.)).text_size(px(14.)).text_color(c.text_muted).child("Use permissions to customize who can do what in this channel."))
            .children(sync)
            .child(div().p(px(16.)).rounded(px(8.)).bg(c.sidebar).child(private_row))
            .child(div().mt(px(28.)).text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Advanced permissions"))
            .child(
                div()
                    .mt(px(12.))
                    .flex()
                    .gap(px(20.))
                    .child(
                        div()
                            .w(px(200.))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .justify_between()
                                    .mb(px(6.))
                                    .px(px(8.))
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c.text_muted)
                                    .child("ROLES/MEMBERS")
                                    .child(add),
                            )
                            .children(list),
                    )
                    .child(div().flex_1().min_w_0().flex().flex_col().children(rows)),
            )
            .into_any_element()
    }

    fn override_row(&self, info: &'static PermissionInfo, value: Override, enabled: bool, target: Id<GenericMarker>, kind: PermissionOverwriteType, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let flag = info.flag;
        let button = |choice: Override, icon: IconName, on: Hsla, cx: &mut Context<Self>| {
            let active = value == choice;
            div()
                .id(SharedString::from(format!("override-{}-{choice:?}", flag.bits())))
                .w(px(32.))
                .h(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .when(active, |this| this.bg(on).text_color(rgb(0xffffff)))
                .when(!active, |this| this.text_color(c.text_muted))
                .when(enabled && !active, |this| this.cursor_pointer().hover(move |style| style.bg(c.hover)))
                .when(enabled, |this| {
                    this.on_click(cx.listener(move |this, _, _, cx| {
                        let entry = this.channel_page.entry(target, kind);
                        choice.apply(&mut entry.allow, &mut entry.deny, flag);
                        cx.notify();
                    }))
                })
                .child(Icon::new(icon).size(px(16.)))
        };
        div()
            .py(px(12.))
            .border_b_1()
            .border_color(c.border)
            .flex()
            .items_start()
            .gap(px(20.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .child(div().text_size(px(15.)).font_weight(FontWeight::MEDIUM).child(info.name))
                    .child(div().text_size(px(13.)).text_color(c.text_muted).child(info.description))
                    .when(!enabled, |this| {
                        this.child(div().flex().items_center().gap(px(6.)).text_size(px(12.)).text_color(c.text_muted).child(Icon::new(IconName::Lock).size(px(12.))).child("The bot doesn't have this permission here, so it can't change it."))
                    }),
            )
            .child(
                div()
                    .flex_none()
                    .flex()
                    .rounded(px(6.))
                    .overflow_hidden()
                    .border_1()
                    .border_color(c.border)
                    .when(!enabled, |this| this.opacity(0.5))
                    .child(button(Override::Deny, IconName::X, rgb(0xda373c).into(), cx))
                    .child(div().w(px(1.)).bg(c.border))
                    .child(button(Override::Inherit, IconName::Slash, c.selected, cx))
                    .child(div().w(px(1.)).bg(c.border))
                    .child(button(Override::Allow, IconName::Check, rgb(0x248046).into(), cx)),
            )
    }

    pub(super) fn render_channel_invites(&self, guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let Some(cache) = self.session.read(cx).cache().cloned() else { return div().into_any_element() };
        let can_create = self.channel_can(Permissions::CREATE_INVITE, cx);
        let invites = self.channel_page.invites.clone();
        let loading = allowed && invites.is_none();
        let now_ms = messages::now_micros() / 1000;
        let rows: Vec<AnyElement> = invites.unwrap_or_default().into_iter().map(|invite| invite_row(invite, guild, &cache, now_ms, allowed, false, cx).into_any_element()).collect();
        let empty = rows.is_empty() && !loading && allowed;
        let header = |text: &'static str| div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child(text);

        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .mb(px(8.))
                    .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Invites"))
                    .when(can_create, |this| {
                        this.child(solid_button("invite-create", "Create Invite", c.accent).on_click(cx.listener(|this, _, window, cx| {
                            let (Some(channel), Some(api)) = (this.channel, this.session.read(cx).api()) else { return };
                            this.run(channel_settings::create_invite(&api, channel, 604_800, 0), |this, invite, _, cx| {
                                cx.write_to_clipboard(ClipboardItem::new_string(format!("https://discord.gg/{}", invite.code)));
                                this.channel_page.invites.get_or_insert_default().insert(0, invite);
                            }, window, cx);
                        })))
                    }),
            )
            .child(div().mb(px(20.)).text_size(px(14.)).text_color(c.text_muted).child("Here's a list of all active invite links for this channel. New ones last 7 days and are copied when made."))
            .child(
                div()
                    .px(px(12.))
                    .pb(px(8.))
                    .flex()
                    .gap(px(12.))
                    .border_b_1()
                    .border_color(c.border)
                    .child(div().flex_1().child(header("INVITER")))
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
}

pub(super) fn invite_row(invite: Invite, guild: Id<GuildMarker>, cache: &Cache, now_ms: i64, can_revoke: bool, channel_column: bool, cx: &mut Context<ServerSettings>) -> impl IntoElement + use<> {
    let c = cx.colors();
    let (name, avatar, seed) = match &invite.inviter {
        Some(user) => {
            let (name, _, avatar) = person(cache, guild, &[(user.id, user.clone())].into_iter().collect(), user.id);
            (name, avatar, user.id.get())
        }
        None => ("Unknown".into(), String::new(), 0),
    };
    let uses = if invite.max_uses == 0 { invite.uses.to_string() } else { format!("{}/{}", invite.uses, invite.max_uses) };
    let expires = invite.expires_ms().map(|ms| channel_settings::countdown(ms, now_ms)).unwrap_or_else(|| "∞".into());
    let code = invite.code.clone();
    div()
        .id(SharedString::from(format!("invite-{}", invite.code)))
        .group("invite-row")
        .px(px(12.))
        .py(px(10.))
        .flex()
        .items_center()
        .gap(px(12.))
        .border_b_1()
        .border_color(c.border)
        .text_size(px(14.))
        .hover(move |style| style.bg(c.hover))
        .child(div().flex_1().min_w_0().flex().items_center().gap(px(10.)).child(Avatar::new(avatar, name.clone(), seed).size(px(28.))).child(div().truncate().child(name)))
        .when(channel_column, |this| this.child(div().w(px(130.)).truncate().text_color(c.text_muted).child(invite.channel.as_ref().and_then(|channel| channel.name.clone()).map(|name| format!("#{name}")).unwrap_or_default())))
        .child(div().w(px(120.)).truncate().font_family("monospace").child(invite.code.clone()))
        .child(div().w(px(70.)).child(uses))
        .child(div().w(px(90.)).text_color(c.text_muted).child(expires))
        .child(
            div()
                .w(px(28.))
                .flex()
                .justify_center()
                .when(can_revoke, |this| {
                    this.child(
                        div()
                            .id(SharedString::from(format!("invite-revoke-{code}")))
                            .invisible()
                            .group_hover("invite-row", |style| style.visible())
                            .size(px(24.))
                            .rounded(px(6.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(|style| style.bg(rgb(0xda373c)).text_color(rgb(0xffffff)))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                let Some(api) = this.session.read(cx).api() else { return };
                                let code = code.clone();
                                this.run(channel_settings::delete_invite(&api, &code), move |this, _, _, _| {
                                    for invites in [this.channel_page.invites.as_mut(), this.server_invites.as_mut()].into_iter().flatten() {
                                        invites.retain(|invite| invite.code != code);
                                    }
                                }, window, cx);
                            }))
                            .child(Icon::new(IconName::X).size(px(14.))),
                    )
                }),
        )
}
