//! The message area in the middle: channel header, messages and composer.

use std::{collections::HashMap, rc::Rc};

use botcord_core::{
    guilds::{self, SidebarChannel},
    messages::{self, Author, Body, ChatMessage, Segment},
    session::Cache,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{InputEvent, Textarea, TextareaState};
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::{civil::Date, tz::TimeZone};
use twilight_model::{
    channel::ChannelType,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker, UserMarker},
    },
};

use super::{
    DEVELOPER_PORTAL,
    avatar::Avatar,
    channel_sidebar::channel_icon,
    profile::{ProfilePopout, Side},
    rich_text::RichText,
};
use crate::{
    messages::{History, HistoryChanged, LoadStatus, MessageStore},
    session::{SessionModel, Status},
    theme::ActiveColors,
};

/// Space between the left edge and the message text, which the avatar sits in.
const GUTTER: Pixels = px(72.);
/// The message box's height with one line in it: the user panel's.
const COMPOSER_HEIGHT: Pixels = px(56.);
/// Puts one line of text in the middle of the box, on top of the
/// textarea's own padding.
const COMPOSER_TEXT_PADDING: Pixels = px(9.);
/// How close to the top the list has to be before older messages load.
const LOAD_OLDER_WITHIN_ROWS: usize = 5;

/// One line of the message list.
#[derive(Clone, PartialEq)]
enum Row {
    /// "Welcome to #channel!", above the first message.
    Intro,
    Day(Date),
    Message {
        message: Rc<ChatMessage>,
        group_start: bool,
        state: SendState,
    },
}

/// Whether Discord has a message yet.
#[derive(Clone, PartialEq)]
enum SendState {
    Sent,
    Sending,
    Failed(SharedString),
}

/// What identifies a row across updates, so the list can stay where it was.
#[derive(Clone, Copy, PartialEq)]
enum RowKey {
    Intro,
    Day(Date),
    Message(Id<MessageMarker>),
}

impl Row {
    fn key(&self) -> RowKey {
        match self {
            Row::Intro => RowKey::Intro,
            Row::Day(day) => RowKey::Day(*day),
            Row::Message { message, .. } => RowKey::Message(message.id),
        }
    }
}

/// The rows shown for one channel and where the list is scrolled to.
struct ChannelList {
    rows: Rc<[Row]>,
    scroller: Entity<MessageScrollerState>,
}

pub struct ChatView {
    session: Entity<SessionModel>,
    store: Entity<MessageStore>,
    /// The open channel, if messages can be read and sent in it.
    channel: Option<Id<ChannelMarker>>,
    messages: Entity<MessagesView>,
    composer: Entity<TextareaState>,
    /// What was typed in channels other than the open one.
    drafts: HashMap<Id<ChannelMarker>, String>,
    _subscriptions: Vec<Subscription>,
}

impl ChatView {
    pub fn new(
        session: Entity<SessionModel>,
        profile: Entity<ProfilePopout>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let store = session.read(cx).messages.clone();
        let messages = cx.new(|cx| MessagesView::new(session.clone(), store.clone(), profile, cx));
        let composer = cx.new(|cx| {
            TextareaState::new(window, cx)
                .auto_grow(1, 12)
                .submit_on_enter(true)
                .placeholder("Message")
        });
        let subscriptions = vec![
            cx.observe_in(&session, window, |this, _, window, cx| {
                this.follow_selection(window, cx)
            }),
            cx.subscribe_in(
                &composer,
                window,
                |this, _, event: &InputEvent, window, cx| match event {
                    InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                    // For the character counter.
                    InputEvent::Change => cx.notify(),
                    _ => {}
                },
            ),
        ];
        let mut this = Self {
            session,
            store,
            channel: None,
            messages,
            composer,
            drafts: HashMap::new(),
            _subscriptions: subscriptions,
        };
        this.follow_selection(window, cx);
        this
    }

    /// Opens the channel picked in the sidebar.
    fn follow_selection(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.session.read(cx);
        if model.cache().is_none() {
            // Logged out: whatever comes next is a new session.
            self.drafts.clear();
            self.channel = None;
            self.composer
                .update(cx, |composer, cx| composer.set_value("", window, cx));
            self.messages.update(cx, |messages, cx| messages.reset(cx));
            return;
        }
        let open = open_channel(model);
        let content_intent = model.intents.message_content;
        let guild = model.selected_guild;
        self.messages.update(cx, |messages, cx| {
            messages.set_context(content_intent, guild, cx);
            messages.show(open.clone(), cx);
        });
        let open = open.filter(SidebarChannel::can_open);
        let channel = open.as_ref().map(|channel| channel.id);
        if channel == self.channel {
            return;
        }
        // Keep what was typed for when the person comes back.
        if let Some(previous) = self.channel {
            let draft = self.composer.read(cx).value().to_string();
            if draft.is_empty() {
                self.drafts.remove(&previous);
            } else {
                self.drafts.insert(previous, draft);
            }
        }
        let draft = channel
            .and_then(|channel| self.drafts.get(&channel))
            .cloned()
            .unwrap_or_default();
        let placeholder = match &open {
            Some(channel) => format!("Message #{}", channel.name),
            None => "Message".into(),
        };
        self.composer.update(cx, |composer, cx| {
            composer.set_value(draft, window, cx);
            composer.set_placeholder(placeholder, window, cx);
            if channel.is_some() {
                composer.focus(window, cx);
            }
        });
        self.channel = channel;
        cx.notify();
    }

    /// Whether the bot may post in the open channel.
    fn can_send(&self, cx: &App) -> bool {
        let model = self.session.read(cx);
        let (Some(channel), Some(cache), Status::Ready(user)) =
            (self.channel, model.cache(), &model.status)
        else {
            return false;
        };
        guilds::can_send(cache, channel, Id::new(user.id))
    }

    /// Sends what's in the message box.
    /// Adds an @mention of `user` to the end of the message box.
    pub fn insert_mention(
        &mut self,
        user: Id<UserMarker>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.channel.is_none() {
            return;
        }
        self.composer.update(cx, |composer, cx| {
            let value = composer.value();
            let space = if value.is_empty() || value.ends_with(char::is_whitespace) {
                ""
            } else {
                " "
            };
            composer.set_value(format!("{value}{space}<@{user}> "), window, cx);
            composer.focus(window, cx);
        });
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else { return };
        let text = self.composer.read(cx).value();
        let content = text.trim();
        if content.is_empty()
            || content.chars().count() > messages::MAX_LENGTH
            || !self.can_send(cx)
        {
            return;
        }
        let Status::Ready(user) = &self.session.read(cx).status else {
            return;
        };
        let author = Author {
            id: Id::new(user.id),
            name: user.name.clone(),
            avatar_url: user.avatar_url(80),
            bot: true,
        };
        let content = content.to_owned();
        self.store
            .update(cx, |store, cx| store.send(channel, content, author, cx));
        self.composer
            .update(cx, |composer, cx| composer.clean(window, cx));
        self.messages
            .update(cx, |messages, cx| messages.scroll_to_end(channel, cx));
    }

    fn render_composer(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let can_send = self.channel.is_some() && self.can_send(cx);
        let length = self.composer.read(cx).value().chars().count();
        // Like Discord, count down only near the limit.
        let remaining = messages::MAX_LENGTH as i64 - length as i64;
        let counter = (can_send && remaining < 200).then(|| {
            div()
                .absolute()
                .right_3()
                .bottom(px(4.))
                .text_size(px(12.))
                .text_color(if remaining < 0 {
                    c.danger
                } else {
                    c.text_muted
                })
                .child(remaining.to_string())
        });

        let field = if can_send {
            div()
                .flex_1()
                .min_w_0()
                .py(COMPOSER_TEXT_PADDING)
                .child(Textarea::new(&self.composer).appearance(false))
        } else {
            let text = if self.channel.is_some() {
                "You do not have permission to send messages in this channel."
            } else {
                "Message"
            };
            div()
                .flex_1()
                .min_w_0()
                .h(COMPOSER_HEIGHT - px(2.))
                .flex()
                .items_center()
                .text_color(c.text_muted)
                .child(text)
        };

        // Bottom edge and height line up with the user panel on the left.
        div().flex_none().px_4().pb(px(8.)).child(
            div()
                .relative()
                .min_h(COMPOSER_HEIGHT)
                .pr_3()
                .flex()
                .items_start()
                .rounded(px(10.))
                .bg(c.input)
                .border_1()
                .border_color(if remaining < 0 { c.danger } else { c.border })
                .child(
                    // Stays level with the first line as the box grows.
                    div()
                        .h(COMPOSER_HEIGHT - px(2.))
                        .w(px(52.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(
                            Icon::new(IconName::Plus)
                                .size(px(22.))
                                .text_color(c.text_muted),
                        ),
                )
                .child(field)
                .children(counter),
        )
    }
}

/// The message list. Its own view so that it can be cached: typing in the
/// message box then doesn't lay every message out again.
struct MessagesView {
    session: Entity<SessionModel>,
    store: Entity<MessageStore>,
    profile: Entity<ProfilePopout>,
    /// The server the channel is in, for opening profiles.
    guild: Option<Id<GuildMarker>>,
    channel: Option<SidebarChannel>,
    content_intent: bool,
    lists: HashMap<Id<ChannelMarker>, ChannelList>,
    tz: TimeZone,
    _subscription: Subscription,
}

impl MessagesView {
    fn new(
        session: Entity<SessionModel>,
        store: Entity<MessageStore>,
        profile: Entity<ProfilePopout>,
        cx: &mut Context<Self>,
    ) -> Self {
        let subscription = cx.subscribe(&store, |this, _, HistoryChanged(channel), cx| {
            this.sync(*channel, cx)
        });
        Self {
            session,
            store,
            profile,
            guild: None,
            channel: None,
            content_intent: true,
            lists: HashMap::new(),
            tz: TimeZone::system(),
            _subscription: subscription,
        }
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.lists.clear();
        self.channel = None;
        cx.notify();
    }

    /// Shows a channel, fetching its messages if it has any to show.
    fn show(&mut self, channel: Option<SidebarChannel>, cx: &mut Context<Self>) {
        if channel == self.channel {
            return;
        }
        let opened = channel
            .as_ref()
            .filter(|channel| channel.can_open())
            .map(|channel| channel.id);
        let was = self.channel.as_ref().map(|channel| channel.id);
        self.channel = channel;
        if let Some(id) = opened
            && was != Some(id)
        {
            self.store.update(cx, |store, cx| store.open(id, cx));
            self.sync(id, cx);
        }
        cx.notify();
    }

    fn set_context(
        &mut self,
        content_intent: bool,
        guild: Option<Id<GuildMarker>>,
        cx: &mut Context<Self>,
    ) {
        if self.content_intent != content_intent || self.guild != guild {
            self.content_intent = content_intent;
            self.guild = guild;
            cx.notify();
        }
    }

    fn scroll_to_end(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        if let Some(list) = self.lists.get(&channel) {
            list.scroller
                .update(cx, |scroller, cx| scroller.scroll_to_end(cx));
        }
    }

    /// Brings a channel's rows up to date with its history, keeping the
    /// message at the top of the view where it was.
    fn sync(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        let Some(history) = self.store.read(cx).history(channel) else {
            return;
        };
        if history.status != LoadStatus::Loaded {
            cx.notify();
            return;
        }
        let rows: Rc<[Row]> = build_rows(history, &self.tz).into();

        let Some(list) = self.lists.get_mut(&channel) else {
            let count = rows.len();
            let scroller = cx.new(|cx| {
                MessageScrollerState::new(count, cx).with_alignment(ListAlignment::Bottom)
            });
            cx.observe(&scroller, |_, _, cx| cx.notify()).detach();
            self.lists.insert(channel, ChannelList { rows, scroller });
            cx.notify();
            return;
        };

        let old = list.rows.clone();
        let prefix = old
            .iter()
            .zip(rows.iter())
            .take_while(|(a, b)| a == b)
            .count();
        let max_suffix = old.len().min(rows.len()) - prefix;
        let suffix = old
            .iter()
            .rev()
            .zip(rows.iter().rev())
            .take(max_suffix)
            .take_while(|(a, b)| a == b)
            .count();
        if prefix == old.len() && prefix == rows.len() {
            return;
        }

        list.scroller.update(cx, |scroller, cx| {
            let anchor = if scroller.is_following_tail() {
                None
            } else {
                let top = scroller.logical_scroll_top();
                old.get(top.item_ix)
                    .map(|row| (row.key(), top.offset_in_item))
            };
            scroller.splice(prefix..old.len() - suffix, rows.len() - prefix - suffix, cx);
            if let Some((key, offset_in_item)) = anchor
                && let Some(item_ix) = rows.iter().position(|row| row.key() == key)
            {
                scroller.scroll_to_offset(
                    ListOffset {
                        item_ix,
                        offset_in_item,
                    },
                    cx,
                );
            }
        });
        list.rows = rows;
        cx.notify();
    }

    fn render_body(&self, channel: Option<&SidebarChannel>, cx: &mut Context<Self>) -> AnyElement {
        let Some(channel) = channel else {
            return empty_state(
                "Welcome to BotCord",
                "Pick a server and a channel to start chatting.",
                cx,
            )
            .into_any_element();
        };
        if !channel.can_open() {
            let (title, text) = match channel.kind {
                ChannelType::GuildForum | ChannelType::GuildMedia => (
                    "Forums aren't supported yet",
                    "Posts in forum channels will show up in a later version.",
                ),
                _ => (
                    "Nothing to read here yet",
                    "This kind of channel will be supported in a later version.",
                ),
            };
            return empty_state(title, text, cx).into_any_element();
        }

        let store = self.store.read(cx);
        let history = store.history(channel.id);
        match history.map(|history| &history.status) {
            None | Some(LoadStatus::Loading) => {
                return empty_state("", "Loading messages…", cx).into_any_element();
            }
            Some(LoadStatus::Failed(error)) => {
                let id = channel.id;
                return empty_state("Couldn't load messages", error.clone(), cx)
                    .child(retry_button("retry-messages", cx).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.store.update(cx, |store, cx| store.open(id, cx));
                        },
                    )))
                    .into_any_element();
            }
            Some(LoadStatus::Loaded) => {}
        }
        let Some(list) = self.lists.get(&channel.id) else {
            return empty_state("", "Loading messages…", cx).into_any_element();
        };
        let history = history.expect("checked above");
        let top_notice = if history.loading_older {
            Some(notice("Loading older messages…", cx).into_any_element())
        } else if let Some(error) = &history.older_error {
            let id = channel.id;
            Some(
                notice(error.clone(), cx)
                    .child(retry_button("retry-older", cx).on_click(cx.listener(
                        move |this, _, _, cx| {
                            this.store.update(cx, |store, cx| store.load_older(id, cx));
                        },
                    )))
                    .into_any_element(),
            )
        } else {
            None
        };

        let rows = list.rows.clone();
        let store = self.store.clone();
        let channel_id = channel.id;
        let channel_name: SharedString = channel.name.clone().into();
        let context = RowContext {
            store: self.store.clone(),
            now: messages::now_micros(),
            tz: self.tz.clone(),
            content_intent: self.content_intent,
            profile: self.guild.map(|guild| (self.profile.clone(), guild)),
            session: self.session.clone(),
            guild: self.guild,
        };
        let c = cx.colors();

        div()
            .flex_1()
            .min_h_0()
            .relative()
            .child(
                MessageScroller::new(
                    ("messages", channel.id.get()),
                    list.scroller.clone(),
                    move |ix, _, cx| {
                        if ix < LOAD_OLDER_WITHIN_ROWS {
                            let history = store.read(cx).history(channel_id);
                            if history.is_some_and(|h| {
                                !h.reached_start && !h.loading_older && h.older_error.is_none()
                            }) {
                                let store = store.clone();
                                cx.defer(move |cx| {
                                    store.update(cx, |store, cx| store.load_older(channel_id, cx))
                                });
                            }
                        }
                        match &rows[ix] {
                            Row::Intro => intro(&channel_name, cx).into_any_element(),
                            Row::Day(day) => day_divider(*day, cx).into_any_element(),
                            Row::Message {
                                message,
                                group_start,
                                state,
                            } => message_row(message, *group_start, state, &context, cx)
                                .into_any_element(),
                        }
                    },
                )
                .size_full()
                // No gaps of its own between rows: the rows space themselves.
                .with_row_style(StyleRefinement::default().px(px(0.)).pb(px(0.)))
                .with_list_style(StyleRefinement::default().pt(px(0.)).pb(px(16.)))
                .scrollbar(true)
                .jump_button(false)
                .with_bottom_fade(c.chat),
            )
            .when(list.scroller.read(cx).is_scrolled_up(), |this| {
                let scroller = list.scroller.clone();
                this.child(jump_to_present(cx).on_click(move |_, _, cx| {
                    scroller.update(cx, |scroller, cx| scroller.scroll_to_end(cx));
                }))
            })
            .when_some(top_notice, |this, notice| {
                this.child(
                    div()
                        .absolute()
                        .top_2()
                        .left_0()
                        .right_0()
                        .flex()
                        .justify_center()
                        .child(notice),
                )
            })
            .into_any_element()
    }
}

impl Render for MessagesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let channel = self.channel.clone();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(self.render_body(channel.as_ref(), cx))
    }
}

impl Render for ChatView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let channel = open_channel(self.session.read(cx));

        let header = match &channel {
            Some(channel) => div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(
                    Icon::new(channel_icon(channel.kind))
                        .size(px(20.))
                        .text_color(c.text_muted),
                )
                .child(
                    div()
                        .flex_none()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(channel.name.clone()),
                )
                .when_some(
                    channel.topic.clone().filter(|topic| !topic.is_empty()),
                    |header, topic| {
                        header
                            .child(div().flex_none().w(px(1.)).h(px(20.)).bg(c.border))
                            .child(
                                div()
                                    .min_w_0()
                                    .truncate()
                                    .text_size(px(13.))
                                    .text_color(c.text_muted)
                                    .child(topic),
                            )
                    },
                ),
            None => div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    Icon::new(IconName::Hash)
                        .size(px(20.))
                        .text_color(c.text_muted),
                )
                .child(div().text_color(c.text_muted).child("No channel selected")),
        };

        let body = self
            .messages
            .clone()
            .cached(StyleRefinement::default().flex_1().min_h_0().w_full());

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(c.chat)
            .border_t_1()
            .border_color(c.border)
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px_4()
                    .border_b_1()
                    .border_color(c.border)
                    .child(header),
            )
            .when(
                channel.is_some() && !self.session.read(cx).intents.message_content,
                |this| this.child(content_intent_notice(cx)),
            )
            .child(body)
            .child(self.render_composer(cx))
    }
}

/// The rows for a history: day dividers between days, and each message
/// marked as starting a group or continuing the one above.
fn build_rows(history: &History, tz: &TimeZone) -> Vec<Row> {
    let mut rows = Vec::with_capacity(history.messages.len() + 8);
    if history.reached_start {
        rows.push(Row::Intro);
    }
    let mut previous: Option<&ChatMessage> = None;
    for message in &history.messages {
        let day = messages::local_day(message.timestamp, tz);
        let new_day =
            previous.is_none_or(|previous| messages::local_day(previous.timestamp, tz) != day);
        if new_day {
            rows.push(Row::Day(day));
        }
        let group_start =
            previous.is_none_or(|previous| !messages::continues_group(previous, message, tz));
        rows.push(Row::Message {
            message: Rc::new(message.clone()),
            group_start,
            state: SendState::Sent,
        });
        previous = Some(message);
    }
    for pending in &history.pending {
        let message = &pending.message;
        let day = messages::local_day(message.timestamp, tz);
        if previous.is_none_or(|previous| messages::local_day(previous.timestamp, tz) != day) {
            rows.push(Row::Day(day));
        }
        let group_start =
            previous.is_none_or(|previous| !messages::continues_group(previous, message, tz));
        let state = match &pending.error {
            Some(error) => SendState::Failed(error.clone()),
            None => SendState::Sending,
        };
        rows.push(Row::Message {
            message: Rc::new(message.clone()),
            group_start,
            state,
        });
        previous = Some(message);
    }
    rows
}

fn open_channel(model: &SessionModel) -> Option<SidebarChannel> {
    let Status::Ready(user) = &model.status else {
        return None;
    };
    let cache = model.cache()?;
    let id = model.selected_channel()?;
    guilds::sidebar(cache, model.selected_guild?, Id::new(user.id))
        .into_iter()
        .flat_map(|group| group.channels)
        .find(|channel| channel.id == id)
}

fn intro(channel_name: &SharedString, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .px_4()
        .pt_4()
        .pb_2()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .size(px(68.))
                .rounded_full()
                .bg(c.selected)
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(IconName::Hash).size(px(40.)).text_color(c.text)),
        )
        .child(
            div()
                .text_size(px(32.))
                .font_weight(FontWeight::BOLD)
                .child(format!("Welcome to #{channel_name}!")),
        )
        .child(
            div()
                .text_color(c.text_muted)
                .child(format!("This is the start of the #{channel_name} channel.")),
        )
}

fn day_divider(day: Date, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let line = || div().flex_1().h(px(1.)).bg(c.border);
    div()
        .mx_4()
        .mt_6()
        .mb_2()
        .flex()
        .items_center()
        .gap_2()
        .child(line())
        .child(
            div()
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(c.text_muted)
                .child(messages::format_day(day)),
        )
        .child(line())
}

/// What every message row needs to know besides its message.
struct RowContext {
    store: Entity<MessageStore>,
    now: i64,
    tz: TimeZone,
    /// Whether the bot can read what messages say.
    content_intent: bool,
    /// Where clicking an author opens their profile.
    profile: Option<(Entity<ProfilePopout>, Id<GuildMarker>)>,
    /// For names in mentions, and opening mentioned channels.
    session: Entity<SessionModel>,
    guild: Option<Id<GuildMarker>>,
}

fn message_row(
    message: &ChatMessage,
    group_start: bool,
    state: &SendState,
    context: &RowContext,
    cx: &App,
) -> impl IntoElement {
    let RowContext {
        store,
        now,
        tz,
        content_intent,
        profile,
        ..
    } = context;
    let (now, content_intent) = (*now, *content_intent);
    let c = cx.colors();
    let id = message.id.get();
    let row = div()
        .id(("message", id))
        .group("message")
        .relative()
        .pl(GUTTER)
        .pr_12()
        .py(px(2.))
        .hover(|this| this.bg(c.message_hover));

    if let Body::System(text) = &message.body {
        return div().pt_2().child(
            row.flex()
                .items_center()
                .gap_1()
                .child(
                    div()
                        .absolute()
                        .left_0()
                        .w(GUTTER)
                        .flex()
                        .justify_center()
                        .child(
                            Icon::new(IconName::ArrowRight)
                                .size(px(16.))
                                .text_color(c.success),
                        ),
                )
                .child(
                    div()
                        .font_weight(FontWeight::MEDIUM)
                        .child(message.author.name.clone()),
                )
                .child(div().text_color(c.text_muted).child(text.clone()))
                .child(timestamp(
                    messages::format_timestamp(message.timestamp, now, tz),
                    cx,
                )),
        );
    }

    let nothing_to_show = matches!(&message.body, Body::Text(text) if text.is_empty())
        && message.attachments.is_empty()
        && message.embeds == 0
        && message.stickers.is_empty();
    let content = div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .when(!nothing_to_show, |this| {
            this.children(message_text(message, context, cx))
        })
        .when(nothing_to_show, |this| {
            let text = if content_intent {
                "No text to show"
            } else {
                "Content hidden: the bot doesn't have the Message Content intent"
            };
            let edited = if message.edited { " (edited)" } else { "" };
            this.child(placeholder(format!("{text}{edited}"), cx))
        })
        .children(
            message
                .attachments
                .iter()
                .enumerate()
                .map(|(ix, attachment)| {
                    div()
                        .flex()
                        .items_center()
                        .gap_2()
                        .max_w(px(420.))
                        .px_3()
                        .py_2()
                        .rounded(px(8.))
                        .border_1()
                        .border_color(c.border)
                        .bg(c.sidebar)
                        .child(
                            Icon::new(IconName::File)
                                .size(px(20.))
                                .text_color(c.text_muted),
                        )
                        .child(
                            div().min_w_0().child(
                                RichText::new(SharedString::from(format!("attachment-{id}-{ix}")))
                                    .link(&attachment.name, attachment.url.clone()),
                            ),
                        )
                }),
        )
        .when(message.embeds > 0, |this| {
            let text = if message.embeds == 1 {
                "1 embed".to_owned()
            } else {
                format!("{} embeds", message.embeds)
            };
            this.child(placeholder(
                format!("{text} (BotCord can't show embeds yet)"),
                cx,
            ))
        })
        .children(
            message
                .stickers
                .iter()
                .map(|name| placeholder(format!("Sticker: {name}"), cx)),
        );
    let content = match state {
        SendState::Sent => content,
        SendState::Sending => content.opacity(0.5),
        SendState::Failed(error) => content.text_color(c.danger).child(send_failed(
            message,
            error.clone(),
            store.clone(),
            cx,
        )),
    };

    if !group_start {
        return div().child(
            row.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(4.))
                    .w(GUTTER)
                    .flex()
                    .justify_center()
                    .text_size(px(11.))
                    .text_color(c.text_muted)
                    // Opacity, not colour: text colour is fixed when the text
                    // is laid out, before group hover is known.
                    .opacity(0.)
                    .group_hover("message", |this| this.opacity(1.))
                    .child(messages::format_time(message.timestamp, tz)),
            )
            .child(content),
        );
    }

    let author = &message.author;
    // Clicking someone's picture or name opens their profile beside it.
    let open_profile = |element: Stateful<Div>| {
        let Some((popout, guild)) = profile.clone() else {
            return element;
        };
        let user = author.id;
        element.cursor_pointer().on_click(move |event, window, cx| {
            let at = point(event.position().x + px(16.), event.position().y - px(20.));
            popout.update(cx, |popout, cx| {
                popout.open(guild, user, at, Side::Right, window, cx)
            });
        })
    };
    div().pt_4().child(
        row.child(
            open_profile(
                div()
                    .id(("author-avatar", id))
                    .absolute()
                    .left_4()
                    .top(px(4.)),
            )
            .child(Avatar::new(
                author.avatar_url.clone(),
                author.name.clone(),
                author.id.get(),
            )),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(
                    open_profile(div().id(("author-name", id)))
                        .font_weight(FontWeight::MEDIUM)
                        .child(author.name.clone()),
                )
                .when(author.bot, |this| this.child(app_badge(cx)))
                .child(timestamp(
                    messages::format_timestamp(message.timestamp, now, tz),
                    cx,
                )),
        )
        .child(content),
    )
}

/// The message text with its links, or nothing for a message that is only
/// attachments.
fn message_text(message: &ChatMessage, context: &RowContext, cx: &App) -> Option<RichText> {
    let Body::Text(text) = &message.body else {
        return None;
    };
    if text.is_empty() && !message.edited {
        return None;
    }
    let c = cx.colors();
    let cache = context.session.read(cx).cache().cloned();
    let cache = cache.as_deref();
    // Mentions look like Discord's: a tint of the accent, filled in on hover.
    let pill = HighlightStyle {
        color: Some(rgb(0xc9cdfb).into()),
        background_color: Some(c.accent.opacity(0.3)),
        ..Default::default()
    };
    let pill_hover = HighlightStyle {
        color: Some(gpui_kit::white()),
        background_color: Some(c.accent),
        ..Default::default()
    };
    let mut rich = RichText::new(SharedString::from(format!("text-{}", message.id)));
    for segment in messages::segments(text) {
        rich = match segment {
            Segment::Text(text) => rich.text(text),
            Segment::Link(url) => rich.link(url, url.to_owned()),
            Segment::User(user) => {
                let name = user_name(user, message, context.guild, cache);
                match context.profile.clone() {
                    Some((popout, guild)) => rich.action(
                        &format!("@{name}"),
                        pill,
                        pill_hover,
                        Rc::new(move |event, window, cx| {
                            let at =
                                point(event.position().x + px(16.), event.position().y - px(20.));
                            popout.update(cx, |popout, cx| {
                                popout.open(guild, user, at, Side::Right, window, cx)
                            });
                        }),
                    ),
                    None => rich.span(&format!("@{name}"), pill),
                }
            }
            Segment::Role(role) => match cache.and_then(|cache| cache.role(role)) {
                Some(role) => {
                    let name = format!("@{}", role.name);
                    match role.colors.primary_color {
                        0 => rich.span(&name, pill),
                        color => {
                            let color: Hsla = rgb(color).into();
                            rich.span(
                                &name,
                                HighlightStyle {
                                    color: Some(color),
                                    background_color: Some(color.opacity(0.1)),
                                    ..Default::default()
                                },
                            )
                        }
                    }
                }
                None => rich.span("@deleted-role", pill),
            },
            Segment::Channel(channel) => {
                let found = cache
                    .and_then(|cache| cache.channel(channel))
                    .map(|channel| (channel.name.clone().unwrap_or_default(), channel.guild_id));
                match found {
                    Some((name, guild)) => {
                        let session = context.session.clone();
                        rich.action(
                            &format!("#{name}"),
                            pill,
                            pill_hover,
                            Rc::new(move |_, _, cx| {
                                session.update(cx, |session, cx| {
                                    if let Some(guild) = guild {
                                        session.select_guild(guild, cx);
                                    }
                                    session.select_channel(channel, cx);
                                })
                            }),
                        )
                    }
                    None => rich.span("#unknown", pill),
                }
            }
            Segment::Everyone(text) => rich.span(text, pill),
            // GPUI can't put a picture in the middle of a line, so the name stands in.
            Segment::Emoji { name, .. } => rich.text(&format!(":{name}:")),
            Segment::Timestamp { seconds, style } => rich.span(
                &messages::format_mention_timestamp(seconds, style, context.now, &context.tz),
                HighlightStyle {
                    background_color: Some(c.hover),
                    ..Default::default()
                },
            ),
            Segment::Command(name) => rich.span(&format!("/{name}"), pill),
        };
    }
    if message.edited {
        rich = rich.span(
            " (edited)",
            HighlightStyle {
                color: Some(c.text_muted),
                ..Default::default()
            },
        );
    }
    Some(rich)
}

/// What a mentioned user is called where the message is: their nickname,
/// their display name, or what Discord sent with the message.
fn user_name(
    user: Id<UserMarker>,
    message: &ChatMessage,
    guild: Option<Id<GuildMarker>>,
    cache: Option<&Cache>,
) -> String {
    let nick = guild
        .zip(cache)
        .and_then(|(guild, cache)| cache.member(guild, user)?.nick().map(str::to_owned));
    let cached = || {
        let user = cache?.user(user)?;
        Some(
            user.global_name
                .clone()
                .unwrap_or_else(|| user.name.clone()),
        )
    };
    let sent = || {
        message
            .mentions
            .iter()
            .find(|(id, _)| *id == user)
            .map(|(_, name)| name.clone())
    };
    nick.or_else(cached)
        .or_else(sent)
        .unwrap_or_else(|| "unknown-user".to_owned())
}

/// Explains why messages look empty when the bot can't read them.
fn content_intent_notice(cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .flex_none()
        .mx_4()
        .mt_2()
        .px_3()
        .py_2()
        .flex()
        .items_start()
        .gap_2()
        .rounded(px(8.))
        .bg(c.card)
        .border_1()
        .border_color(c.border)
        .text_size(px(13.))
        .text_color(c.text_muted)
        .child(div().mt(px(1.)).child(Icon::new(IconName::Info).size(px(16.)).text_color(c.text_muted)))
        .child(
            div().flex_1().min_w_0().child(
                RichText::new("content-intent-notice")
                    .text("The Message Content intent is off, so only messages that mention the bot show their text. Turn it on for your bot in the ")
                    .link("Discord Developer Portal", DEVELOPER_PORTAL)
                    .text(", then log in again."),
            ),
        )
}

/// "Couldn't send: … Retry · Delete" under a message that failed.
fn send_failed(
    message: &ChatMessage,
    error: SharedString,
    store: Entity<MessageStore>,
    cx: &App,
) -> impl IntoElement {
    let c = cx.colors();
    let (channel, nonce) = (message.channel_id, message.id.get());
    let action = |id: &'static str, label: &'static str| {
        div()
            .id((id, nonce))
            .text_color(c.link)
            .cursor_pointer()
            .hover(|this| this.underline())
            .child(label)
    };
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_1()
        .text_size(px(12.))
        .text_color(c.text_muted)
        .child(format!("Couldn't send: {error}"))
        .child(action("retry-send", "Retry").on_click({
            let store = store.clone();
            move |_, _, cx| store.update(cx, |store, cx| store.retry(channel, nonce, cx))
        }))
        .child("·")
        .child(action("discard-send", "Delete").on_click(move |_, _, cx| {
            store.update(cx, |store, cx| store.discard(channel, nonce, cx))
        }))
}

fn timestamp(text: String, cx: &App) -> impl IntoElement {
    div()
        .text_size(px(12.))
        .text_color(cx.colors().text_muted)
        .child(text)
}

fn app_badge(cx: &App) -> impl IntoElement {
    div()
        .px(px(4.))
        .rounded(px(4.))
        .bg(cx.colors().accent)
        .text_size(px(10.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(white())
        .child("APP")
}

fn placeholder(text: String, cx: &App) -> impl IntoElement {
    div()
        .text_size(px(13.))
        .italic()
        .text_color(cx.colors().text_muted)
        .child(text)
}

/// The bar along the bottom while reading older messages.
fn jump_to_present(cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id("jump-to-present")
        .absolute()
        .bottom_0()
        .left_4()
        .right_4()
        .h(px(32.))
        .px_3()
        .flex()
        .items_center()
        .justify_between()
        .rounded_t(px(8.))
        .bg(c.card)
        .border_1()
        .border_b_0()
        .border_color(c.border)
        .text_size(px(13.))
        .cursor_pointer()
        .child(
            div()
                .text_color(c.text_muted)
                .child("You're viewing older messages"),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_1()
                .font_weight(FontWeight::SEMIBOLD)
                .child("Jump to present")
                .child(Icon::new(IconName::ArrowDown).size(px(14.))),
        )
}

fn notice(text: impl Into<SharedString>, cx: &App) -> Div {
    let c = cx.colors();
    div()
        .flex()
        .items_center()
        .gap_2()
        .px_3()
        .py_1()
        .rounded_full()
        .bg(c.card)
        .border_1()
        .border_color(c.border)
        .text_size(px(13.))
        .text_color(c.text_muted)
        .child(text.into())
}

fn retry_button(id: &'static str, cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id(id)
        .px_3()
        .py_1()
        .rounded(px(6.))
        .bg(c.accent)
        .text_color(white())
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .child("Retry")
}

fn empty_state(title: impl Into<SharedString>, text: impl Into<SharedString>, cx: &App) -> Div {
    let c = cx.colors();
    let title = title.into();
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .when(!title.is_empty(), |this| {
            this.child(
                div()
                    .text_size(px(20.))
                    .font_weight(FontWeight::BOLD)
                    .child(title),
            )
        })
        .child(div().text_color(c.text_muted).child(text.into()))
}
