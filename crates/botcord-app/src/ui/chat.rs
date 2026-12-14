//! The message area in the middle: channel header, messages and composer.

use std::{collections::HashMap, rc::Rc};

use botcord_core::{
    guilds::{self, SidebarChannel},
    messages::{self, Body, ChatMessage, Segment},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::{civil::Date, tz::TimeZone};
use twilight_model::{
    channel::ChannelType,
    id::{
        Id,
        marker::{ChannelMarker, MessageMarker},
    },
};

use super::{channel_sidebar::channel_icon, rich_text::RichText};
use crate::{
    messages::{History, HistoryChanged, LoadStatus, MessageStore},
    session::{SessionModel, Status},
    theme::ActiveColors,
};

/// Space between the left edge and the message text, which the avatar sits in.
const GUTTER: Pixels = px(72.);
/// How close to the top the list has to be before older messages load.
const LOAD_OLDER_WITHIN_ROWS: usize = 5;

/// One line of the message list.
#[derive(Clone, PartialEq)]
enum Row {
    /// "Welcome to #channel!", above the first message.
    Intro,
    Day(Date),
    Message { message: Rc<ChatMessage>, group_start: bool },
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
    channel: Option<Id<ChannelMarker>>,
    lists: HashMap<Id<ChannelMarker>, ChannelList>,
    tz: TimeZone,
    _subscriptions: Vec<Subscription>,
}

impl ChatView {
    pub fn new(session: Entity<SessionModel>, cx: &mut Context<Self>) -> Self {
        let store = session.read(cx).messages.clone();
        let subscriptions = vec![
            cx.observe(&session, |this, _, cx| this.follow_selection(cx)),
            cx.subscribe(&store, |this, _, HistoryChanged(channel), cx| this.sync(*channel, cx)),
        ];
        let mut this = Self {
            session,
            store,
            channel: None,
            lists: HashMap::new(),
            tz: TimeZone::system(),
            _subscriptions: subscriptions,
        };
        this.follow_selection(cx);
        this
    }

    /// Opens the channel picked in the sidebar.
    fn follow_selection(&mut self, cx: &mut Context<Self>) {
        let model = self.session.read(cx);
        if model.cache().is_none() {
            // Logged out: whatever comes next is a new session.
            self.lists.clear();
            self.channel = None;
            return;
        }
        let channel = open_channel(model).filter(SidebarChannel::can_open).map(|channel| channel.id);
        if channel == self.channel {
            return;
        }
        self.channel = channel;
        if let Some(channel) = channel {
            self.store.update(cx, |store, cx| store.open(channel, cx));
            self.sync(channel, cx);
        }
        cx.notify();
    }

    /// Brings a channel's rows up to date with its history, keeping the
    /// message at the top of the view where it was.
    fn sync(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        let Some(history) = self.store.read(cx).history(channel) else { return };
        if history.status != LoadStatus::Loaded {
            cx.notify();
            return;
        }
        let rows: Rc<[Row]> = build_rows(history, &self.tz).into();

        let Some(list) = self.lists.get_mut(&channel) else {
            let count = rows.len();
            let scroller = cx.new(|cx| MessageScrollerState::new(count, cx).with_alignment(ListAlignment::Bottom));
            cx.observe(&scroller, |_, _, cx| cx.notify()).detach();
            self.lists.insert(channel, ChannelList { rows, scroller });
            cx.notify();
            return;
        };

        let old = list.rows.clone();
        let prefix = old.iter().zip(rows.iter()).take_while(|(a, b)| a == b).count();
        let max_suffix = old.len().min(rows.len()) - prefix;
        let suffix =
            old.iter().rev().zip(rows.iter().rev()).take(max_suffix).take_while(|(a, b)| a == b).count();
        if prefix == old.len() && prefix == rows.len() {
            return;
        }

        list.scroller.update(cx, |scroller, cx| {
            let anchor = if scroller.is_following_tail() {
                None
            } else {
                let top = scroller.logical_scroll_top();
                old.get(top.item_ix).map(|row| (row.key(), top.offset_in_item))
            };
            scroller.splice(prefix..old.len() - suffix, rows.len() - prefix - suffix, cx);
            if let Some((key, offset_in_item)) = anchor
                && let Some(item_ix) = rows.iter().position(|row| row.key() == key)
            {
                scroller.scroll_to_offset(ListOffset { item_ix, offset_in_item }, cx);
            }
        });
        list.rows = rows;
        cx.notify();
    }

    fn render_body(&self, channel: Option<&SidebarChannel>, cx: &mut Context<Self>) -> AnyElement {
        let Some(channel) = channel else {
            return empty_state("Welcome to BotCord", "Pick a server and a channel to start chatting.", cx)
                .into_any_element();
        };
        if !channel.can_open() {
            let (title, text) = match channel.kind {
                ChannelType::GuildForum | ChannelType::GuildMedia => {
                    ("Forums aren't supported yet", "Posts in forum channels will show up in a later version.")
                }
                _ => ("Nothing to read here yet", "This kind of channel will be supported in a later version."),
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
                    .child(retry_button("retry-messages", cx).on_click(cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |store, cx| store.open(id, cx));
                    })))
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
                    .child(retry_button("retry-older", cx).on_click(cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |store, cx| store.load_older(id, cx));
                    })))
                    .into_any_element(),
            )
        } else {
            None
        };

        let rows = list.rows.clone();
        let store = self.store.clone();
        let tz = self.tz.clone();
        let channel_id = channel.id;
        let channel_name: SharedString = channel.name.clone().into();
        let now = messages::now_micros();
        let c = cx.colors();

        div()
            .flex_1()
            .min_h_0()
            .relative()
            .child(
                MessageScroller::new(("messages", channel.id.get()), list.scroller.clone(), move |ix, _, cx| {
                    if ix < LOAD_OLDER_WITHIN_ROWS {
                        let history = store.read(cx).history(channel_id);
                        if history.is_some_and(|h| !h.reached_start && !h.loading_older && h.older_error.is_none()) {
                            let store = store.clone();
                            cx.defer(move |cx| store.update(cx, |store, cx| store.load_older(channel_id, cx)));
                        }
                    }
                    match &rows[ix] {
                        Row::Intro => intro(&channel_name, cx).into_any_element(),
                        Row::Day(day) => day_divider(*day, cx).into_any_element(),
                        Row::Message { message, group_start } => {
                            message_row(message, *group_start, now, &tz, cx).into_any_element()
                        }
                    }
                })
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
                this.child(div().absolute().top_2().left_0().right_0().flex().justify_center().child(notice))
            })
            .into_any_element()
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
                .child(Icon::new(channel_icon(channel.kind)).size(px(20.)).text_color(c.text_muted))
                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(channel.name.clone()))
                .when_some(channel.topic.clone().filter(|topic| !topic.is_empty()), |header, topic| {
                    header
                        .child(div().flex_none().w(px(1.)).h(px(20.)).bg(c.border))
                        .child(div().min_w_0().truncate().text_size(px(13.)).text_color(c.text_muted).child(topic))
                }),
            None => div()
                .flex()
                .items_center()
                .gap_2()
                .child(Icon::new(IconName::Hash).size(px(20.)).text_color(c.text_muted))
                .child(div().text_color(c.text_muted).child("No channel selected")),
        };

        let body = self.render_body(channel.as_ref(), cx);

        let placeholder = match &channel {
            Some(channel) => format!("Message #{}", channel.name),
            None => "Message".into(),
        };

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
            .child(body)
            .child(
                div().flex_none().px_4().pb_4().child(
                    div()
                        .h(px(48.))
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_3()
                        .rounded(px(10.))
                        .bg(c.input)
                        .text_color(c.text_muted)
                        .child(
                            div()
                                .size(px(28.))
                                .rounded_full()
                                .bg(c.selected)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Icon::new(IconName::Plus).size(px(14.)).text_color(c.text)),
                        )
                        .child(placeholder),
                ),
            )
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
        let new_day = previous.is_none_or(|previous| messages::local_day(previous.timestamp, tz) != day);
        if new_day {
            rows.push(Row::Day(day));
        }
        let group_start = previous.is_none_or(|previous| !messages::continues_group(previous, message, tz));
        rows.push(Row::Message { message: Rc::new(message.clone()), group_start });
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
        .child(div().text_color(c.text_muted).child(format!("This is the start of the #{channel_name} channel.")))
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

fn message_row(message: &ChatMessage, group_start: bool, now: i64, tz: &TimeZone, cx: &App) -> impl IntoElement {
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
                        .child(Icon::new(IconName::ArrowRight).size(px(16.)).text_color(c.success)),
                )
                .child(div().font_weight(FontWeight::MEDIUM).child(message.author.name.clone()))
                .child(div().text_color(c.text_muted).child(text.clone()))
                .child(timestamp(messages::format_timestamp(message.timestamp, now, tz), cx)),
        );
    }

    let content = div().flex().flex_col().gap_1().min_w_0().children(message_text(message, cx)).children(
        message.attachments.iter().enumerate().map(|(ix, attachment)| {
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
                .child(Icon::new(IconName::File).size(px(20.)).text_color(c.text_muted))
                .child(
                    div().min_w_0().child(
                        RichText::new(SharedString::from(format!("attachment-{id}-{ix}")))
                            .link(&attachment.name, attachment.url.clone()),
                    ),
                )
        }),
    )
    .when(message.embeds > 0, |this| {
        let text = if message.embeds == 1 { "1 embed".to_owned() } else { format!("{} embeds", message.embeds) };
        this.child(placeholder(format!("{text} (BotCord can't show embeds yet)"), cx))
    })
    .children(message.stickers.iter().map(|name| placeholder(format!("Sticker: {name}"), cx)));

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
    div().pt_4().child(
        row.child(
            div()
                .absolute()
                .left_4()
                .top(px(4.))
                .size(px(40.))
                .rounded_full()
                .bg(avatar_color(author.id.get()))
                .flex()
                .items_center()
                .justify_center()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(white())
                .child(initial(&author.name)),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().font_weight(FontWeight::MEDIUM).child(author.name.clone()))
                .when(author.bot, |this| this.child(app_badge(cx)))
                .child(timestamp(messages::format_timestamp(message.timestamp, now, tz), cx)),
        )
        .child(content),
    )
}

/// The message text with its links, or nothing for a message that is only
/// attachments.
fn message_text(message: &ChatMessage, cx: &App) -> Option<RichText> {
    let Body::Text(text) = &message.body else { return None };
    if text.is_empty() && !message.edited {
        return None;
    }
    let mut rich = RichText::new(SharedString::from(format!("text-{}", message.id)));
    for segment in messages::segments(text) {
        rich = match segment {
            Segment::Text(text) => rich.text(text),
            Segment::Link(url) => rich.link(url, url.to_owned()),
        };
    }
    if message.edited {
        rich = rich.span(" (edited)", HighlightStyle { color: Some(cx.colors().text_muted), ..Default::default() });
    }
    Some(rich)
}

fn timestamp(text: String, cx: &App) -> impl IntoElement {
    div().text_size(px(12.)).text_color(cx.colors().text_muted).child(text)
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
    div().text_size(px(13.)).italic().text_color(cx.colors().text_muted).child(text)
}

/// Stands in for an avatar until images load.
fn initial(name: &str) -> String {
    name.chars().next().map(|c| c.to_uppercase().collect()).unwrap_or_default()
}

fn avatar_color(user: u64) -> Hsla {
    const COLORS: [u32; 6] = [0x5865f2, 0x757e8a, 0x3ba55c, 0xfaa61a, 0xed4245, 0xeb459f];
    rgb(COLORS[((user >> 22) % 6) as usize]).into()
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
        .child(div().text_color(c.text_muted).child("You're viewing older messages"))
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
            this.child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).child(title))
        })
        .child(div().text_color(c.text_muted).child(text.into()))
}
