//! The message area in the middle: channel header, messages and composer.

use std::{
    cell::{Cell, RefCell},
    collections::{HashMap, HashSet},
    path::PathBuf,
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use botcord_core::{
    typing::{self, RESEND_AFTER},
    threads,
    guilds::{self, SidebarChannel},
    members,
    embeds, emoji, message_actions,
    messages::{self, Author, Body, ChatMessage, Forward, ReactionEmoji, ReplyPreview, Segment, Sticker, SystemPiece, ThreadLink, UsedCommand},
    session::{self, Cache, MAX_UPLOADS, ReplyTo},
    suggest::{self, Suggestion},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{ActiveTheme as _, Icon, Sizable as _};
use gpui_kit::component::input::{Editor, EditorState, Enter, Escape, IndentInline, Input, InputEvent, InputState, MoveDown, MoveUp, Paste, Textarea, TextareaState};
use gpui_kit::component::message_scroller::{MessageScroller, MessageScrollerState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use jiff::{civil::Date, tz::TimeZone};
use twilight_model::{
    channel::ChannelType,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker, TagMarker, UserMarker},
    },
};

use super::{
    DEVELOPER_PORTAL,
    avatar::Avatar,
    channel_sidebar::channel_icon,
    attachments::{self, Players},
    stickers::{self, Stickers},
    context_menu::{self, MenuItem},
    delete_modal::DeleteModal,
    menus::UserMenu,
    emoji_picker::{self, EmojiPicker, PickerEvent, Tab},
    image_viewer::ImageViewer,
    profile::{self, ProfilePopout, Side},
    markdown,
    rich_text::RichText,
    tooltip::{Tooltip, TooltipExt as _},
    uploads::{self, Attached, Read},
};
use crate::{
    assets,
    messages::{History, HistoryChanged, LoadStatus, MessageStore, Outgoing},
    session::{MembersChanged, NewThread, SessionModel, Status},
    settings::{AppSettings, Column},
    theme::ActiveColors,
};

/// The most emoji suggested for a `:name` being typed.
const SUGGESTIONS: usize = 10;
/// Space between the left edge and the message text, which the avatar sits in.
const GUTTER: f32 = 72.;
/// The message box's height with one line in it: the user panel's.
const COMPOSER_HEIGHT: f32 = 56.;
/// Puts one line of text in the middle of the box, on top of the
/// textarea's own padding.
const COMPOSER_TEXT_PADDING: f32 = 9.;
/// Pulls the box's text left under the + column's edge, to line up with
/// the text of messages above.
const COMPOSER_TEXT_SHIFT: f32 = -11.;
/// How close to the top the list has to be before older messages load.
const LOAD_OLDER_WITHIN_ROWS: usize = 5;
/// The line above a reply that shows what it answers.
const REPLY_HEIGHT: f32 = 22.;
/// Where the middle of an author's picture is, from the row's left edge.
const AVATAR_CENTER: f32 = 36.;

/// What a message's buttons ask of the chat around the list.
enum MessageAction {
    Reply(Rc<ChatMessage>),
    Delete(Rc<ChatMessage>),
    /// Delete the message and every loaded one after it.
    DeleteFrom(Rc<ChatMessage>),
    /// Open the emoji picker at `at` to react to the message.
    React(Rc<ChatMessage>, Point<Pixels>),
    /// Editing finished, so the message box can have the keyboard back.
    EditEnded,
    /// Start a thread on the message.
    CreateThread(Rc<ChatMessage>),
    /// Show the channel's threads, from "started a thread".
    ShowThreads,
    /// Show the channel's pins, from "pinned a message".
    ShowPins,
    /// The list was scrolled away from the newest messages, or back.
    ScrolledUp(bool),
}

/// Where a chat is: the main one, or the thread beside it.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Pane {
    Main,
    Side,
}

/// A message being answered from the message box.
struct Replying {
    message: Rc<ChatMessage>,
    /// Whether its author gets pinged.
    ping: bool,
}

/// A message being edited in place.
struct Editing {
    channel: Id<ChannelMarker>,
    id: Id<MessageMarker>,
    input: Entity<TextareaState>,
    _subscription: Subscription,
}

/// One line of the message list.
#[derive(Clone, PartialEq)]
enum Row {
    /// "Welcome to #channel!", above the first message.
    Intro,
    /// `new` when the first unread message is also the first of the day.
    Day { day: Date, new: bool },
    /// "NEW" above the first message that arrived since the channel was last read.
    New,
    Message { message: Rc<ChatMessage>, group_start: bool, state: SendState },
}

/// Whether Discord has a message yet.
#[derive(Clone, PartialEq)]
enum SendState {
    Sent,
    Sending,
    Failed(SharedString),
    /// Drawn in the message builder: nothing on it can be used.
    Preview,
}

/// What identifies a row across updates, so the list can stay where it was.
#[derive(Clone, Copy, PartialEq)]
enum RowKey {
    Intro,
    Day(Date),
    New,
    Message(Id<MessageMarker>),
}

impl Row {
    fn key(&self) -> RowKey {
        match self {
            Row::Intro => RowKey::Intro,
            Row::Day { day, .. } => RowKey::Day(*day),
            Row::New => RowKey::New,
            Row::Message { message, .. } => RowKey::Message(message.id),
        }
    }
}

/// Fills a text box with the cursor after the text, where `set_value`
/// leaves it at the start.
/// How tall the message box's text is, wrapped lines included. The editor's
/// own content height is never less than the editor is, so it can't shrink
/// the box back down; the rows' places can.
fn composer_text_height(state: &EditorState) -> Pixels {
    let rows = state.value().split('\n').count();
    match (state.row_bounds(0), state.row_bounds(rows.saturating_sub(1))) {
        (Some(first), Some(last)) => last.bottom() - first.top(),
        // Scrolled past the first or last row: as tall as it may get.
        _ => px(state.content_height_f64() as f32),
    }
}

/// How tall the message box's editor should be to show its text, up to 12
/// lines, when it was last laid out `shown` tall.
fn composer_fit(state: &EditorState, shown: Pixels, line: Pixels) -> Pixels {
    // What the editor keeps around the text.
    let around = state.text_bounds().map_or(px(0.), |bounds| (shown - bounds.size.height).max(px(0.)));
    composer_text_height(state).max(line).min(line * 12.) + around
}

fn set_value_at_end(input: &mut EditorState, text: impl Into<SharedString>, window: &mut Window, cx: &mut Context<EditorState>) {
    input.set_value(text.into(), window, cx);
    let end = input.value().len();
    input.set_selections(vec![(end..end, false)], cx);
}

fn set_textarea_at_end(input: &mut TextareaState, text: impl Into<SharedString>, window: &mut Window, cx: &mut Context<TextareaState>) {
    input.set_value(text.into(), window, cx);
    let end = input.value().len();
    input.set_selections(vec![(end..end, false)], cx);
}

/// The rows shown for one channel and where the list is scrolled to.
struct ChannelList {
    rows: Rc<[Row]>,
    scroller: Entity<MessageScrollerState>,
}

pub struct ChatView {
    pane: Pane,
    session: Entity<SessionModel>,
    store: Entity<MessageStore>,
    /// The open channel, if messages can be read and sent in it.
    channel: Option<Id<ChannelMarker>>,
    messages: Entity<MessagesView>,
    composer: Entity<EditorState>,
    /// What was typed in channels other than the open one.
    drafts: HashMap<Id<ChannelMarker>, String>,
    replying: Option<Replying>,
    delete: Entity<DeleteModal>,
    /// Where the + button was drawn, for its menu to sit over it.
    plus_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// Files waiting to be sent, by channel, kept like drafts.
    attached: HashMap<Id<ChannelMarker>, Vec<Attached>>,
    next_attached: usize,
    /// Why a file couldn't be added, shown above the message box for a bit.
    upload_error: Option<SharedString>,
    _upload_error_timer: Option<Task<()>>,
    /// Set while a paste with no files is sent on to the message box.
    typing_paste: bool,
    emoji_picker: Entity<EmojiPicker>,
    /// Emoji for the `:name`, people for the `@name` or channels for the
    /// `#name` being typed, offered over the message box.
    suggesting: Option<Suggesting>,
    /// Who's typing in the open channel, as last drawn.
    typing_shown: Vec<String>,
    /// When the bot last told Discord it's typing, and where.
    typing_sent: Option<(Id<ChannelMarker>, Instant)>,
    /// The name box of a thread or post being started, in the side pane.
    thread_name: Entity<InputState>,
    /// The tags picked for a new forum post.
    post_tags: Vec<Id<TagMarker>>,
    /// What the new thread form was last set up for.
    composing_for: Option<(Id<ChannelMarker>, Option<Id<MessageMarker>>)>,
    creating: bool,
    create_error: Option<SharedString>,
    /// A forum's posts, shown in the main pane instead of messages.
    forum: Option<Entity<super::forum::ForumView>>,
    /// The thread list under the header's threads button.
    thread_list: Option<Entity<super::thread_list::ThreadList>>,
    /// Pinned messages, under the header's pin button.
    pins: Entity<super::pins::PinsList>,
    /// The inbox and the search box's results, in the main pane only.
    inbox: Option<Entity<super::inbox::InboxPanel>>,
    search: Option<Entity<super::search::SearchPanel>>,
    /// Whether the list is away from the newest messages, for the bar on
    /// top of the message box.
    scrolled_up: bool,
    /// How tall the message box was last drawn.
    composer_height: Rc<Cell<Pixels>>,
    /// Markdown and mentions drawn in the message box.
    formatting: super::composer_format::Formatting,
    _subscriptions: Vec<Subscription>,
}

struct Suggesting {
    /// Where the `:`, `@` or `#` is in the message box.
    start: usize,
    mark: char,
    query: SharedString,
    items: Vec<SuggestionItem>,
    selected: usize,
}

enum SuggestionItem {
    Emoji(emoji_picker::Item),
    Mention(Suggestion),
}

/// The most people, roles and channels suggested for an `@` or `#`.
const MENTION_SUGGESTIONS: usize = 10;

impl ChatView {
    pub fn new(
        pane: Pane,
        session: Entity<SessionModel>,
        profile: Entity<ProfilePopout>,
        delete: Entity<DeleteModal>,
        viewer: Entity<ImageViewer>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let store = session.read(cx).messages.clone();
        let messages = cx.new(|cx| MessagesView::new(session.clone(), store.clone(), profile, viewer, cx));
        let composer = cx.new(|cx| {
            // An editor, not a textarea: only it can draw formatting as it's typed.
            EditorState::new(window, cx).scroll_beyond_last_line(Some(0)).line_number(false).folding(false).indent_guides(false).auto_close(false).searchable(false).submit_on_enter(true).placeholder("Message")
        });
        let emoji_picker = cx.new(|cx| EmojiPicker::new(session.clone(), window, cx));
        let thread_name = cx.new(|cx| InputState::new(window, cx).placeholder("Thread name"));
        let (forum, thread_list) = match pane {
            Pane::Main => (
                Some(cx.new(|cx| super::forum::ForumView::new(session.clone(), window, cx))),
                Some(cx.new(|cx| super::thread_list::ThreadList::new(session.clone(), window, cx))),
            ),
            Pane::Side => (None, None),
        };
        let pins = cx.new(|cx| super::pins::PinsList::new(session.clone(), cx));
        let (inbox, search) = if pane == Pane::Main {
            (Some(cx.new(|cx| super::inbox::InboxPanel::new(session.clone(), cx))), Some(cx.new(|cx| super::search::SearchPanel::new(session.clone(), window, cx))))
        } else {
            (None, None)
        };
        let subscriptions = vec![
            cx.subscribe(&pins, |this, _, super::pins::JumpToPin(channel, message), cx| {
                let (channel, message) = (*channel, *message);
                this.messages.update(cx, |messages, cx| messages.seek(channel, message, cx));
            }),
            cx.subscribe_in(&thread_name, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.create_thread(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            cx.observe_in(&session, window, |this, session, window, cx| {
                this.follow_selection(window, cx);
                let names = this.channel.map(|channel| session.read(cx).typing_names(channel)).unwrap_or_default();
                if names != this.typing_shown {
                    this.typing_shown = names;
                    cx.notify();
                }
            }),
            cx.subscribe_in(&emoji_picker, window, |this, _, event: &PickerEvent, window, cx| match event {
                PickerEvent::Picked { text, close } => {
                    let text = text.clone();
                    this.composer.update(cx, |composer, cx| {
                        composer.insert(text, window, cx);
                        if *close {
                            composer.focus(window, cx);
                        }
                    });
                    cx.notify();
                }
                PickerEvent::React { channel, message, emoji } => {
                    let (channel, message, emoji) = (*channel, *message, emoji.clone());
                    this.store.update(cx, |store, cx| store.react(channel, message, emoji, true, cx));
                }
                PickerEvent::Sticker(sticker) => {
                    this.send(vec![sticker.clone()], window, cx);
                    this.composer.update(cx, |composer, cx| composer.focus(window, cx));
                }
                PickerEvent::Closed => this.composer.update(cx, |composer, cx| composer.focus(window, cx)),
            }),
            cx.subscribe_in(&composer, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { shift: false, .. } => this.submit(window, cx),
                // For the character counter.
                InputEvent::Change => {
                    this.format_composer(window, cx);
                    this.suggest(cx);
                    this.send_typing(window, cx);
                }
                _ => {}
            }),
            cx.subscribe_in(&messages, window, |this, _, action: &MessageAction, window, cx| match action {
                MessageAction::Reply(message) => this.reply_to(message.clone(), window, cx),
                MessageAction::Delete(message) => {
                    let message = message.clone();
                    let look = look(&message.author, this.session.read(cx).selected_guild, &this.session, cx);
                    this.delete.update(cx, |delete, cx| delete.show(message, look, window, cx));
                }
                MessageAction::DeleteFrom(message) => {
                    let message = message.clone();
                    let ids: Vec<_> = this.store.read(cx).history(message.channel_id).map(|history| history.messages.iter().map(|m| m.id).filter(|id| *id >= message.id).collect()).unwrap_or_default();
                    let look = look(&message.author, this.session.read(cx).selected_guild, &this.session, cx);
                    this.delete.update(cx, |delete, cx| delete.show_bulk(message, look, ids, window, cx));
                }
                MessageAction::React(message, at) => {
                    let (channel, id, at) = (message.channel_id, message.id, *at);
                    this.emoji_picker.update(cx, |picker, cx| picker.react_to(channel, id, at, window, cx));
                }
                MessageAction::EditEnded => this.composer.update(cx, |composer, cx| composer.focus(window, cx)),
                MessageAction::CreateThread(message) => {
                    let message = message.clone();
                    this.session.update(cx, |session, cx| session.start_new_thread(message.channel_id, Some(message), String::new(), cx));
                }
                MessageAction::ShowThreads => this.toggle_thread_list(window, cx),
                MessageAction::ShowPins => this.show_pins(cx),
                MessageAction::ScrolledUp(up) => {
                    this.scrolled_up = *up;
                    cx.notify();
                }
            }),
        ];
        let formatting = super::composer_format::Formatting::new(&composer, cx);
        let mut this = Self {
            pane,
            session,
            store,
            channel: None,
            messages,
            composer,
            drafts: HashMap::new(),
            replying: None,
            delete,
            plus_bounds: Rc::default(),
            attached: HashMap::new(),
            next_attached: 0,
            upload_error: None,
            _upload_error_timer: None,
            typing_paste: false,
            emoji_picker,
            suggesting: None,
            typing_shown: Vec::new(),
            typing_sent: None,
            thread_name,
            post_tags: Vec::new(),
            composing_for: None,
            creating: false,
            create_error: None,
            forum,
            thread_list,
            pins,
            inbox,
            search,
            scrolled_up: false,
            composer_height: Rc::default(),
            formatting,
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
            self.attached.clear();
            self.channel = None;
            self.replying = None;
            self.formatting.forget(cx);
            self.composer.update(cx, |composer, cx| composer.set_value("", window, cx));
            self.messages.update(cx, |messages, cx| messages.reset(cx));
            return;
        }
        let open = open_channel(model, self.pane);
        let content_intent = model.intents.message_content;
        let guild = if model.home { None } else { model.selected_guild };
        // Threads get no "NEW" line.
        let new_since = if self.pane == Pane::Main { model.new_since } else { None };
        let composing = self.composing(cx).map(|new| (new.parent, new.message.as_ref().map(|message| message.id)));
        if composing != self.composing_for {
            self.composing_for = composing;
            self.set_up_new_thread(window, cx);
        }
        self.messages.update(cx, |messages, cx| {
            messages.set_context(content_intent, guild, cx);
            messages.show(open.clone(), cx);
            messages.set_new_since(new_since, cx);
        });
        // A notification, pin or link asked to jump to a message here.
        if let Some((channel, message)) = self.session.read(cx).jump_to
            && open.as_ref().is_some_and(|open| open.id == channel)
        {
            self.session.update(cx, |session, _| session.jump_to = None);
            self.messages.update(cx, |messages, cx| messages.seek(channel, message, cx));
        }
        let open = open.filter(SidebarChannel::can_open);
        let channel = open.as_ref().map(|channel| channel.id);
        if channel == self.channel {
            return;
        }
        self.emoji_picker.update(cx, |picker, cx| picker.close(cx));
        // Keep what was typed for when the person comes back.
        if let Some(previous) = self.channel {
            let draft = self.composer_text(cx);
            if draft.is_empty() {
                self.drafts.remove(&previous);
            } else {
                self.drafts.insert(previous, draft);
            }
        }
        self.cancel_reply(cx);
        let draft = channel.and_then(|channel| self.drafts.get(&channel)).cloned().unwrap_or_default();
        let placeholder = match &open {
            Some(channel) if channel.kind == ChannelType::Private => format!("Message @{}", channel.name),
            // The side panel is narrow, so long thread names are cut short.
            Some(channel) if channel.is_thread() && channel.name.chars().count() > 28 => {
                format!("Message {}…", channel.name.chars().take(26).collect::<String>().trim_end())
            }
            Some(channel) if channel.is_thread() => format!("Message {}", channel.name),
            Some(channel) => format!("Message #{}", channel.name),
            None => "Message".into(),
        };
        self.formatting.forget(cx);
        self.composer.update(cx, |composer, cx| {
            set_value_at_end(composer, draft, window, cx);
            composer.set_placeholder(placeholder, window, cx);
            if channel.is_some() {
                composer.focus(window, cx);
            }
        });
        self.channel = channel;
        cx.notify();
    }

    /// Whether the bot may post in the open channel.
    /// Seconds between messages in this channel, if it has slow mode.
    fn slowmode(&self, cx: &App) -> Option<u16> {
        let channel = self.channel?;
        let model = self.session.read(cx);
        model.cache()?.channel(channel)?.rate_limit_per_user.filter(|secs| *secs > 0)
    }

    fn can_send(&self, cx: &App) -> bool {
        let model = self.session.read(cx);
        let (Some(channel), Some(cache), Status::Ready(user)) = (self.channel, model.cache(), &model.status) else {
            return false;
        };
        // Discord says if a DM is closed to the bot only when it tries.
        if cache.channel(channel).is_none()
            && let Some(thread) = model.thread(channel)
            && let Some(parent) = thread.parent
        {
            return guilds::can_send_in_thread(cache, parent, thread.locked, Id::new(user.id));
        }
        model.is_dm(channel) || guilds::can_send(cache, channel, Id::new(user.id))
    }

    /// The thread or post being started, if this is the side pane and one is.
    fn composing(&self, cx: &App) -> Option<NewThread> {
        (self.pane == Pane::Side).then(|| self.session.read(cx).new_thread.clone()).flatten()
    }

    /// Fills in the new thread form: named after the message it's started
    /// on, like Discord, or empty.
    fn set_up_new_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(new) = self.composing(cx) else { return };
        let name: String = Some(new.title.clone())
            .filter(|title| !title.is_empty())
            .or_else(|| new.message.as_ref()
            .and_then(|message| match &message.body {
                Body::Text(text) => {
                    let guild = self.session.read(cx).selected_guild;
                    let text = written_out(&botcord_core::markdown::plain(text), &message.mentions, guild, &self.session, messages::now_micros(), &TimeZone::system(), cx);
                    Some(text.split_whitespace().collect::<Vec<_>>().join(" "))
                }
                Body::System(_) => None,
            })
            .map(|text| text.chars().take(40).collect()))
            .unwrap_or_default();
        self.post_tags.clear();
        self.create_error = None;
        self.creating = false;
        let placeholder = if new.forum { "Post title" } else { "Thread name" };
        self.thread_name.update(cx, |input, cx| {
            input.set_value(name, window, cx);
            input.set_placeholder(placeholder, window, cx);
            input.focus(window, cx);
        });
        let message = if new.forum { "Write the first message of your post" } else { "Start the conversation" };
        self.formatting.forget(cx);
        self.composer.update(cx, |composer, cx| {
            composer.set_value("", window, cx);
            composer.set_placeholder(message, window, cx);
        });
        cx.notify();
    }

    /// Starts the thread or post being written.
    fn create_thread(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(new) = self.composing(cx) else { return };
        let name = self.thread_name.read(cx).value().trim().to_owned();
        let content = self.with_emoji(self.composer_text(cx).trim(), cx);
        if self.creating {
            return;
        }
        let problem = if name.is_empty() {
            Some(if new.forum { "Give your post a title." } else { "Give the thread a name." })
        } else if name.chars().count() > 100 {
            Some("Names can be at most 100 characters.")
        } else if new.forum && content.is_empty() {
            Some("Write the first message of your post.")
        } else {
            None
        };
        if let Some(problem) = problem {
            self.create_error = Some(problem.into());
            cx.notify();
            return;
        }
        self.creating = true;
        self.create_error = None;
        cx.notify();
        let tags = self.post_tags.clone();
        let task = self.session.update(cx, |session, cx| session.create_thread(name, content, tags, cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.creating = false;
                match result {
                    Ok(()) => this.composer.update(cx, |composer, cx| composer.clean(window, cx)),
                    Err(error) => this.create_error = Some(format!("Couldn't start it: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn toggle_post_tag(&mut self, tag: Id<TagMarker>, cx: &mut Context<Self>) {
        if !self.post_tags.contains(&tag) {
            // Discord allows five tags on a post.
            if self.post_tags.len() < 5 {
                self.post_tags.push(tag);
            }
        } else {
            self.post_tags.retain(|picked| *picked != tag);
        }
        cx.notify();
    }

    /// Opens the pins, leaving them open if they are.
    fn show_pins(&mut self, cx: &mut Context<Self>) {
        if !self.pins.read(cx).is_open() {
            self.toggle_pins(cx);
        }
    }

    fn toggle_pins(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else { return };
        let model = self.session.read(cx);
        let guild = if model.home { None } else { model.selected_guild };
        self.pins.update(cx, |pins, cx| pins.toggle(channel, guild, cx));
    }

    fn toggle_thread_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(list) = self.thread_list.clone() else { return };
        let Some(channel) = self.channel else { return };
        list.update(cx, |list, cx| list.toggle(channel, window, cx));
    }

    /// Adds an @mention of `user` to the end of the message box.
    pub fn insert_mention(&mut self, user: Id<UserMarker>, window: &mut Window, cx: &mut Context<Self>) {
        if self.channel.is_none() {
            return;
        }
        let model = self.session.read(cx);
        let guild = if model.home { None } else { model.selected_guild };
        let label = super::composer_format::label(&Segment::User(user), model.cache().map(|cache| &**cache), guild).unwrap_or_default();
        let end = self.composer.update(cx, |composer, cx| {
            let value = composer.value();
            if !(value.is_empty() || value.ends_with(char::is_whitespace)) {
                set_value_at_end(composer, format!("{value} "), window, cx);
            }
            composer.focus(window, cx);
            composer.value().len()
        });
        let colors = cx.colors();
        self.formatting.mention(&self.composer, end..end, (format!("<@{user}>"), label), &colors, window, cx);
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.composing(cx).is_some() {
            self.create_thread(window, cx);
        } else {
            self.send(Vec::new(), window, cx);
        }
    }

    /// Sends what's in the message box, with `stickers` if any were picked:
    /// Discord sends a sticker straight away, with whatever was typed.
    fn send(&mut self, stickers: Vec<Sticker>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else { return };
        let text = self.composer_text(cx);
        let content = text.trim();
        let has_files = self.attached.get(&channel).is_some_and(|files| !files.is_empty()) || !stickers.is_empty();
        if (content.is_empty() && !has_files) || content.chars().count() > messages::MAX_LENGTH || !self.can_send(cx) {
            return;
        }
        // Discord stops showing typing once a message is sent, so the next
        // key should start it again.
        self.typing_sent = None;
        let Status::Ready(user) = &self.session.read(cx).status else { return };
        let author = Author { id: Id::new(user.id), name: user.name.clone(), avatar_url: user.avatar_url(128), bot: true, verified: user.verified, flair: Default::default() };
        let content = self.with_emoji(content, cx);
        let reply = self.replying.take().map(|replying| {
            let original = &replying.message;
            let preview = ReplyPreview::Message {
                id: original.id,
                author: original.author.clone(),
                text: match &original.body {
                    Body::Text(text) | Body::System(text) => text.split_whitespace().collect::<Vec<_>>().join(" "),
                },
                has_attachments: !original.attachments.is_empty(),
                mentions: original.mentions.clone(),
            };
            (ReplyTo { message: original.id, ping: replying.ping }, preview)
        });
        self.messages.update(cx, |messages, cx| messages.set_replying(None, cx));
        let uploads = self.attached.remove(&channel).unwrap_or_default().into_iter().map(|file| file.upload).collect();
        self.upload_error = None;
        self.store.update(cx, |store, cx| store.send(channel, author, Outgoing { content, reply, uploads, stickers }, cx));
        self.composer.update(cx, |composer, cx| composer.clean(window, cx));
        self.messages.update(cx, |messages, cx| messages.scroll_to_end(channel, cx));
    }

    /// What was typed with `:name:` turned into emoji, the open server's
    /// own first, like Discord does.
    fn with_emoji(&self, text: &str, cx: &App) -> String {
        let model = self.session.read(cx);
        let (Some(cache), Status::Ready(user)) = (model.cache(), &model.status) else { return text.to_owned() };
        let servers = guilds::server_emojis(cache, self.channel, Id::new(user.id), &model.guild_order);
        let names = emoji_picker::custom_names(&servers);
        emoji::replace_names(text, |name| names.get(name).cloned())
    }

    /// The biggest file the bot can send in the open channel.
    fn upload_limit(&self, cx: &App) -> u64 {
        let model = self.session.read(cx);
        let tier = model.selected_guild.zip(model.cache()).and_then(|(guild, cache)| Some(cache.guild(guild)?.premium_tier()));
        session::upload_limit(tier)
    }

    fn show_upload_error(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.upload_error = Some(text.into());
        self._upload_error_timer = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(6)).await;
            this.update(cx, |this, cx| {
                this.upload_error = None;
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Adds a file to the message box.
    fn attach(&mut self, name: String, bytes: Arc<[u8]>, cx: &mut Context<Self>) {
        let Some(channel) = self.channel.filter(|_| self.can_send(cx)) else { return };
        let limit = self.upload_limit(cx);
        if bytes.len() as u64 > limit {
            self.show_upload_error(uploads::too_big(limit), cx);
            return;
        }
        let files = self.attached.entry(channel).or_default();
        if files.len() >= MAX_UPLOADS {
            self.show_upload_error(format!("You can only send {MAX_UPLOADS} files at a time."), cx);
            return;
        }
        files.push(Attached::new(self.next_attached, name, bytes));
        self.next_attached += 1;
        cx.notify();
    }

    /// Reads files from disk into the message box.
    fn attach_paths(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        if self.channel.is_none() || !self.can_send(cx) {
            return;
        }
        let limit = self.upload_limit(cx);
        let reading = cx.background_spawn(async move { uploads::read(paths, limit) });
        cx.spawn(async move |this, cx| {
            let files = reading.await;
            this.update(cx, |this, cx| {
                for file in files {
                    match file {
                        Read::File(name, bytes) => this.attach(name, bytes, cx),
                        Read::TooBig => this.show_upload_error(uploads::too_big(limit), cx),
                        Read::Failed(name, error) => this.show_upload_error(format!("Couldn't read {name}: {error}"), cx),
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    /// The + button's menu: send files, or post a poll in a channel.
    fn plus_menu(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(button) = self.plus_bounds.get() else { return };
        let this = cx.weak_entity();
        let mut items = vec![MenuItem::action("Upload a File", move |_, cx| {
            this.update(cx, |this, cx| this.pick_files(cx)).ok();
        }).icon(IconName::Upload)];
        if let (Some(channel), None) = (self.channel, self.composing(cx)) {
            let store = self.store.clone();
            items.push(MenuItem::action("Create Poll", move |window, cx| super::polls::create(channel, store.clone(), window, cx)).icon(IconName::Vote));
            let store = self.store.clone();
            items.push(MenuItem::action("Message Builder", move |window, cx| super::builder::open(channel, store.clone(), window, cx)).icon(IconName::LayoutDashboard));
        }
        context_menu::open_above(items, button, window, cx);
    }

    /// Opens the system's file picker for files to send.
    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Upload".into()) });
        cx.spawn(async move |this, cx| {
            let picked = picked.await;
            this.update(cx, |this, cx| match picked {
                Ok(Ok(Some(paths))) => this.attach_paths(paths, cx),
                Ok(Err(error)) => {
                    tracing::warn!(%error, "couldn't open the file picker");
                    // On Linux the picker is the desktop's, through xdg-desktop-portal.
                    let why = if cfg!(target_os = "linux") { " It needs xdg-desktop-portal running." } else { "" };
                    this.show_upload_error(format!("Couldn't open the file picker.{why} You can drag files in or paste them instead."), cx);
                }
                _ => {}
            })
            .ok();
        })
        .detach();
    }

    /// Pasted pictures and files go in as files; anything else is typed.
    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if std::mem::take(&mut self.typing_paste) {
            cx.propagate();
            return;
        }
        let mut handled = false;
        let item = cx.read_from_clipboard();
        if let Some(item) = &item {
            for entry in item.entries() {
                match entry {
                    ClipboardEntry::Image(image) => {
                        self.attach(uploads::pasted_name(image.format()), Arc::from(image.bytes()), cx);
                        handled = true;
                    }
                    ClipboardEntry::ExternalPaths(paths) => {
                        self.attach_paths(paths.paths().to_vec(), cx);
                        handled = true;
                    }
                    _ => {}
                }
            }
        }
        // Listeners in the capture phase let the action on unless stopped.
        if handled {
            cx.stop_propagation();
            return;
        }
        if !cfg!(any(target_os = "linux", target_os = "freebsd")) || self.channel.is_none() || !self.can_send(cx) {
            cx.propagate();
            return;
        }
        // Copied files may still be there for the system clipboard. Asking
        // takes a moment, so the text goes in after, if there are none.
        cx.stop_propagation();
        let asking = cx.background_spawn(async { uploads::copied_files() });
        cx.spawn_in(window, async move |this, cx| {
            let files = asking.await;
            this.update_in(cx, |this, window, cx| {
                if !files.is_empty() {
                    this.attach_paths(files, cx);
                } else if item.is_some() && this.composer.read(cx).focus_handle(cx).is_focused(window) {
                    // Comes back through `paste`, which lets it on to the box.
                    this.typing_paste = true;
                    window.dispatch_action(Box::new(Paste), cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn change_attached(&mut self, id: usize, change: impl FnOnce(&mut Vec<Attached>, usize), cx: &mut Context<Self>) {
        let Some(files) = self.channel.and_then(|channel| self.attached.get_mut(&channel)) else { return };
        if let Some(ix) = files.iter().position(|file| file.id == id) {
            change(files, ix);
            cx.notify();
        }
    }

    /// Starts answering a message from the message box.
    fn reply_to(&mut self, message: Rc<ChatMessage>, window: &mut Window, cx: &mut Context<Self>) {
        if Some(message.channel_id) != self.channel || !self.can_send(cx) {
            return;
        }
        // Discord pings the author unless it's yourself.
        let ping = self.session.read(cx).viewer() != Some(message.author.id);
        let id = message.id;
        self.replying = Some(Replying { message, ping });
        self.messages.update(cx, |messages, cx| messages.set_replying(Some(id), cx));
        self.composer.update(cx, |composer, cx| composer.focus(window, cx));
        cx.notify();
    }

    fn cancel_reply(&mut self, cx: &mut Context<Self>) {
        if self.replying.take().is_some() {
            self.messages.update(cx, |messages, cx| messages.set_replying(None, cx));
            cx.notify();
        }
    }

    /// Escape drops the reply.
    fn composer_key(&mut self, event: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let keystroke = &event.keystroke;
        if keystroke.key == "escape" && !keystroke.modifiers.modified() && self.replying.is_some() {
            self.cancel_reply(cx);
            cx.stop_propagation();
        }
        let m = &keystroke.modifiers;
        if (m.control || m.platform) && !m.alt && !m.shift {
            let mark = match keystroke.key.as_str() {
                "b" => "**",
                "i" => "*",
                "u" => "__",
                _ => return,
            };
            self.wrap_selection(mark, window, cx);
            cx.stop_propagation();
        }
    }

    /// Ctrl+B and the like: puts `mark` around the selected text, or takes
    /// it away if it's already there.
    fn wrap_selection(&mut self, mark: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.composer.update(cx, |composer, cx| {
            let range = composer.selected_range();
            let text = composer.value();
            let n = mark.len();
            let wrapped = range.start >= n && text.get(range.start - n..range.start) == Some(mark) && text.get(range.end..range.end + n) == Some(mark)
                // `*` alone shouldn't take half of a `**`.
                && !(n == 1 && text.get(range.end..range.end + 2) == Some("**") && text.get(range.start.saturating_sub(2)..range.start) == Some("**"));
            // The marks go in on their own, so mentions inside are kept.
            if wrapped {
                composer.set_selections(vec![(range.end..range.end + n, false)], cx);
                composer.replace("", window, cx);
                composer.set_selections(vec![(range.start - n..range.start, false)], cx);
                composer.replace("", window, cx);
                composer.set_selections(vec![(range.start - n..range.end - n, false)], cx);
            } else {
                composer.set_selections(vec![(range.end..range.end, false)], cx);
                composer.replace(mark.to_owned(), window, cx);
                composer.set_selections(vec![(range.start..range.start, false)], cx);
                composer.replace(mark.to_owned(), window, cx);
                composer.set_selections(vec![(range.start + n..range.end + n, false)], cx);
            }
        });
    }

    /// Offers emoji for a `:name` typed just before the cursor.
    /// Tells Discord the bot is typing while the person types, every few
    /// seconds rather than on every key.
    fn send_typing(&mut self, window: &Window, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else { return };
        let composer = self.composer.read(cx);
        // Text put in by switching channels isn't typing.
        if composer.value().trim().is_empty() || !composer.focus_handle(cx).is_focused(window) {
            return;
        }
        if self.typing_sent.is_some_and(|(sent_in, at)| sent_in == channel && at.elapsed() < RESEND_AFTER) {
            return;
        }
        let Some(api) = self.session.read(cx).api() else { return };
        self.typing_sent = Some((channel, Instant::now()));
        let request = session::runtime().spawn(api.typing(channel));
        cx.background_spawn(async move {
            if let Ok(Err(error)) = request.await {
                tracing::debug!(%error, "could not show the bot typing");
            }
        })
        .detach();
    }

    fn suggest(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let composer = self.composer.read(cx);
        let text = composer.value();
        let before = &text[..composer.cursor().min(text.len())];
        // Whichever was typed last.
        let typed = match (emoji::typed_name(before), suggest::typed(before)) {
            (Some((colon, name)), mention) if mention.is_none_or(|(at, _, _)| colon > at) => Some((colon, ':', name)),
            (_, mention) => mention,
        };
        let Some((start, mark, query)) = typed else {
            self.suggesting = None;
            return;
        };
        if self.suggesting.as_ref().is_some_and(|suggesting| suggesting.start == start && suggesting.mark == mark && suggesting.query == query) {
            return;
        }
        let query: SharedString = query.to_owned().into();
        let model = self.session.read(cx);
        let items: Vec<SuggestionItem> = match (model.cache(), &model.status, self.channel) {
            (Some(cache), Status::Ready(user), channel) if mark == ':' => {
                let servers = guilds::server_emojis(cache, channel, Id::new(user.id), &model.guild_order);
                emoji_picker::suggestions(&servers, &query, AppSettings::skin_tone(cx), SUGGESTIONS).into_iter().map(SuggestionItem::Emoji).collect()
            }
            (Some(cache), Status::Ready(user), Some(channel)) => {
                let viewer = Id::new(user.id);
                let guild = cache.channel(channel).and_then(|channel| channel.guild_id);
                let found = match (mark, guild) {
                    ('@', guild) => suggest::people(cache, guild, channel, viewer, &query, MENTION_SUGGESTIONS),
                    (_, Some(guild)) => suggest::channels(cache, guild, viewer, &query, MENTION_SUGGESTIONS),
                    _ => Vec::new(),
                };
                found.into_iter().map(SuggestionItem::Mention).collect()
            }
            _ => Vec::new(),
        };
        self.suggesting = (!items.is_empty()).then_some(Suggesting { start, mark, query, items, selected: 0 });
    }

    /// Puts the suggestion in place of what was typed, with a space after:
    /// an emoji, or a mention shown by name.
    fn accept_suggestion(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        let Some(mut suggesting) = self.suggesting.take() else { return };
        if ix >= suggesting.items.len() {
            return;
        }
        let item = suggesting.items.swap_remove(ix);
        let cursor = self.composer.read(cx).cursor().min(self.composer.read(cx).value().len());
        let range = suggesting.start.min(cursor)..cursor;
        let segment = match &item {
            SuggestionItem::Mention(Suggestion::User { id, .. }) => Some((format!("<@{id}>"), Segment::User(*id))),
            SuggestionItem::Mention(Suggestion::Role { id, .. }) => Some((format!("<@&{id}>"), Segment::Role(*id))),
            SuggestionItem::Mention(Suggestion::Channel { id, .. }) => Some((format!("<#{id}>"), Segment::Channel(*id))),
            _ => None,
        };
        if let Some((raw, segment)) = segment {
            let model = self.session.read(cx);
            let cache = model.cache().map(|cache| &**cache);
            let guild = self.channel.zip(cache).and_then(|(channel, cache)| cache.channel(channel)?.guild_id);
            let label = super::composer_format::label(&segment, cache, guild).unwrap_or_default();
            let colors = cx.colors();
            self.formatting.mention(&self.composer, range, (raw, label), &colors, window, cx);
            self.composer.update(cx, |composer, cx| composer.focus(window, cx));
        } else {
            let inserted = match &item {
                SuggestionItem::Emoji(emoji) => {
                    AppSettings::used_emoji(&emoji.key, cx);
                    format!("{} ", emoji.text)
                }
                SuggestionItem::Mention(Suggestion::Everyone { text, .. }) => format!("{text} "),
                SuggestionItem::Mention(_) => return,
            };
            self.composer.update(cx, |composer, cx| {
                composer.set_selections(vec![(range, false)], cx);
                composer.replace(inserted, window, cx);
                composer.focus(window, cx);
            });
        }
        self.suggesting = None;
        cx.notify();
    }

    fn move_suggestion(&mut self, by: isize, cx: &mut Context<Self>) -> bool {
        let Some(suggesting) = &mut self.suggesting else { return false };
        let count = suggesting.items.len() as isize;
        suggesting.selected = (suggesting.selected as isize + by).rem_euclid(count) as usize;
        cx.notify();
        true
    }

    fn suggestion_down(&mut self, _: &MoveDown, _: &mut Window, cx: &mut Context<Self>) {
        if self.move_suggestion(1, cx) {
            cx.stop_propagation();
        }
    }

    fn suggestion_enter(&mut self, enter: &Enter, window: &mut Window, cx: &mut Context<Self>) {
        if !enter.shift && !enter.secondary && let Some(selected) = self.suggesting.as_ref().map(|suggesting| suggesting.selected) {
            self.accept_suggestion(selected, window, cx);
            cx.stop_propagation();
        } else if enter.shift && !enter.secondary {
            // A plain line break: the box is a code editor underneath and
            // would copy the line's indent, which Discord doesn't.
            self.composer.update(cx, |composer, cx| composer.replace("\n", window, cx));
            cx.stop_propagation();
        }
    }

    fn suggestion_tab(&mut self, _: &IndentInline, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(selected) = self.suggesting.as_ref().map(|suggesting| suggesting.selected) {
            self.accept_suggestion(selected, window, cx);
            cx.stop_propagation();
        }
    }

    fn suggestion_escape(&mut self, _: &Escape, _: &mut Window, cx: &mut Context<Self>) {
        if self.suggesting.take().is_some() {
            cx.notify();
            cx.stop_propagation();
        }
    }

    fn render_suggestions(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let suggesting = self.suggesting.as_ref()?;
        let c = cx.colors();
        let heading = |text: String| div().px_2().pt_1().pb_2().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text_muted).child(text);
        let section = |item: &SuggestionItem| match item {
            SuggestionItem::Emoji(_) => 0,
            SuggestionItem::Mention(Suggestion::User { .. }) => 1,
            SuggestionItem::Mention(Suggestion::Role { .. }) => 2,
            SuggestionItem::Mention(Suggestion::Everyone { .. }) => 3,
            SuggestionItem::Mention(Suggestion::Channel { .. }) => 4,
        };
        let query = &suggesting.query;
        let mut children: Vec<AnyElement> = Vec::new();
        for (ix, item) in suggesting.items.iter().enumerate() {
            let first = ix == 0 || section(&suggesting.items[ix - 1]) != section(item);
            if first {
                let title = match section(item) {
                    0 => Some(format!("EMOJI MATCHING :{query}")),
                    1 => Some(if query.is_empty() { "MEMBERS".to_owned() } else { format!("MEMBERS MATCHING @{query}") }),
                    2 => Some("ROLES".to_owned()),
                    4 => Some(if query.is_empty() { "CHANNELS".to_owned() } else { format!("CHANNELS MATCHING #{query}") }),
                    _ => None,
                };
                if let Some(title) = title {
                    children.push(heading(title).when(ix > 0, |this| this.mt_2()).into_any_element());
                }
            }
            let selected = ix == suggesting.selected;
            let main = if selected { c.text } else { c.text_muted };
            let side = |text: SharedString| div().flex_none().max_w(px(260.)).truncate().text_size(px(12.)).text_color(c.text_muted).child(text);
            let row = div()
                .id(("suggestion", ix))
                .h(px(36.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(4.))
                .cursor_pointer()
                .when(selected, |this| this.bg(c.selected))
                .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                    if let Some(suggesting) = this.suggesting.as_mut().filter(|suggesting| *hovered && suggesting.selected != ix) {
                        suggesting.selected = ix;
                        cx.notify();
                    }
                }))
                .on_click(cx.listener(move |this, _, window, cx| this.accept_suggestion(ix, window, cx)));
            let row = match item {
                SuggestionItem::Emoji(item) => row
                    .child(emoji_picker::picture(item.picture.clone(), item.text.clone(), px(20.), false))
                    .child(div().flex_1().min_w_0().truncate().text_color(main).child(item.name.clone()))
                    .when_some(item.from.clone(), |this, from| this.child(side(from))),
                SuggestionItem::Mention(Suggestion::User { id, name, username, avatar_url, color }) => row
                    .child(Avatar::new(avatar_url.clone(), name.clone(), id.get()).size(px(24.)))
                    .child(div().flex_1().min_w_0().truncate().text_color(color.map_or(main, |color| rgb(color).into())).child(name.clone()))
                    .child(side(username.clone().into())),
                SuggestionItem::Mention(Suggestion::Role { name, color, .. }) => row
                    .child(div().flex_1().min_w_0().truncate().text_color(if *color == 0 { main } else { rgb(*color).into() }).child(format!("@{name}"))),
                SuggestionItem::Mention(Suggestion::Everyone { text, about }) => row
                    .child(div().flex_none().text_color(main).child(*text))
                    .child(div().flex_1().min_w_0().truncate().text_right().text_size(px(12.)).text_color(c.text_muted).child(*about)),
                SuggestionItem::Mention(Suggestion::Channel { name, kind, category, .. }) => row
                    .child(Icon::new(channel_icon(*kind)).size(px(18.)).text_color(c.text_muted))
                    .child(div().flex_1().min_w_0().truncate().text_color(main).child(name.clone()))
                    .when_some(category.clone(), |this, category| this.child(side(category.to_uppercase().into()))),
            };
            children.push(row.into_any_element());
        }
        Some(
            div()
                .id("suggestions")
                .absolute()
                .left_0()
                .right_0()
                .bottom_full()
                .mb_2()
                .p_2()
                .occlude()
                .rounded(px(8.))
                .bg(c.sidebar)
                .border_1()
                .border_color(c.border)
                .shadow_lg()
                .children(children),
        )
    }

    /// Up in an empty box edits the bot's last message, as in Discord. It's
    /// caught on its way to the box, which would otherwise take it.
    fn composer_up(&mut self, _: &MoveUp, window: &mut Window, cx: &mut Context<Self>) {
        if self.move_suggestion(-1, cx) {
            cx.stop_propagation();
            return;
        }
        if !self.composer.read(cx).value().is_empty() {
            return;
        }
        let (Some(channel), Some(bot)) = (self.channel, self.session.read(cx).viewer()) else { return };
        if self.messages.update(cx, |messages, cx| messages.edit_last(channel, bot, window, cx)) {
            cx.stop_propagation();
        }
    }

    fn render_reply_bar(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let replying = self.replying.as_ref()?;
        let c = cx.colors();
        let can_ping = self.session.read(cx).viewer() != Some(replying.message.author.id);
        let ping = replying.ping;
        let toggle = div()
            .id("reply-ping")
            .flex()
            .items_center()
            .gap(px(2.))
            .cursor_pointer()
            .font_weight(FontWeight::BOLD)
            .text_color(if ping { c.accent } else { c.text_muted })
            .child(Icon::new(IconName::AtSign).size(px(16.)))
            .child(if ping { "ON" } else { "OFF" })
            .on_click(cx.listener(|this, _, _, cx| {
                if let Some(replying) = &mut this.replying {
                    replying.ping = !replying.ping;
                    cx.notify();
                }
            }));
        let tip = if ping { "Click to disable pinging the original author." } else { "Click to enable pinging the original author." };
        Some(
            div()
                .h(px(36.))
                .pl_4()
                .pr_3()
                .flex()
                .items_center()
                .justify_between()
                .when(!self.scrolled_up, |this| this.rounded_t(px(10.)))
                .bg(c.sidebar)
                .border_1()
                .border_b_0()
                .border_color(c.border)
                .text_size(px(13.))
                .text_color(c.text_muted)
                .child(
                    div()
                        .flex()
                        .gap_1()
                        .min_w_0()
                        .child("Replying to")
                        .child(div().truncate().font_weight(FontWeight::SEMIBOLD).text_color(c.text).child(
                            look(&replying.message.author, self.session.read(cx).selected_guild, &self.session, cx).name,
                        )),
                )
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .when(can_ping, |this| {
                            this.child(toggle.with_tooltip("reply-ping-tip", Tooltip::text(tip)))
                                .child(div().w(px(1.)).h(px(16.)).bg(c.border))
                        })
                        .child(
                            div()
                                .id("reply-cancel")
                                .cursor_pointer()
                                .text_color(c.text_muted)
                                .hover(|this| this.text_color(c.text))
                                .child(Icon::new(IconName::CircleX).size(px(18.)))
                                .on_click(cx.listener(|this, _, _, cx| this.cancel_reply(cx))),
                        ),
                ),
        )
    }

    /// Draws the message box's markdown and mentions as they are now.
    /// What's in the message box, mentions in Discord's `<…>` form.
    fn composer_text(&self, cx: &App) -> String {
        self.formatting.raw(&self.composer, cx)
    }

    fn format_composer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let model = self.session.read(cx);
        let cache = model.cache().cloned();
        let guild = if model.home { None } else { model.selected_guild };
        let colors = cx.colors();
        self.formatting.refresh(&self.composer, cache.as_deref(), guild, &colors, window, cx);
    }

    /// The message box: it grows with its text up to 12 lines, then scrolls.
    fn composer_editor(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let state = self.composer.read(cx);
        let line = state.line_height().unwrap_or(rems(1.25).to_pixels(window.rem_size()));
        let shown = self.composer_height.clone();
        let height = composer_fit(state, shown.get(), line);
        shown.set(height);
        let composer = self.composer.clone();
        div()
            .relative()
            .child(Editor::new(&self.composer).appearance(false).h(height).font_family(cx.theme().font_family.clone()).text_sm().line_height(rems(1.25)))
            // Laid out at a new height: draw again to fit it.
            .child(canvas(move |_, window, cx| {
                if (composer_fit(composer.read(cx), shown.get(), line) - shown.get()).abs() > px(0.5) {
                    window.refresh();
                }
            }, |_, _, _, _| {}).absolute().size_0())
    }

    fn render_composer(&self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let can_send = (self.channel.is_some() && self.can_send(cx)) || self.composing(cx).is_some();
        let length = self.composer_text(cx).chars().count();
        // Like Discord, count down only near the limit.
        let remaining = messages::MAX_LENGTH as i64 - length as i64;
        let counter = (can_send && remaining < 200).then(|| {
            div()
                .absolute()
                .right_3()
                .bottom(px(4.))
                .text_size(px(12.))
                .text_color(if remaining < 0 { c.danger } else { c.text_muted })
                .child(remaining.to_string())
        });

        let field = if can_send {
            div()
                .flex_1()
                .min_w_0()
                // Text starts where messages' text does.
                .ml(px(COMPOSER_TEXT_SHIFT))
                .py(px(COMPOSER_TEXT_PADDING))
                .capture_key_down(cx.listener(Self::composer_key))
                .capture_action(cx.listener(Self::composer_up))
                .capture_action(cx.listener(Self::suggestion_down))
                .capture_action(cx.listener(Self::suggestion_enter))
                .capture_action(cx.listener(Self::suggestion_tab))
                .capture_action(cx.listener(Self::suggestion_escape))
                .capture_action(cx.listener(Self::paste))
                .child(self.composer_editor(window, cx))
        } else {
            let text = if self.channel.is_some() {
                "You do not have permission to send messages in this channel."
            } else {
                "Message"
            };
            div()
                .flex_1()
                .min_w_0()
                .ml(px(COMPOSER_TEXT_SHIFT))
                .h(px(COMPOSER_HEIGHT) - px(2.))
                .flex()
                .items_center()
                .text_color(c.text_muted)
                .child(text)
        };

        let reply_bar = if can_send { self.render_reply_bar(cx).map(IntoElement::into_any_element) } else { None };
        let replying = reply_bar.is_some();
        let files = self.channel.and_then(|channel| self.attached.get(&channel)).filter(|files| can_send && !files.is_empty());
        let tray = files.map(|files| {
            let this = cx.entity();
            let spoiler: uploads::OnFile = Rc::new({
                let this = this.clone();
                move |id, _, cx| this.update(cx, |this, cx| this.change_attached(id, |files, ix| files[ix].upload.spoiler ^= true, cx))
            });
            let remove: uploads::OnFile = Rc::new(move |id, _, cx| {
                this.update(cx, |this, cx| {
                    this.change_attached(id, |files, ix| drop(files.remove(ix)), cx);
                })
            });
            div().border_b_1().border_color(c.border).child(uploads::tray(files, spoiler, remove, cx))
        });
        let error = self.upload_error.clone().filter(|_| can_send).map(|error| {
            div().px_1().pb_1().text_size(px(13.)).text_color(c.danger).child(error)
        });
        let plus = div()
            // Square, so the + is as far from the left as from the top and bottom.
            .size(px(COMPOSER_HEIGHT) - px(2.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("attach-files")
                    .text_color(c.text_muted)
                    .when(can_send, |this| {
                        this.cursor_pointer()
                            .hover(|style| style.text_color(c.text))
                            .on_click(cx.listener(|this, _, window, cx| this.plus_menu(window, cx)))
                    })
                    .relative()
                    .child(Icon::new(IconName::CirclePlus).size(px(22.)))
                    .child({
                        let bounds = self.plus_bounds.clone();
                        canvas(move |area, _, _| bounds.set(Some(area)), |_, _, _, _| {}).absolute().inset_0()
                    }),
            );
        let picker_button = |tab: Tab, icon: IconName, tip: &'static str, cx: &mut Context<Self>| {
            let open = self.emoji_picker.read(cx).open_tab() == Some(tab);
            let bounds = self.emoji_picker.read(cx).button_bounds(tab);
            div()
                .id(tip)
                .relative()
                .cursor_pointer()
                .text_color(if open { c.text } else { c.text_muted })
                .hover(|style| style.text_color(c.text))
                .on_click(cx.listener(move |this, _, window, cx| {
                    let channel = this.channel;
                    this.emoji_picker.update(cx, |picker, cx| picker.toggle(channel, tab, window, cx));
                }))
                .child(Icon::new(icon).size(px(22.)))
                .child(canvas(move |area, _, _| bounds.set(Some(area)), |_, _, _, _| {}).absolute().inset_0())
                .with_tooltip(SharedString::from(format!("{tip}-tip")), Tooltip::text(tip))
        };
        let emoji_button = can_send.then(|| {
            div()
                .h(px(COMPOSER_HEIGHT) - px(2.))
                .flex_none()
                .flex()
                .items_center()
                .gap_4()
                .child(picker_button(Tab::Stickers, IconName::Sticker, "Open sticker picker", cx))
                .child(picker_button(Tab::Emoji, IconName::FaceSlightlySmiling, "Select emoji", cx))
        });
        let dots = typing_dots(cx);
        let typing = typing::typing_text(&self.typing_shown).map(|(names, rest)| {
            let mut line = div().flex().items_center().gap(px(6.)).child(dots);
            let mut text = div().flex().truncate().min_w_0();
            let count = names.len();
            for (ix, name) in names.into_iter().enumerate() {
                text = text.child(div().font_weight(FontWeight::BOLD).text_color(c.text).child(name));
                if ix + 2 < count {
                    text = text.child(",\u{a0}");
                } else if ix + 2 == count {
                    text = text.child("\u{a0}and\u{a0}");
                }
            }
            line = line.child(text.child(rest.replace(' ', "\u{a0}")));
            line
        });
        // Its row is always there, so the list doesn't jump when someone
        // starts typing.
        let slowmode = self.slowmode(cx).map(|secs| {
            let tip = format!(
                "Slowmode is enabled. Members can send one message every {}. Bots aren't slowed down.",
                botcord_core::channel_settings::slowmode_words(secs)
            );
            div()
                .id("slowmode")
                .ml_auto()
                .flex_none()
                .flex()
                .items_center()
                .gap_1()
                .pl_2()
                .child(Icon::empty().path("icons/timer.svg").size(px(14.)))
                .child("Slowmode is enabled")
                .with_tooltip("slowmode-tip", Tooltip::text(tip))
        });
        let typing = div()
            .h(px(18.))
            .px_2()
            .flex()
            .items_center()
            .text_size(px(13.))
            .text_color(c.text_muted)
            .child(div().flex_1().min_w_0().flex().items_center().children(typing))
            .children(slowmode);
        // Joined to the top of the box, like Discord's.
        let older = (self.scrolled_up && self.channel.is_some()).then(|| {
            jump_to_present(replying, cx).on_click(cx.listener(|this, _, _, cx| this.messages.update(cx, |messages, cx| messages.jump_to_present(cx))))
        });
        let suggestions = if can_send { self.render_suggestions(cx) } else { None };
        // Bottom edge and height line up with the user panel on the left.
        let joined = replying || older.is_some();
        div().flex_none().px_4().pb(px(8.)).child(typing).children(error).children(older).children(reply_bar).child(
            div()
                .relative()
                .children(suggestions)
                .min_h(px(COMPOSER_HEIGHT))
                .flex()
                .flex_col()
                .rounded_b(px(10.))
                .when(!joined, |this| this.rounded_t(px(10.)))
                .bg(c.input)
                .border_1()
                .border_color(if remaining < 0 { c.danger } else { c.border })
                .children(tray)
                .child(
                    div()
                        .pr_3()
                        .flex()
                        .items_start()
                        // Stays level with the first line as the box grows.
                        .child(plus)
                        .child(field)
                        .children(emoji_button),
                )
                .children(counter),
        )
    }

}

/// The message list. Its own view so that it can be cached: typing in the
/// message box then doesn't lay every message out again.
pub(super) struct MessagesView {
    session: Entity<SessionModel>,
    store: Entity<MessageStore>,
    profile: Entity<ProfilePopout>,
    viewer: Entity<ImageViewer>,
    /// Spoilers clicked open, by message and picture.
    revealed: Rc<HashSet<(Id<MessageMarker>, usize)>>,
    /// Videos, GIFs and sounds in the list, kept while they're in view.
    players: Rc<RefCell<Players>>,
    stickers: Rc<RefCell<Stickers>>,
    /// The server the channel is in, for opening profiles.
    guild: Option<Id<GuildMarker>>,
    channel: Option<SidebarChannel>,
    content_intent: bool,
    lists: HashMap<Id<ChannelMarker>, ChannelList>,
    /// The zoom the rows were measured at, to measure them again after it
    /// changes.
    zoom: u32,
    tz: TimeZone,
    editing: Option<Editing>,
    /// The message being answered, marked in the list.
    replying: Option<Id<MessageMarker>>,
    /// A message lit up for a moment after jumping to it.
    flash: Option<Id<MessageMarker>>,
    /// A message to jump to once older pages bring it in.
    seeking: Option<(Id<ChannelMarker>, Id<MessageMarker>)>,
    /// Whether the shown list is away from the newest messages, as last told.
    scrolled_up: bool,
    /// Where unread messages started in the open channel, as the session says.
    new_since: Option<(Id<ChannelMarker>, u64)>,
    _subscriptions: [Subscription; 4],
}

impl EventEmitter<MessageAction> for MessagesView {}

impl RowContext {
    pub(super) fn session(&self) -> &Entity<SessionModel> {
        &self.session
    }
}

impl MessagesView {
    fn new(
        session: Entity<SessionModel>,
        store: Entity<MessageStore>,
        profile: Entity<ProfilePopout>,
        viewer: Entity<ImageViewer>,
        cx: &mut Context<Self>,
    ) -> Self {
        let invite_cards = super::invites::cards(cx);
        let subscriptions = [
            // Invite cards fill in once Discord says where they lead.
            cx.observe(&invite_cards, |_, _, cx| cx.notify()),
            // Upload progress bars.
            cx.observe(&store, |_, _, cx| cx.notify()),
            cx.subscribe(&store, |this, _, HistoryChanged(channel), cx| {
                this.sync(*channel, cx);
                this.check_seek(*channel, cx);
            }),
            // Names, colors and timeouts shown in the list come from members.
            cx.subscribe(&session, |this, _, MembersChanged(guild), cx| {
                if this.guild == Some(*guild) {
                    cx.notify();
                }
            }),
        ];
        Self {
            session,
            store,
            profile,
            viewer,
            revealed: Rc::default(),
            players: Rc::default(),
            stickers: Rc::default(),
            guild: None,
            channel: None,
            content_intent: true,
            lists: HashMap::new(),
            zoom: crate::zoom::percent(),
            tz: TimeZone::system(),
            editing: None,
            replying: None,
            flash: None,
            seeking: None,
            scrolled_up: false,
            new_since: None,
            _subscriptions: subscriptions,
        }
    }

    /// Uncovers a spoiler's picture.
    pub(super) fn reveal(&mut self, message: Id<MessageMarker>, index: usize, cx: &mut Context<Self>) {
        Rc::make_mut(&mut self.revealed).insert((message, index));
        cx.notify();
    }

    fn reset(&mut self, cx: &mut Context<Self>) {
        self.lists.clear();
        self.channel = None;
        self.editing = None;
        self.replying = None;
        cx.notify();
    }

    /// Shows a channel, fetching its messages if it has any to show.
    fn show(&mut self, channel: Option<SidebarChannel>, cx: &mut Context<Self>) {
        if channel == self.channel {
            return;
        }
        let opened = channel.as_ref().filter(|channel| channel.can_open()).map(|channel| channel.id);
        let was = self.channel.as_ref().map(|channel| channel.id);
        self.channel = channel;
        if let Some(id) = opened
            && was != Some(id)
        {
            self.store.update(cx, |store, cx| store.open(id, cx));
            self.sync(id, cx);
        }
        self.tell_scrolled_up(cx);
        cx.notify();
    }

    /// Moves the "NEW" line, rebuilding the channels it was or is now in.
    fn set_new_since(&mut self, new_since: Option<(Id<ChannelMarker>, u64)>, cx: &mut Context<Self>) {
        if self.new_since == new_since {
            return;
        }
        let old = std::mem::replace(&mut self.new_since, new_since);
        for (channel, _) in old.into_iter().chain(new_since) {
            self.sync(channel, cx);
        }
    }

    fn set_context(&mut self, content_intent: bool, guild: Option<Id<GuildMarker>>, cx: &mut Context<Self>) {
        if self.content_intent != content_intent || self.guild != guild {
            self.content_intent = content_intent;
            self.guild = guild;
            cx.notify();
        }
    }

    /// Fetches the newest message of each thread started in the channel,
    /// for the cards under the messages they were started on.
    fn fetch_thread_previews(&self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        let wanted: Vec<_> = {
            let (store, model) = (self.store.read(cx), self.session.read(cx));
            let Some(cache) = model.cache() else { return };
            let Some(history) = store.history(channel) else { return };
            history
                .messages
                .iter()
                .filter_map(|message| message.thread.as_ref())
                .filter_map(|link| Some((link.id, cache.channel(link.id)?.last_message_id?.cast::<MessageMarker>())))
                .filter(|(thread, last)| store.peek(*thread, *last).is_none())
                .collect()
        };
        for (thread, last) in wanted {
            self.store.update(cx, |store, cx| {
                store.preview(thread, last, cx);
            });
        }
    }

    fn set_replying(&mut self, id: Option<Id<MessageMarker>>, cx: &mut Context<Self>) {
        if self.replying != id {
            self.replying = id;
            cx.notify();
        }
    }

    /// Where a message is in a channel's list.
    fn row_index(&self, channel: Id<ChannelMarker>, id: Id<MessageMarker>) -> Option<usize> {
        self.lists.get(&channel)?.rows.iter().position(|row| row.key() == RowKey::Message(id))
    }

    /// Has a row laid out again after it changed without its message changing.
    fn remeasure(&mut self, channel: Id<ChannelMarker>, id: Id<MessageMarker>, cx: &mut Context<Self>) {
        if let Some(ix) = self.row_index(channel, id)
            && let Some(list) = self.lists.get(&channel)
        {
            list.scroller.update(cx, |scroller, cx| {
                scroller.remeasure_items(ix..ix + 1, cx);
            });
        }
    }

    fn start_edit(&mut self, message: &ChatMessage, window: &mut Window, cx: &mut Context<Self>) {
        let Body::Text(text) = &message.body else { return };
        let input = cx.new(|cx| TextareaState::new(window, cx).auto_grow(1, 12).submit_on_enter(true));
        input.update(cx, |input, cx| {
            set_textarea_at_end(input, text.clone(), window, cx);
            input.focus(window, cx);
        });
        let subscription = cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { shift: false, .. } => this.save_edit(window, cx),
            // The box grows as lines are added.
            InputEvent::Change => {
                if let Some(editing) = &this.editing {
                    let (channel, id) = (editing.channel, editing.id);
                    this.remeasure(channel, id, cx);
                }
            }
            _ => {}
        });
        let (channel, id) = (message.channel_id, message.id);
        if let Some(previous) = self.editing.replace(Editing { channel, id, input, _subscription: subscription }) {
            self.remeasure(previous.channel, previous.id, cx);
        }
        self.remeasure(channel, id, cx);
        cx.notify();
    }

    /// Edits the bot's newest text message in a channel, if it has one there.
    fn edit_last(&mut self, channel: Id<ChannelMarker>, bot: Id<UserMarker>, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(history) = self.store.read(cx).history(channel) else { return false };
        let Some(message) = history
            .messages
            .iter()
            .rev()
            .find(|message| message.author.id == bot && matches!(message.body, Body::Text(_)))
            .cloned()
        else {
            return false;
        };
        self.start_edit(&message, window, cx);
        if let Some(ix) = self.row_index(channel, message.id)
            && let Some(list) = self.lists.get(&channel)
        {
            list.scroller.update(cx, |scroller, cx| {
                scroller.scroll_to_item(ix, cx);
            });
        }
        true
    }

    fn end_edit(&mut self, cx: &mut Context<Self>) {
        if let Some(editing) = self.editing.take() {
            self.remeasure(editing.channel, editing.id, cx);
            cx.emit(MessageAction::EditEnded);
            cx.notify();
        }
    }

    fn save_edit(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let Some(editing) = &self.editing else { return };
        let content = editing.input.read(cx).value().trim().to_owned();
        let (channel, id) = (editing.channel, editing.id);
        if content.chars().count() > messages::MAX_LENGTH {
            return;
        }
        if content.is_empty() {
            // Emptying a message asks to delete it, as in Discord.
            let message = self.store.read(cx).history(channel).and_then(|history| {
                history.messages.iter().find(|message| message.id == id).cloned()
            });
            self.end_edit(cx);
            if let Some(message) = message {
                cx.emit(MessageAction::Delete(Rc::new(message)));
            }
            return;
        }
        self.store.update(cx, |store, cx| store.edit(channel, id, content, cx));
        self.end_edit(cx);
    }

    /// Says when the shown list leaves the newest messages or comes back.
    fn tell_scrolled_up(&mut self, cx: &mut Context<Self>) {
        let shown = self.channel.as_ref().map(|channel| channel.id);
        let up = shown.and_then(|channel| self.lists.get(&channel)).is_some_and(|list| list.scroller.read(cx).is_scrolled_up());
        if up != self.scrolled_up {
            self.scrolled_up = up;
            cx.emit(MessageAction::ScrolledUp(up));
        }
    }

    /// Back to the newest messages.
    pub(super) fn jump_to_present(&mut self, cx: &mut Context<Self>) {
        if let Some(channel) = self.channel.as_ref().map(|channel| channel.id) {
            self.scroll_to_end(channel, cx);
        }
    }

    /// Jumps to a message, loading older ones first if it isn't held yet.
    pub(super) fn seek(&mut self, channel: Id<ChannelMarker>, id: Id<MessageMarker>, cx: &mut Context<Self>) {
        if self.row_index(channel, id).is_some() {
            self.seeking = None;
            self.jump_to(channel, id, cx);
            return;
        }
        self.seeking = Some((channel, id));
        self.store.update(cx, |store, cx| store.seek(channel, id, cx));
    }

    /// Jumps once a message looked for has come in, or stops looking once
    /// the store has.
    fn check_seek(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        let Some((seeking, id)) = self.seeking.filter(|(seeking, _)| *seeking == channel) else { return };
        if self.row_index(seeking, id).is_some() {
            self.seeking = None;
            self.jump_to(seeking, id, cx);
        } else if self.store.read(cx).history(channel).is_some_and(|history| history.status == LoadStatus::Loaded && history.seeking.is_none()) {
            self.seeking = None;
        }
    }

    /// Scrolls to a message and lights it up for a moment.
    fn jump_to(&mut self, channel: Id<ChannelMarker>, id: Id<MessageMarker>, cx: &mut Context<Self>) {
        let Some(ix) = self.row_index(channel, id) else { return };
        if let Some(list) = self.lists.get(&channel) {
            list.scroller.update(cx, |scroller, cx| {
                scroller.scroll_to_item(ix, cx);
            });
        }
        self.flash = Some(id);
        cx.notify();
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            this.update(cx, |this, cx| {
                if this.flash == Some(id) {
                    this.flash = None;
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn scroll_to_end(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        if let Some(list) = self.lists.get(&channel) {
            list.scroller.update(cx, |scroller, cx| scroller.scroll_to_end(cx));
        }
    }

    /// Brings a channel's rows up to date with its history, keeping the
    /// message at the top of the view where it was.
    fn sync(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        let Some(history) = self.store.read(cx).history(channel) else { return };
        if history.status != LoadStatus::Loaded {
            cx.notify();
            return;
        }
        let new_since = self.new_since.filter(|(open, _)| *open == channel).map(|(_, since)| since);
        let rows: Rc<[Row]> = build_rows(history, &self.tz, new_since).into();

        let Some(list) = self.lists.get_mut(&channel) else {
            let count = rows.len();
            let scroller = cx.new(|cx| MessageScrollerState::new(count, cx).with_alignment(ListAlignment::Bottom));
            cx.observe(&scroller, |this, _, cx| {
                this.tell_scrolled_up(cx);
                cx.notify();
            })
            .detach();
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
            let (title, text) = ("Nothing to read here yet", "This kind of channel will be supported in a later version.");
            return empty_state(title, text, cx).into_any_element();
        }
        self.fetch_thread_previews(channel.id, cx);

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
        let channel_id = channel.id;
        let model = self.session.read(cx);
        let bot = model.viewer();
        let (can_send, can_manage, can_react) = match (model.cache(), bot) {
            // In a DM the bot may write and react, and delete only its own.
            _ if model.is_dm(channel_id) => (true, false, true),
            (Some(cache), Some(bot)) => (
                guilds::can_send(cache, channel_id, bot),
                guilds::can_manage_messages(cache, channel_id, bot),
                guilds::can_react(cache, channel_id, bot),
            ),
            _ => (false, false, false),
        };
        let bot_roles = match (model.cache(), bot, self.guild) {
            (Some(cache), Some(bot), Some(guild)) => cache.member(guild, bot).map(|member| member.roles().to_vec()).unwrap_or_default(),
            _ => Vec::new(),
        };
        let action_error = history.action_error.clone();
        let channel_name: SharedString = channel.name.clone().into();
        let can_thread = channel.has_threads()
            && model.cache().zip(bot).is_some_and(|(cache, bot)| guilds::can_start_threads(cache, channel_id, bot));
        // A thread starts with what it is and where, a forum post with its tags and title.
        let thread_intro = channel.is_thread().then(|| {
            let thread = model.thread(channel_id);
            let parent = thread.as_ref().and_then(|thread| thread.parent);
            let parent_channel = parent.and_then(|parent| model.cache().and_then(|cache| cache.channel(parent).map(|channel| (channel.name.clone().unwrap_or_default(), channel.kind))));
            let forum = parent_channel.as_ref().is_some_and(|(_, kind)| threads::is_forum(*kind));
            let tags = match (&thread, parent, model.cache()) {
                (Some(thread), Some(parent), Some(cache)) => threads::forum_tags(cache, parent).into_iter().filter(|tag| thread.tags.contains(&tag.id)).collect(),
                _ => Vec::new(),
            };
            let owner = thread.as_ref().and_then(|thread| thread.owner).map(|owner| {
                let cached = model.cache().and_then(|cache| cache.user(owner).map(|user| (user.name.clone(), user.global_name.clone(), user.avatar, user.bot, members::verified_bot(&user))));
                let (name, global, avatar, bot, verified) = cached.unwrap_or_else(|| ("Someone".into(), None, None, false, false));
                let author = Author { id: owner, name: global.unwrap_or(name), avatar_url: messages::avatar_url(owner, avatar, 64), bot, verified, flair: Default::default() };
                look(&author, self.guild, &self.session, cx)
            });
            ThreadIntro { name: channel.name.clone().into(), parent: parent_channel.map(|(name, _)| name.into()), forum, tags, owner }
        });
        // A DM starts with who it's with instead of a channel welcome.
        let dm_intro = model.dms.get(channel_id.get()).map(|dm| DmIntro {
            name: dm.name.clone().into(),
            username: dm.username.clone().into(),
            avatar_url: dm.avatar_url(160).into(),
            seed: dm.user,
            servers: model.cache().map(|cache| members::mutual(cache, &model.guild_order, Id::new(dm.user.max(1))).0).unwrap_or_default(),
        });
        let context = RowContext {
            bot_roles,
            store: self.store.clone(),
            now: messages::now_micros(),
            tz: self.tz.clone(),
            content_intent: self.content_intent,
            profile: Some((self.profile.clone(), self.guild)),
            session: self.session.clone(),
            guild: self.guild,
            view: cx.weak_entity(),
            bot,
            can_send,
            can_manage,
            can_react,
            can_thread,
            editing: self.editing.as_ref().map(|editing| (editing.id, editing.input.clone())),
            replying: self.replying,
            flash: self.flash,
            viewer: self.viewer.clone(),
            revealed: self.revealed.clone(),
            players: self.players.clone(),
            stickers: self.stickers.clone(),
            menu: Rc::new(MenuContext {
                view: cx.weak_entity(),
                store: self.store.clone(),
                session: self.session.clone(),
                guild: self.guild,
                bot,
                can_send,
                can_manage,
                can_react,
                can_thread,
            }),
        };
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
                        Row::Intro => match (&dm_intro, &thread_intro) {
                            (Some(dm), _) => dm_intro_row(dm, cx).into_any_element(),
                            (None, Some(thread)) => thread_intro_row(thread, cx).into_any_element(),
                            (None, None) => intro(&channel_name, cx).into_any_element(),
                        },
                        Row::Day { day, new } => day_divider(*day, *new, cx).into_any_element(),
                        Row::New => new_divider(cx).into_any_element(),
                        Row::Message { message, group_start, state } => {
                            attachments::prepare(message, &context, cx);
                            stickers::prepare(message, &context, cx);
                            super::invites::prepare(message, &context, cx);
                            message_row(message, *group_start, state, &context, cx).into_any_element()
                        }
                    }
                })
                .size_full()
                // No gaps of its own between rows: the rows space themselves.
                .with_row_style(StyleRefinement::default().px(px(0.)).pb(px(0.)))
                .with_list_style(StyleRefinement::default().pt(px(0.)).pb(px(0.)))
                .scrollbar(true)
                .jump_button(false)
                .with_bottom_fade(c.layer_chat),
            )
            .when_some(top_notice, |this, notice| {
                this.child(div().absolute().top_2().left_0().right_0().flex().justify_center().child(notice))
            })
            .when_some(action_error, |this, error| {
                let close = div()
                    .id("dismiss-action-error")
                    .cursor_pointer()
                    .child(Icon::new(IconName::X).size(px(14.)))
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.store.update(cx, |store, cx| store.dismiss_error(channel_id, cx));
                    }));
                let notice = notice(error, cx).text_color(c.danger).child(close);
                this.child(div().absolute().bottom_2().left_0().right_0().flex().justify_center().child(notice))
            })
            .into_any_element()
    }
}

impl Render for MessagesView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.players.borrow_mut().forget_unseen(cx);
        self.stickers.borrow_mut().forget_unseen();
        if self.zoom != crate::zoom::percent() {
            self.zoom = crate::zoom::percent();
            for list in self.lists.values() {
                list.scroller.update(cx, |scroller, cx| scroller.remeasure(cx));
            }
        }
        let channel = self.channel.clone();
        div().size_full().flex().flex_col().child(self.render_body(channel.as_ref(), cx))
    }
}

impl Render for ChatView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let model = self.session.read(cx);
        let channel = open_channel(model, self.pane);
        let composing = self.composing(cx);
        if self.pane == Pane::Side && channel.is_none() && composing.is_none() {
            return div().into_any_element();
        }
        let is_dm = channel.as_ref().is_some_and(|channel| channel.kind == ChannelType::Private);
        let is_forum = channel.as_ref().is_some_and(|channel| threads::is_forum(channel.kind));
        let dm_status = if is_dm {
            channel
                .as_ref()
                .and_then(|channel| model.dms.get(channel.id.get()))
                .and_then(|dm| model.cache().and_then(|cache| members::mutual(cache, &model.guild_order, Id::new(dm.user.max(1))).1))
                .and_then(profile::status_color)
        } else {
            None
        };

        let header = match (&channel, &composing) {
            (_, Some(new)) => self.new_thread_header(new, cx).into_any_element(),
            (Some(channel), None) if self.pane == Pane::Side => self.thread_header(channel, cx).into_any_element(),
            (Some(channel), None) => {
                let has_threads = channel.has_threads();
                let list_open = self.thread_list.as_ref().is_some_and(|list| list.read(cx).is_open());
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .min_w_0()
                    .flex_1()
                    .child(Icon::new(channel_icon(channel.kind)).size(px(20.)).text_color(c.text_muted))
                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(channel.name.clone()))
                    .when_some(dm_status, |header, color| header.child(div().flex_none().size(px(8.)).rounded_full().bg(color)))
                    .when_some(channel.topic.clone().filter(|topic| !topic.is_empty()), |header, topic| {
                        header
                            .child(div().flex_none().w(px(1.)).h(px(20.)).bg(c.border))
                            .child(div().min_w_0().truncate().text_size(px(13.)).text_color(c.text_muted).child(topic))
                    })
                    .child(div().flex_1())
                    .when(!is_forum, |header| {
                        let open = self.pins.read(cx).is_open();
                        header.child(
                            header_button("show-pins", IconName::Pin, open, cx)
                                .on_click(cx.listener(|this, _, _, cx| this.toggle_pins(cx)))
                                .with_tooltip("show-pins-tip", Tooltip::text("Pinned Messages")),
                        )
                    })
                    .when(has_threads, |header| {
                        header.child(
                            header_button("show-threads", IconName::MessagesSquare, list_open, cx)
                                .on_click(cx.listener(|this, _, window, cx| this.toggle_thread_list(window, cx)))
                                .with_tooltip("show-threads-tip", Tooltip::text("Threads")),
                        )
                    })
                    .when_some(self.search.clone().filter(|_| !is_dm), |header, search| {
                        let input = search.read(cx).input.clone();
                        let open = search.read(cx).is_open();
                        header.child(
                            div()
                                .w(px(220.))
                                .flex_none()
                                .flex()
                                .items_center()
                                .child(Input::new(&input).small().prefix(Icon::new(IconName::Search).size(px(14.)).text_color(c.text_muted)))
                                .when(open, |this| this.border_b_2().border_color(c.accent)),
                        )
                    })
                    .when(is_dm, |header| {
                        let shown = AppSettings::dm_profile(cx);
                        header.child(
                            header_button("toggle-dm-profile", IconName::CircleUser, shown, cx)
                                .on_click(move |_, _, cx| AppSettings::set_dm_profile(!shown, cx))
                                .with_tooltip("toggle-dm-profile-tip", Tooltip::text(if shown { "Hide User Profile" } else { "Show User Profile" })),
                        )
                    })
                    .when_some(self.inbox.clone(), |header, inbox| {
                        let open = inbox.read(cx).is_open();
                        let new = self.session.read(cx).inbox.new;
                        header.child(
                            div()
                                .relative()
                                .child(header_button("show-inbox", IconName::Inbox, open, cx).on_click(move |_, _, cx| inbox.update(cx, |inbox, cx| inbox.toggle(cx))).with_tooltip("show-inbox-tip", Tooltip::text("Inbox")))
                                .when(new > 0, |this| {
                                    this.child(
                                        div()
                                            .absolute()
                                            .top(px(-3.))
                                            .right(px(-4.))
                                            .min_w(px(16.))
                                            .h(px(16.))
                                            .px(px(4.))
                                            .rounded_full()
                                            .bg(c.danger)
                                            .border_2()
                                            .border_color(c.chat)
                                            .flex()
                                            .items_center()
                                            .justify_center()
                                            .text_size(px(10.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(white())
                                            .child(if new > 99 { "99+".to_owned() } else { new.to_string() }),
                                    )
                                }),
                        )
                    })
                    .into_any_element()
            }
            (None, None) => div()
                .flex()
                .items_center()
                .gap_2()
                .child(Icon::new(IconName::Hash).size(px(20.)).text_color(c.text_muted))
                .child(div().text_color(c.text_muted).child("No channel selected"))
                .into_any_element(),
        };

        let can_drop = self.channel.is_some() && self.can_send(cx);
        let accent = c.accent;
        let content_notice = channel.is_some() && !self.session.read(cx).intents.message_content;
        let body = match (&composing, &self.forum) {
            (Some(new), _) => self.render_new_thread(new, cx).into_any_element(),
            (None, Some(forum)) if is_forum => forum.clone().into_any_element(),
            _ => self.messages.clone().cached(StyleRefinement::default().flex_1().min_h_0().w_full()).into_any_element(),
        };
        let show_composer = !is_forum || composing.is_some();

        div()
            .when(self.pane == Pane::Main, |this| this.flex_1())
            .when(self.pane == Pane::Side, |this| this.w(AppSettings::width(Column::SidePanel, cx)).flex_none().border_l_1())
            .min_w_0()
            .h_full()
            .relative()
            .flex()
            .flex_col()
            .bg(c.layer_chat)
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
            .when(content_notice && !is_forum, |this| this.child(content_intent_notice(cx)))
            .child(body)
            .when(show_composer, |this| this.child(self.render_composer(window, cx)))
            .child(self.emoji_picker.clone())
            .when_some(self.thread_list.clone(), |this, list| this.child(list))
            .child(self.pins.clone())
            .when_some(self.inbox.clone(), |this, inbox| this.child(inbox))
            .when_some(self.search.clone(), |this, search| this.child(search))
            .when(can_drop, |this| {
                // Files dragged over the chat light it up, and go in the
                // message box when dropped.
                this.child(
                    div()
                        .id("drop-files")
                        .absolute()
                        .inset_0()
                        .drag_over::<ExternalPaths>(move |style, _, _, _| style.bg(accent.opacity(0.12)).border_2().border_color(accent))
                        .on_drop(cx.listener(|this, paths: &ExternalPaths, _, cx| this.attach_paths(paths.paths().to_vec(), cx))),
                )
            })
            .into_any_element()
    }
}

impl ChatView {
    /// The side pane's header for an open thread or post.
    fn thread_header(&self, channel: &SidebarChannel, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let model = self.session.read(cx);
        let joined = model.joined_threads.contains(&channel.id);
        let thread = channel.id;
        let session = self.session.clone();
        let close = self.session.clone();
        div()
            .flex()
            .items_center()
            .gap_2()
            .min_w_0()
            .flex_1()
            .child(Icon::new(IconName::MessageSquareText).size(px(20.)).text_color(c.text_muted))
            .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(channel.name.clone()))
            .child(div().flex_1())
            .child(
                header_button("show-thread-pins", IconName::Pin, self.pins.read(cx).is_open(), cx)
                    .on_click(cx.listener(|this, _, _, cx| this.toggle_pins(cx)))
                    .with_tooltip("show-thread-pins-tip", Tooltip::text("Pinned Messages")),
            )
            .child(
                div()
                    .id("join-thread")
                    .flex_none()
                    .h(px(28.))
                    .px_3()
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .bg(c.selected)
                    .hover(|style| style.bg(c.hover))
                    .child(if joined { "Leave" } else { "Join" })
                    .on_click(move |_, _, cx| session.update(cx, |session, cx| session.join_thread(thread, !joined, cx)))
                    .with_tooltip("join-thread-tip", Tooltip::text(if joined { "Leave this thread" } else { "Join this thread" })),
            )
            .child(
                header_button("close-thread", IconName::X, false, cx)
                    .on_click(move |_, _, cx| close.update(cx, |session, cx| session.close_thread(cx)))
                    .with_tooltip("close-thread-tip", Tooltip::text("Close")),
            )
    }

    fn new_thread_header(&self, new: &NewThread, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let close = self.session.clone();
        div()
            .flex()
            .items_center()
            .gap_2()
            .flex_1()
            .child(Icon::new(IconName::MessageSquarePlus).size(px(20.)).text_color(c.text_muted))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(if new.forum { "New Post" } else { "New Thread" }))
            .child(div().flex_1())
            .child(
                header_button("close-new-thread", IconName::X, false, cx)
                    .on_click(move |_, _, cx| close.update(cx, |session, cx| session.close_thread(cx)))
                    .with_tooltip("close-new-thread-tip", Tooltip::text("Close")),
            )
    }

    /// The form for a new thread or forum post: its name, a post's tags,
    /// and the message it's started on, with the message box below.
    fn render_new_thread(&self, new: &NewThread, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let model = self.session.read(cx);
        let tags = if new.forum { model.cache().map(|cache| threads::forum_tags(cache, new.parent)).unwrap_or_default() } else { Vec::new() };
        let parent_name = model.cache().and_then(|cache| cache.channel(new.parent).and_then(|channel| channel.name.clone())).unwrap_or_default();
        let guild = model.selected_guild;
        let starter = new.message.as_ref().map(|message| {
            let look = look(&message.author, guild, &self.session, cx);
            let text = match &message.body {
                Body::Text(text) => {
                    let text = written_out(&botcord_core::markdown::plain(text), &message.mentions, guild, &self.session, messages::now_micros(), &TimeZone::system(), cx);
                    text.split_whitespace().collect::<Vec<_>>().join(" ")
                }
                Body::System(text) => text.clone(),
            };
            div()
                .mt_4()
                .p_3()
                .rounded(px(8.))
                .bg(c.card)
                .border_1()
                .border_color(c.border)
                .flex()
                .gap_3()
                .child(Avatar::new(look.avatar_url.clone(), look.name.clone(), message.author.id.get()).size(px(32.)))
                .child(
                    div()
                        .min_w_0()
                        .flex_1()
                        .child(div().font_weight(FontWeight::MEDIUM).when_some(look.color, |this, color| this.text_color(color)).child(look.name))
                        .child(div().text_size(px(14.)).line_clamp(3).child(text)),
                )
        });
        let label = |text: &'static str| div().mt_4().mb_2().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text_muted).child(text);
        let chips = tags.into_iter().map(|tag| {
            let picked = self.post_tags.contains(&tag.id);
            let id = tag.id;
            div()
                .id(ElementId::Name(format!("new-post-tag-{id}").into()))
                .h(px(26.))
                .px_2()
                .flex()
                .items_center()
                .gap_1()
                .rounded(px(13.))
                .text_size(px(13.))
                .cursor_pointer()
                .border_1()
                .map(|this| {
                    let color = tag_color(id);
                    if picked { this.bg(color.opacity(0.2)).border_color(color).text_color(color) } else { this.bg(c.card).border_color(c.border).hover(|style| style.bg(c.hover)) }
                })
                .children(tag.emoji.as_deref().map(|emoji| unicode_emoji(emoji, px(14.))))
                .child(tag.name)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle_post_tag(id, cx)))
        });
        let action = if new.forum { "Post" } else { "Create Thread" };
        let creating = self.creating;
        div()
            .id("new-thread")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .px_4()
            .pb_4()
            .flex()
            .flex_col()
            .child(
                div()
                    .mt_6()
                    .size(px(56.))
                    .rounded_full()
                    .bg(c.card)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::new(if new.forum { IconName::MessagesSquare } else { IconName::MessageSquareText }).size(px(28.))),
            )
            .child(div().mt_3().text_size(px(20.)).font_weight(FontWeight::BOLD).child(if new.forum { format!("New post in {parent_name}") } else { format!("New thread in #{parent_name}") }))
            .children(starter)
            .child(label(if new.forum { "POST TITLE" } else { "THREAD NAME" }))
            .child(Input::new(&self.thread_name))
            .when(new.forum, |this| {
                let chips: Vec<_> = chips.collect();
                if chips.is_empty() {
                    this
                } else {
                    this.child(label("TAGS")).child(div().flex().flex_wrap().gap_2().children(chips))
                }
            })
            .when_some(self.create_error.clone(), |this, error| this.child(div().mt_3().text_size(px(13.)).text_color(c.danger).child(error)))
            .child(
                div().mt_4().flex().child(
                    div()
                        .id("create-thread")
                        .h(px(36.))
                        .px_4()
                        .flex()
                        .items_center()
                        .rounded(px(8.))
                        .bg(c.accent)
                        .text_color(white())
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .when(creating, |this| this.opacity(0.6))
                        .hover(|style| style.opacity(0.9))
                        .child(if creating { "Starting…" } else { action })
                        .on_click(cx.listener(|this, _, window, cx| this.create_thread(window, cx))),
                ),
            )
    }
}

/// An icon button in a chat header, lit while what it shows is open.
fn header_button(id: &'static str, icon: IconName, active: bool, cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id(id)
        .flex_none()
        .size(px(28.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(6.))
        .cursor_pointer()
        .text_color(if active { c.text } else { c.text_muted })
        .hover(|style| style.text_color(c.text).bg(c.hover))
        .child(Icon::new(icon).size(px(20.)))
}

/// Three dots that pulse one after another, as Discord's typing indicator does.
fn typing_dots(cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div().flex().gap(px(3.)).children((0..3usize).map(|ix| {
        div().size(px(5.)).rounded_full().bg(c.text).with_animation(
            ("typing-dot", ix),
            Animation::new(Duration::from_millis(1200)).repeat(),
            move |dot, t| {
                // Each dot lights up in its own third of the cycle.
                let phase = ((t * 3. - ix as f32).rem_euclid(3.)).min(1.);
                let glow = (phase * std::f32::consts::PI).sin();
                dot.opacity(0.3 + 0.7 * glow)
            },
        )
    }))
}

/// The rows for a history: day dividers between days, and each message
/// marked as starting a group or continuing the one above.
/// `new_since` is the last message read before the channel opened; what
/// came after it gets a "NEW" line.
fn build_rows(history: &History, tz: &TimeZone, new_since: Option<u64>) -> Vec<Row> {
    let mut rows = Vec::with_capacity(history.messages.len() + 8);
    if history.reached_start {
        rows.push(Row::Intro);
    }
    let mut previous: Option<&ChatMessage> = None;
    let mut new_shown = false;
    for message in &history.messages {
        let day = messages::local_day(message.timestamp, tz);
        let new_day = previous.is_none_or(|previous| messages::local_day(previous.timestamp, tz) != day);
        // Only once something read is above it: with nothing older loaded,
        // there's no telling where the new part starts.
        let new = !new_shown && previous.is_some() && new_since.is_some_and(|since| message.id.get() > since);
        new_shown |= new;
        if new_day {
            rows.push(Row::Day { day, new });
        } else if new {
            rows.push(Row::New);
        }
        let group_start = new || previous.is_none_or(|previous| !messages::continues_group(previous, message, tz));
        rows.push(Row::Message { message: Rc::new(message.clone()), group_start, state: SendState::Sent });
        previous = Some(message);
    }
    for pending in &history.pending {
        let message = &pending.message;
        let day = messages::local_day(message.timestamp, tz);
        if previous.is_none_or(|previous| messages::local_day(previous.timestamp, tz) != day) {
            rows.push(Row::Day { day, new: false });
        }
        let group_start = previous.is_none_or(|previous| !messages::continues_group(previous, message, tz));
        let state = match &pending.error {
            Some(error) => SendState::Failed(error.clone()),
            None => SendState::Sending,
        };
        rows.push(Row::Message { message: Rc::new(message.clone()), group_start, state });
        previous = Some(message);
    }
    rows
}

fn open_channel(model: &SessionModel, pane: Pane) -> Option<SidebarChannel> {
    let Status::Ready(user) = &model.status else {
        return None;
    };
    let cache = model.cache()?;
    if pane == Pane::Side {
        return model.open_thread.filter(|_| !model.home).and_then(|thread| model.thread_channel(thread));
    }
    let id = model.selected_channel()?;
    if model.home {
        let dm = model.dms.get(id.get())?;
        return Some(SidebarChannel { id, name: dm.name.clone(), kind: ChannelType::Private, topic: None, position: 0, parent: None });
    }
    guilds::sidebar(cache, model.selected_guild?, Id::new(user.id))
        .into_iter()
        .flat_map(|group| group.channels)
        .find(|channel| channel.id == id)
}

struct DmIntro {
    name: SharedString,
    username: SharedString,
    avatar_url: SharedString,
    seed: u64,
    servers: Vec<String>,
}

fn dm_intro_row(dm: &DmIntro, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let mutual = match dm.servers.len() {
        0 => "No mutual servers".to_string(),
        1 => format!("1 mutual server: {}", dm.servers[0]),
        count => format!("{count} mutual servers"),
    };
    div()
        .px_4()
        .pt_4()
        .pb_2()
        .flex()
        .flex_col()
        .gap_1()
        .child(Avatar::new(dm.avatar_url.clone(), dm.name.clone(), dm.seed).size(px(80.)))
        .child(div().mt_2().text_size(px(28.)).font_weight(FontWeight::BOLD).child(dm.name.clone()))
        .child(div().text_size(px(18.)).child(dm.username.clone()))
        .child(
            div()
                .mt_2()
                .text_color(c.text_muted)
                .child(StyledText::new(format!("This is the beginning of your direct message history with {}.", dm.name)).with_highlights({
                    let start = "This is the beginning of your direct message history with ".len();
                    vec![(start..start + dm.name.len(), HighlightStyle { color: Some(c.text), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() })]
                })),
        )
        .child(div().mt_1().text_size(px(13.)).text_color(c.text_muted).child(mutual))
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

fn day_divider(day: Date, new: bool, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let line_color = if new { c.danger } else { c.border };
    let line = || div().flex_1().h(px(1.)).bg(line_color);
    // The message under it brings its own gap, so the divider pulls it up a
    // little and keeps the space either side even.
    div()
        .mx_4()
        .mt(px(10.))
        .mb(px(-6.))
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
        .when(new, |row| row.child(new_tag(cx)))
}

/// A red line with "NEW" on its right, where unread messages start.
fn new_divider(cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div().mx_4().mt(px(10.)).mb(px(-6.)).flex().items_center().child(div().flex_1().h(px(1.)).bg(c.danger)).child(new_tag(cx))
}

fn new_tag(cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .px(px(4.))
        .h(px(13.))
        .flex()
        .items_center()
        .rounded_r(px(4.))
        .bg(c.danger)
        .text_color(white())
        .text_size(px(10.))
        .font_weight(FontWeight::BOLD)
        .child("NEW")
}

/// What every message row needs to know besides its message.
pub(super) struct RowContext {
    store: Entity<MessageStore>,
    pub(super) now: i64,
    pub(super) tz: TimeZone,
    /// Whether the bot can read what messages say.
    content_intent: bool,
    /// Where clicking an author opens their profile.
    /// With the server it's in, `None` in a DM.
    profile: Option<(Entity<ProfilePopout>, Option<Id<GuildMarker>>)>,
    /// For names in mentions, and opening mentioned channels.
    session: Entity<SessionModel>,
    guild: Option<Id<GuildMarker>>,
    pub(super) view: WeakEntity<MessagesView>,
    /// The bot's own user.
    bot: Option<Id<UserMarker>>,
    /// Its roles in this server, for spotting messages that ping it.
    bot_roles: Vec<Id<RoleMarker>>,
    can_send: bool,
    /// Whether the bot may delete other people's messages here.
    can_manage: bool,
    /// Whether the bot may add new reactions here.
    can_react: bool,
    /// Whether the bot may start threads on messages here.
    can_thread: bool,
    editing: Option<(Id<MessageMarker>, Entity<TextareaState>)>,
    replying: Option<Id<MessageMarker>>,
    flash: Option<Id<MessageMarker>>,
    pub(super) viewer: Entity<ImageViewer>,
    pub(super) revealed: Rc<HashSet<(Id<MessageMarker>, usize)>>,
    pub(super) players: Rc<RefCell<Players>>,
    pub(super) stickers: Rc<RefCell<Stickers>>,
    /// What right-click menus need, kept for after the row is drawn.
    menu: Rc<MenuContext>,
}

struct MenuContext {
    view: WeakEntity<MessagesView>,
    store: Entity<MessageStore>,
    session: Entity<SessionModel>,
    guild: Option<Id<GuildMarker>>,
    bot: Option<Id<UserMarker>>,
    can_send: bool,
    can_manage: bool,
    can_react: bool,
    can_thread: bool,
}

fn message_row(
    message: &Rc<ChatMessage>,
    group_start: bool,
    state: &SendState,
    context: &RowContext,
    cx: &App,
) -> impl IntoElement {
    let RowContext { store, now, tz, content_intent, .. } = context;
    let (now, content_intent) = (*now, *content_intent);
    let c = cx.colors();
    let id = message.id.get();
    let editing = context.editing.as_ref().filter(|(editing, _)| *editing == message.id).map(|(_, input)| input.clone());
    // The message being answered, or one just jumped to, is lit up with a
    // bar on its left like in Discord.
    let marked = context.replying == Some(message.id) || context.flash == Some(message.id);
    // Ones that ping the bot are yellow, as Discord does for mentions of you.
    let pinged = !marked && context.bot.is_some_and(|bot| message.pings(bot, &context.bot_roles));
    let ping = hsla(42. / 360., 0.9, 0.55, 1.);
    let row = div()
        .id(("message", id))
        .group("message")
        .relative()
        .pl(px(GUTTER))
        .pr_12()
        .py(px(2.))
        .map(|this| if marked || editing.is_some() {
            this.bg(c.accent.opacity(0.08))
        } else if pinged {
            this.bg(ping.opacity(0.08)).hover(|this| this.bg(ping.opacity(0.12)))
        } else {
            this.hover(|this| this.bg(c.message_hover))
        })
        .when(marked, |this| this.child(div().absolute().left_0().top_0().bottom_0().w(px(2.)).bg(c.accent)))
        .when(pinged, |this| this.child(div().absolute().left_0().top_0().bottom_0().w(px(2.)).bg(ping)))
        .when(*state == SendState::Sent, |this| {
            let (menu, message) = (context.menu.clone(), message.clone());
            this.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                let items = message_menu(&message, &menu, event.position, cx);
                context_menu::open(items, event.position, window, cx);
            })
        });
    // Added last so it's drawn over the message.
    let tools = if *state == SendState::Sent && editing.is_none() { toolbar(message, context, cx) } else { None };

    if let (Body::System(_), Some(link)) = (&message.body, &message.thread) {
        let icon = div().absolute().left_0().top(px(4.)).w(px(GUTTER)).flex().justify_center().child(Icon::new(IconName::MessageSquareText).size(px(16.)).text_color(c.text_muted));
        return div().pt_2().child(row.child(icon).child(thread_started(message, link, context, cx)).children(tools));
    }
    if let Body::System(_) = &message.body {
        let pin = message.system.iter().any(|piece| matches!(piece, SystemPiece::AllPins));
        let (icon, color) = if pin { (IconName::Pin, c.text_muted) } else { (IconName::ArrowRight, c.success) };
        return div().pt_2().child(
            row.flex()
                .items_center()
                .gap_2()
                .child(div().absolute().left_0().w(px(GUTTER)).flex().justify_center().child(Icon::new(icon).size(px(16.)).text_color(color)))
                .child(div().min_w_0().text_color(c.text_muted).child(system_line(message, context, cx)))
                .child(div().flex_none().child(timestamp(messages::format_timestamp(message.timestamp, now, tz), cx)))
                .children(tools),
        );
    }

    let nothing_to_show = matches!(&message.body, Body::Text(text) if text.is_empty())
        && message.attachments.is_empty()
        && message.embeds.is_empty()
        && message.stickers.is_empty()
        && message.components.is_empty()
        && message.poll.is_none()
        && message.forward.is_none();
    let content = div()
        .flex()
        .flex_col()
        .gap_1()
        .min_w_0()
        .when_some(editing.clone(), |this, input| this.child(edit_box(input, context.view.clone(), cx)))
        .when(!nothing_to_show && editing.is_none(), |this| this.children(message_text(message, context, cx)))
        .when(nothing_to_show && editing.is_none(), |this| {
            let text = if *state == SendState::Preview {
                "Nothing to show yet"
            } else if content_intent {
                "No text to show"
            } else {
                "Content hidden: the bot doesn't have the Message Content intent"
            };
            let edited = if message.edited { " (edited)" } else { "" };
            this.child(placeholder(format!("{text}{edited}"), cx))
        })
        .children(attachments::attachments(message, context, cx))
        .children(message.embeds.iter().enumerate().map(|(ix, embed)| attachments::embed(message, ix, embed, context, cx)))
        .children(super::components::components(message, context, cx))
    .children(message.forward.as_deref().map(|forward| forwarded(forward, context, cx)))
    .children(super::invites::invite_cards(message, context, cx))
    .children(stickers::stickers(message, context, cx))
    .children(message.poll.as_deref().map(|poll| {
        let end = (context.bot == Some(message.author.id) && *state == SendState::Sent).then(|| store.clone());
        super::polls::card(message, poll, now / 1_000_000, end, cx)
    }))
    .children(reactions(message, state, context, cx))
    .children(message.thread.as_ref().map(|link| thread_card(link, context, cx)));
    let content = match state {
        SendState::Sent | SendState::Preview => content,
        SendState::Sending => content.opacity(0.5),
        SendState::Failed(error) => {
            content.text_color(c.danger).child(send_failed(message, error.clone(), store.clone(), cx))
        }
    };

    if !group_start {
        return div().child(
            row.child(
                div()
                    .absolute()
                    .left_0()
                    .top(px(4.))
                    .w(px(GUTTER))
                    .flex()
                    .justify_center()
                    .text_size(px(11.))
                    .text_color(c.text_muted)
                    // Opacity, not color: text color is fixed when the text
                    // is laid out, before group hover is known.
                    .opacity(0.)
                    .group_hover("message", |this| this.opacity(1.))
                    .child(messages::format_time(message.timestamp, tz)),
            )
            .child(content)
            .children(tools),
        );
    }

    let author = &message.author;
    let author_look = look(author, context.guild, &context.session, cx);
    let open_profile = |element: Stateful<Div>| profile_link(element, author.id, context);
    let reply = match (message.reply.as_deref(), message.command.as_deref()) {
        (Some(reply), _) => Some(reply_line(reply, message, context, cx).into_any_element()),
        (None, Some(command)) => Some(command_line(command, message, context, cx).into_any_element()),
        (None, None) => None,
    };
    let avatar_top = if reply.is_some() { px(4.) + px(REPLY_HEIGHT) } else { px(4.) };
    div().pt_4().child(
        row.child(open_profile(div().id(("author-avatar", id)).absolute().left_4().top(avatar_top)).child(
            Avatar::new(author_look.avatar_url.clone(), author_look.name.clone(), author.id.get()).decoration(author_look.flair.decoration.clone()).motion(super::avatar::Motion::OnHover("message".into())),
        ))
        .children(reply)
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .children(timeout_clock(author.id, id, context, cx))
                .child(
                    open_profile(div().id(("author-name", id)))
                        .font_weight(FontWeight::MEDIUM)
                        .when_some(author_look.color, |this, color| this.text_color(color))
                        .hover(|this| this.underline())
                        .child(super::names::name_text(author_look.name.clone(), author_look.colors)),
                )
                .when_some(author_look.icon.as_ref(), |this, icon| this.child(super::names::role_icon(icon, px(20.), ("message-role-icon", id))))
                .when_some(author_look.flair.tag.as_ref(), |this, tag| this.child(super::names::server_tag(tag, ("message-server-tag", id), cx)))
                .when(author.bot, |this| this.child(super::member_list::app_tag(author.verified, ("message-app-tag", message.id.get()))))
                .child(timestamp(messages::format_timestamp(message.timestamp, now, tz), cx)),
        )
        .child(content)
        .children(tools),
    )
}

/// A message as the builder shows it: drawn like any other, but nothing on
/// it opens or can be clicked.
pub(super) fn preview_row(
    message: &Rc<ChatMessage>,
    session: Entity<SessionModel>,
    store: Entity<MessageStore>,
    viewer: Entity<ImageViewer>,
    cx: &App,
) -> AnyElement {
    let model = session.read(cx);
    let guild = model.cache().and_then(|cache| cache.channel(message.channel_id).and_then(|channel| channel.guild_id));
    let bot = model.viewer();
    let menu = Rc::new(MenuContext {
        view: WeakEntity::new_invalid(),
        store: store.clone(),
        session: session.clone(),
        guild,
        bot,
        can_send: false,
        can_manage: false,
        can_react: false,
        can_thread: false,
    });
    let context = RowContext {
        store,
        now: messages::now_micros(),
        tz: TimeZone::system(),
        content_intent: true,
        profile: None,
        session,
        guild,
        view: WeakEntity::new_invalid(),
        bot,
        bot_roles: Vec::new(),
        can_send: false,
        can_manage: false,
        can_react: false,
        can_thread: false,
        editing: None,
        replying: None,
        flash: None,
        viewer,
        revealed: Rc::default(),
        players: Rc::default(),
        stickers: Rc::default(),
        menu,
    };
    message_row(message, true, &SendState::Preview, &context, cx).into_any_element()
}

/// How Discord words its own message, with the author's name opening their
/// profile and "a message" jumping to what was pinned.
fn system_line(message: &ChatMessage, context: &RowContext, cx: &App) -> RichText {
    let c = cx.colors();
    let look = look(&message.author, context.guild, &context.session, cx);
    let name_style = HighlightStyle { color: Some(look.color.unwrap_or(c.text)), font_weight: Some(FontWeight::MEDIUM), ..Default::default() };
    let name_hover = HighlightStyle { underline: Some(UnderlineStyle { thickness: px(1.), ..Default::default() }), ..name_style };
    let link = HighlightStyle { color: Some(c.text), font_weight: Some(FontWeight::MEDIUM), ..Default::default() };
    let link_hover = HighlightStyle { underline: Some(UnderlineStyle { thickness: px(1.), ..Default::default() }), ..link };
    let bold = HighlightStyle { color: Some(c.text), font_weight: Some(FontWeight::SEMIBOLD), ..Default::default() };
    let mut rich = RichText::new(("system", message.id.get()));
    for piece in &message.system {
        rich = match piece {
            SystemPiece::Text(text) => rich.text(text),
            SystemPiece::Bold(text) => rich.span(text, bold),
            SystemPiece::Author => match context.profile.clone() {
                Some((popout, guild)) => {
                    let user = message.author.id;
                    rich.action(&look.name, name_style, name_hover, Rc::new(move |event, window, cx| {
                        let at = point(event.position().x + px(16.), event.position().y - px(20.));
                        popout.update(cx, |popout, cx| popout.open(guild, user, at, Side::Right, window, cx));
                    }))
                }
                None => rich.span(&look.name, name_style),
            },
            SystemPiece::Pinned(id) => {
                let (view, channel, id) = (context.view.clone(), message.channel_id, *id);
                rich.action("a message", link, link_hover, Rc::new(move |_, _, cx| {
                    view.update(cx, |view, cx| view.seek(channel, id, cx)).ok();
                }))
            }
            SystemPiece::AllPins => {
                let view = context.view.clone();
                rich.action("pinned messages", link, link_hover, Rc::new(move |_, _, cx| {
                    view.update(cx, |_, cx| cx.emit(MessageAction::ShowPins)).ok();
                }))
            }
        };
    }
    rich
}

/// Makes a name or picture open that person's profile beside it when
/// clicked, and their menu when right-clicked.
fn profile_link(element: Stateful<Div>, user: Id<UserMarker>, context: &RowContext) -> Stateful<Div> {
    let Some((popout, guild)) = context.profile.clone() else { return element };
    let session = context.session.clone();
    let menu_popout = popout.clone();
    element
        .cursor_pointer()
        .on_click(move |event, window, cx| {
            // Not the click on whatever it sits in, such as a reply line.
            cx.stop_propagation();
            let at = point(event.position().x + px(16.), event.position().y - px(20.));
            popout.update(cx, |popout, cx| popout.open(guild, user, at, Side::Right, window, cx));
        })
        .on_mouse_down(MouseButton::Right, move |event, window, cx| {
            cx.stop_propagation();
            let at = point(event.position.x + px(16.), event.position.y - px(20.));
            let menu = UserMenu { session: session.clone(), profile: Some(menu_popout.clone()), guild, user, at, side: Side::Right };
            context_menu::open(menu.items(Vec::new(), cx), event.position, window, cx);
        })
}

/// A clock before the name of someone timed out, as in Discord. Hovering
/// it shows how long is left, counting down.
fn timeout_clock(user: Id<UserMarker>, message: u64, context: &RowContext, cx: &App) -> Option<impl IntoElement + use<>> {
    let guild = context.guild?;
    let model = context.session.read(cx);
    let until = model.cache()?.member(guild, user)?.communication_disabled_until()?.as_secs();
    if until <= jiff::Timestamp::now().as_second() {
        return None;
    }
    let c = cx.colors();
    let tip = Tooltip::new(move |window, cx| {
        // Draws again each second while shown, so the time counts down.
        let tick = window.use_keyed_state(SharedString::from("timeout-tick"), cx, |_, _| None::<Task<()>>);
        if tick.read(cx).is_none() {
            let task = window.spawn(cx, {
                let tick = tick.clone();
                async move |cx| {
                    cx.background_executor().timer(Duration::from_secs(1)).await;
                    cx.update(|window, cx| {
                        tick.update(cx, |tick, _| *tick = None);
                        window.refresh();
                    })
                    .ok();
                }
            });
            tick.update(cx, |tick, _| *tick = Some(task));
        }
        let left = until - jiff::Timestamp::now().as_second();
        if left > 0 { format!("Timed out for {} more", time_left(left)) } else { "Timeout ended".to_owned() }
    })
    .side(super::tooltip::Side::Top);
    Some(
        div()
            .id(("timeout-clock", message))
            .flex()
            .items_center()
            .child(Icon::new(IconName::Clock).size(px(16.)).text_color(c.danger))
            .with_tooltip(SharedString::from(format!("timeout-tip-{message}")), tip),
    )
}

/// "6d 23h", "4m 32s", "59s": the two largest parts of a span of seconds.
fn time_left(seconds: i64) -> String {
    let parts = [(seconds / 86_400, "d"), (seconds / 3600 % 24, "h"), (seconds / 60 % 60, "m"), (seconds % 60, "s")];
    let first = parts.iter().position(|(n, _)| *n > 0).unwrap_or(3);
    parts[first..].iter().take(2).filter(|(n, _)| *n > 0 || first == 3).map(|(n, unit)| format!("{n}{unit}")).collect::<Vec<_>>().join(" ")
}

/// "Someone started a thread: name. See all threads."
fn thread_started(message: &ChatMessage, link: &ThreadLink, context: &RowContext, cx: &App) -> impl IntoElement + use<> {
    let c = cx.colors();
    let look = look(&message.author, context.guild, &context.session, cx);
    let name: SharedString = context.session.read(cx).thread(link.id).map_or_else(|| link.name.clone(), |thread| thread.name).into();
    let (session, view, thread, id) = (context.session.clone(), context.view.clone(), link.id, message.id.get());
    div()
        .flex()
        .flex_wrap()
        .items_center()
        .gap_x_1()
        .child(
            profile_link(div().id(("thread-starter", id)), message.author.id, context)
                .font_weight(FontWeight::MEDIUM)
                .hover(|this| this.underline())
                .when_some(look.color, |this, color| this.text_color(color))
                .child(look.name),
        )
        .child(div().text_color(c.text_muted).child("started a thread:"))
        .child(
            div()
                .id(("thread-started", id))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(|style| style.underline())
                .child(name)
                .on_click(move |_, _, cx| session.update(cx, |session, cx| session.open_thread(thread, cx))),
        )
        .child(div().ml(px(-4.)).text_color(c.text_muted).child("."))
        .child(
            div()
                .id(("see-threads", id))
                .text_color(c.link)
                .cursor_pointer()
                .hover(|style| style.underline())
                .child("See all threads.")
                .on_click(move |_, _, cx| {
                    view.update(cx, |_, cx| cx.emit(MessageAction::ShowThreads)).ok();
                }),
        )
        .child(timestamp(messages::format_timestamp(message.timestamp, context.now, &context.tz), cx))
}

/// The card under a message a thread was started on: its name, how many
/// messages, and the newest one.
fn thread_card(link: &ThreadLink, context: &RowContext, cx: &App) -> impl IntoElement + use<> {
    let c = cx.colors();
    let model = context.session.read(cx);
    let thread = model.thread(link.id);
    let name = thread.as_ref().map_or_else(|| link.name.clone(), |thread| thread.name.clone());
    let count = thread.as_ref().map(|thread| thread.message_count).or(link.message_count).unwrap_or_default();
    let store = context.store.read(cx);
    let last = model
        .cache()
        .and_then(|cache| cache.channel(link.id).and_then(|channel| channel.last_message_id))
        .and_then(|last| store.peek(link.id, last.cast()))
        .or_else(|| store.latest(link.id));
    let latest = match last {
        Some(message) => {
            let look = look(&message.author, context.guild, &context.session, cx);
            let text = match &message.body {
                Body::Text(text) => plain_text(text, &message.mentions, context, cx),
                Body::System(text) => text.clone(),
            };
            let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
            div()
                .flex()
                .items_center()
                .gap_1()
                .min_w_0()
                .text_size(px(13.))
                .child(Avatar::new(look.avatar_url.clone(), look.name.clone(), message.author.id.get()).size(px(16.)))
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).when_some(look.color, |this, color| this.text_color(color)).child(look.name))
                .child(div().min_w_0().truncate().text_color(c.text_muted).child(text))
                .child(div().flex_none().text_color(c.text_muted).child(format!("· {}", messages::format_ago(message.timestamp, context.now))))
        }
        None => div().text_size(px(13.)).text_color(c.text_muted).child("There are no recent messages in this thread."),
    };
    let (session, thread_id) = (context.session.clone(), link.id);
    let noun = if count == 1 { "Message" } else { "Messages" };
    div()
        .id(("thread-card", link.id.get()))
        .mt_1()
        .max_w(px(480.))
        .px_3()
        .py_2()
        .flex()
        .flex_col()
        .gap_1()
        .rounded(px(8.))
        .bg(c.card)
        .border_1()
        .border_color(c.border)
        .cursor_pointer()
        .hover(|style| style.bg(c.hover))
        .on_click(move |_, _, cx| session.update(cx, |session, cx| session.open_thread(thread_id, cx)))
        .child(
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(name))
                .child(div().flex_none().text_size(px(13.)).font_weight(FontWeight::SEMIBOLD).text_color(c.link).child(format!("{count} {noun}")))
                .child(Icon::new(IconName::ChevronRight).size(px(14.)).text_color(c.link)),
        )
        .child(latest)
}

struct ThreadIntro {
    name: SharedString,
    parent: Option<SharedString>,
    forum: bool,
    tags: Vec<threads::Tag>,
    owner: Option<Look>,
}

fn thread_intro_row(thread: &ThreadIntro, cx: &App) -> impl IntoElement + use<> {
    let c = cx.colors();
    let started = div()
        .flex()
        .flex_wrap()
        .gap_1()
        .text_size(px(14.))
        .text_color(c.text_muted)
        .child("Started by")
        .child(match &thread.owner {
            Some(owner) => div().font_weight(FontWeight::SEMIBOLD).text_color(owner.color.unwrap_or(c.text)).child(owner.name.clone()),
            None => div().child("someone"),
        })
        .when_some(thread.parent.clone().filter(|_| !thread.forum), |this, parent| {
            this.child("in").child(div().text_color(c.link).child(format!("#{parent}")))
        });
    if thread.forum {
        return div()
            .px_4()
            .pt_4()
            .pb_2()
            .flex()
            .flex_col()
            .gap_2()
            .when(!thread.tags.is_empty(), |this| this.child(div().flex().flex_wrap().gap_1().children(thread.tags.iter().map(|tag| tag_chip(tag, cx)))))
            .child(div().text_size(px(24.)).font_weight(FontWeight::BOLD).child(thread.name.clone()))
            .child(started);
    }
    div()
        .px_4()
        .pt_4()
        .pb_2()
        .flex()
        .flex_col()
        .gap_2()
        .child(
            div()
                .size(px(56.))
                .rounded_full()
                .bg(c.card)
                .flex()
                .items_center()
                .justify_center()
                .child(Icon::new(IconName::MessageSquareText).size(px(28.))),
        )
        .child(div().text_size(px(24.)).font_weight(FontWeight::BOLD).child(thread.name.clone()))
        .child(started)
}

/// A forum tag, as on posts.
/// Discord's tags have no color, so each gets a steady one from its id.
pub(super) fn tag_color(tag: Id<TagMarker>) -> Hsla {
    const COLORS: [u32; 6] = [0x3fc1c9, 0xf2606a, 0x8f9bff, 0xf0b232, 0x43a25a, 0xeb6fb0];
    rgb(COLORS[(tag.get() % COLORS.len() as u64) as usize]).into()
}

pub(super) fn tag_chip(tag: &threads::Tag, _cx: &App) -> impl IntoElement + use<> {
    let color = tag_color(tag.id);
    div()
        .h(px(22.))
        .px_2()
        .flex()
        .items_center()
        .gap_1()
        .rounded(px(11.))
        .bg(color.opacity(0.16))
        .text_color(color)
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .children(tag.emoji.as_deref().map(|emoji| unicode_emoji(emoji, px(14.))))
        .child(tag.name.clone())
}

/// A reaction's emoji as a picture, or as text if there's no picture for it.
pub(super) fn reaction_picture(emoji: &ReactionEmoji, size: Pixels) -> AnyElement {
    match emoji {
        ReactionEmoji::Unicode(text) => unicode_emoji(text, size),
        ReactionEmoji::Custom { id, animated, .. } => {
            img(SharedString::from(messages::emoji_url(*id, *animated, 48))).size(size).flex_none().object_fit(ObjectFit::Contain).into_any_element()
        }
    }
}

/// A Unicode emoji drawn with Twemoji, or as text if it has no picture.
pub(super) fn unicode_emoji(text: &str, size: Pixels) -> AnyElement {
    match assets::twemoji(text) {
        Some(path) => img(path).size(size).flex_none().into_any_element(),
        None => div().text_size(size - px(2.)).child(text.to_owned()).into_any_element(),
    }
}

/// How an author shows up where their message is.
#[derive(Clone)]
pub struct Look {
    pub name: SharedString,
    pub avatar_url: SharedString,
    pub color: Option<Hsla>,
    /// Their role's colors, for a gradient.
    pub colors: Option<botcord_core::names::NameColors>,
    pub icon: Option<botcord_core::names::RoleIcon>,
    pub flair: botcord_core::names::Flair,
}

/// The author's nickname, server picture and role color from the cache,
/// falling back to what came with the message: fetched history doesn't say
/// who's a member of what.
pub fn look(author: &Author, guild: Option<Id<GuildMarker>>, session: &Entity<SessionModel>, cx: &App) -> Look {
    let model = session.read(cx);
    let cached = guild.zip(model.cache()).and_then(|(guild, cache)| members::author_look(cache, guild, author.id, 128));
    let cached = cached.as_ref();
    Look {
        name: cached.and_then(|look| look.name.clone()).unwrap_or_else(|| author.name.clone()).into(),
        avatar_url: cached.and_then(|look| look.avatar_url.clone()).unwrap_or_else(|| author.avatar_url.clone()).into(),
        color: cached.and_then(|look| look.color).map(|color| rgb(color).into()),
        colors: guild.zip(model.cache()).and_then(|(guild, cache)| botcord_core::names::name_colors(cache, guild, author.id)),
        icon: guild.zip(model.cache()).and_then(|(guild, cache)| botcord_core::names::role_icon(cache, guild, author.id)),
        flair: author
            .flair
            .as_deref()
            .cloned()
            .or_else(|| model.cache().and_then(|cache| botcord_core::names::cached_flair(cache, author.id)))
            .unwrap_or_default(),
    }
}

type ClickHandler = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The buttons that show at a message's top right while it's hovered.
/// The emoji a message was reacted with and how many times, like
/// Discord's: the bot's own lit up, clicking one adds or takes back the
/// bot's, and a button to add another shows while hovered.
fn reactions(message: &Rc<ChatMessage>, state: &SendState, context: &RowContext, cx: &App) -> Option<AnyElement> {
    if message.reactions.is_empty() || *state != SendState::Sent {
        return None;
    }
    let c = cx.colors();
    let id = message.id.get();
    let chips = message.reactions.iter().enumerate().map(|(ix, reaction)| {
        let store = context.store.clone();
        let (channel, message_id, emoji, me) = (message.channel_id, message.id, reaction.emoji.clone(), reaction.me);
        let picture = reaction_picture(&reaction.emoji, px(16.));
        let tip = {
            let (store, session, guild, count) = (context.store.clone(), context.session.clone(), context.guild, reaction.count);
            let emoji = reaction.emoji.clone();
            Tooltip::new(move |_, cx| reacted_by(&emoji, count, message_id, &store, &session, guild, cx)).on_open({
                let (store, emoji) = (context.store.clone(), reaction.emoji.clone());
                move |cx| store.update(cx, |store, cx| store.load_reactors(channel, message_id, emoji.clone(), false, cx))
            })
        };
        div()
            .id(("reaction", id as usize ^ ix.wrapping_mul(0x9e37)))
            .h(px(24.))
            .px(px(6.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(8.))
            .border_1()
            .cursor_pointer()
            .text_size(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .when(me, |this| this.bg(c.accent.opacity(0.15)).border_color(c.accent).text_color(c.link))
            .when(!me, |this| this.bg(c.hover).border_color(transparent_black()).text_color(c.text_muted).hover(|style| style.border_color(c.border)))
            .on_mouse_down(MouseButton::Right, {
                let (guild, emoji) = (context.guild, emoji.clone());
                move |event, window, cx| {
                    cx.stop_propagation();
                    let emoji = emoji.clone();
                    let view = MenuItem::action("View Reactions", move |window, cx| {
                        super::reactions_modal::open(channel, message_id, guild, Some(emoji.clone()), window, cx);
                    }).icon(IconName::FaceSlightlySmiling);
                    context_menu::open(vec![view], event.position, window, cx);
                }
            })
            .on_click(move |_, _, cx| store.update(cx, |store, cx| store.react(channel, message_id, emoji.clone(), !me, cx)))
            .child(picture)
            .child(reaction.count.to_string())
            .with_tooltip(SharedString::from(format!("reaction-tip-{id}-{ix}")), tip)
            .into_any_element()
    });
    let add = context.can_react.then(|| {
        let (view, message) = (context.view.clone(), message.clone());
        div()
            .id(("add-reaction", id as usize))
            .h(px(24.))
            .px(px(6.))
            .flex()
            .items_center()
            .rounded(px(8.))
            .cursor_pointer()
            .bg(c.hover)
            .text_color(c.text_muted)
            .hover(|style| style.text_color(c.text))
            .invisible()
            .group_hover("message", |mut style| {
                style.visibility = Some(Visibility::Visible);
                style
            })
            .on_click(move |event, _, cx| {
                let (message, at) = (message.clone(), event.position());
                view.update(cx, |_, cx| cx.emit(MessageAction::React(message, at))).ok();
            })
            .child(Icon::new(IconName::FaceSlightlySmilingPlus).size(px(16.)))
            .with_tooltip(SharedString::from(format!("add-reaction-tip-{id}")), Tooltip::text("Add Reaction"))
            .into_any_element()
    });
    Some(div().flex().flex_wrap().gap_1().children(chips).children(add).into_any_element())
}

/// "🔥 reacted by Skyler and BotCord", naming up to three people as
/// Discord does, once they've been fetched.
fn reacted_by(emoji: &ReactionEmoji, count: u64, message: Id<MessageMarker>, store: &Entity<MessageStore>, session: &Entity<SessionModel>, guild: Option<Id<GuildMarker>>, cx: &App) -> String {
    let label = emoji.label();
    let people = |count: u64| if count == 1 { "1 person".to_owned() } else { format!("{count} people") };
    let Some(reactors) = store.read(cx).reactors(message, emoji).filter(|reactors| !reactors.users.is_empty()) else {
        return format!("{label} reacted by {}", people(count));
    };
    let cache = session.read(cx).cache().map(|cache| &**cache);
    let names: Vec<String> = reactors.users.iter().take(3).map(|user| reactor_name(user, guild, cache)).collect();
    let rest = count.saturating_sub(names.len() as u64);
    let named = match (names.as_slice(), rest) {
        ([one], 0) => one.clone(),
        ([a, b], 0) => format!("{a} and {b}"),
        (names, 0) => format!("{} and {}", names[..names.len() - 1].join(", "), names[names.len() - 1]),
        (names, rest) => format!("{} and {rest} {}", names.join(", "), if rest == 1 { "other" } else { "others" }),
    };
    format!("{label} reacted by {named}")
}

/// Someone who reacted, by their name in the server if they have one.
pub(super) fn reactor_name(user: &twilight_model::user::User, guild: Option<Id<GuildMarker>>, cache: Option<&Cache>) -> String {
    guild
        .and_then(|guild| cache?.member(guild, user.id)?.nick().map(str::to_owned))
        .or_else(|| user.global_name.clone())
        .unwrap_or_else(|| user.name.clone())
}

fn toolbar(message: &Rc<ChatMessage>, context: &RowContext, cx: &App) -> Option<impl IntoElement + use<>> {
    let c = cx.colors();
    let own = context.bot == Some(message.author.id);
    let is_text = matches!(message.body, Body::Text(_));
    let can_reply = is_text && context.can_send;
    let can_edit = own && is_text;
    let can_delete = own || context.can_manage;
    let can_react = context.can_react;
    let can_thread = context.can_thread && is_text && message.thread.is_none();
    let can_forward = is_text;
    if !(can_reply || can_edit || can_delete || can_react || can_thread || can_forward) {
        return None;
    }
    let id = message.id.get();
    let button = |name: &'static str, icon: IconName, tip: &'static str, danger: bool, on_click: ClickHandler| {
        div()
            .id((name, id))
            .size(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .cursor_pointer()
            .text_color(c.text_muted)
            .hover(|this| this.bg(c.hover).text_color(if danger { c.danger } else { c.text }))
            .child(Icon::new(icon).size(px(18.)))
            .on_click(on_click)
            .with_tooltip(SharedString::from(format!("{name}-tip-{id}")), Tooltip::text(tip))
    };
    let view = context.view.clone();
    let store = context.store.clone();
    let react = can_react.then(|| {
        let (view, message) = (view.clone(), message.clone());
        button("react", IconName::FaceSlightlySmilingPlus, "Add Reaction", false, Box::new(move |event, _, cx| {
            let message = message.clone();
            let at = event.position();
            view.update(cx, |_, cx| cx.emit(MessageAction::React(message, at))).ok();
        }))
    });
    let reply = can_reply.then(|| {
        let (view, message) = (view.clone(), message.clone());
        button("reply", IconName::Reply, "Reply", false, Box::new(move |_, _, cx| {
            let message = message.clone();
            view.update(cx, |_, cx| cx.emit(MessageAction::Reply(message))).ok();
        }))
    });
    let forward = can_forward.then(|| {
        let (message, guild) = (message.clone(), context.guild);
        button("forward", IconName::Forward, "Forward", false, Box::new(move |_, window, cx| super::forward::open(message.clone(), guild, window, cx)))
    });
    let thread = can_thread.then(|| {
        let (view, message) = (view.clone(), message.clone());
        button("thread", IconName::MessageSquareText, "Create Thread", false, Box::new(move |_, _, cx| {
            let message = message.clone();
            view.update(cx, |_, cx| cx.emit(MessageAction::CreateThread(message))).ok();
        }))
    });
    let edit = can_edit.then(|| {
        let (view, message) = (view.clone(), message.clone());
        button("edit", IconName::Pencil, "Edit", false, Box::new(move |_, window, cx| {
            view.update(cx, |view, cx| view.start_edit(&message, window, cx)).ok();
        }))
    });
    let delete = can_delete.then(|| {
        let message = message.clone();
        button("delete", IconName::Trash, "Delete Message", true, Box::new(move |event, _, cx| {
            if event.modifiers().shift {
                store.update(cx, |store, cx| store.delete(message.channel_id, message.id, cx));
            } else {
                let message = message.clone();
                view.update(cx, |_, cx| cx.emit(MessageAction::Delete(message))).ok();
            }
        }))
    });
    Some(
        div()
            .absolute()
            .top(px(-8.))
            .right_4()
            .p(px(2.))
            .flex()
            .rounded(px(8.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_sm()
            // Hidden, not see-through, so its buttons can't be clicked
            // while it isn't shown.
            .invisible()
            .group_hover("message", |mut style| {
                style.visibility = Some(Visibility::Visible);
                style
            })
            .children(react)
            .children(reply)
            .children(forward)
            .children(thread)
            .children(edit)
            .children(delete),
    )
}

/// What right-clicking a message offers, much as in Discord.
fn message_menu(message: &Rc<ChatMessage>, context: &MenuContext, at: Point<Pixels>, cx: &App) -> Vec<MenuItem> {
    let own = context.bot == Some(message.author.id);
    let model = context.session.read(cx);
    let (can_publish, can_hide_embeds) = match (model.cache(), context.bot) {
        (Some(cache), Some(bot)) => (
            message_actions::can_publish(cache, message.channel_id, bot, message.author.id, message.flags),
            context.guild.is_none() && own || message_actions::can_hide_embeds(cache, message.channel_id, bot, message.author.id),
        ),
        _ => (false, false),
    };
    let text = match &message.body {
        Body::Text(text) => Some(text.clone()),
        Body::System(_) => None,
    };
    let is_text = text.is_some();
    let view = context.view.clone();
    let mut items = Vec::new();
    if !message.reactions.is_empty() {
        let (message, guild) = (message.clone(), context.guild);
        items.push(MenuItem::action("View Reactions", move |window, cx| {
            super::reactions_modal::open(message.channel_id, message.id, guild, None, window, cx);
        }).icon(IconName::FaceSlightlySmiling));
    }
    if context.can_react {
        let (view, message) = (view.clone(), message.clone());
        items.push(MenuItem::action("Add Reaction", move |_, cx| {
            let message = message.clone();
            view.update(cx, |_, cx| cx.emit(MessageAction::React(message, at))).ok();
        }).icon(IconName::FaceSlightlySmilingPlus));
    }
    items.push(MenuItem::Separator);
    // Laid-out messages have no text to edit, only their components.
    let laid_out = message.components.iter().any(|block| !matches!(block, botcord_core::components::Block::Row(_)));
    if own && is_text && !laid_out {
        let (view, message) = (view.clone(), message.clone());
        items.push(MenuItem::action("Edit Message", move |window, cx| {
            view.update(cx, |view, cx| view.start_edit(&message, window, cx)).ok();
        }).icon(IconName::Pencil));
    }
    // A webhook's message can be edited as it, if the bot can use it.
    if (own || (message.webhook && context.guild.is_some())) && is_text && message.poll.is_none() {
        let (store, message) = (context.store.clone(), message.clone());
        items.push(MenuItem::action("Edit with Builder", move |window, cx| {
            super::builder::edit(message.channel_id, message.id, store.clone(), window, cx);
        }).icon(IconName::LayoutDashboard));
    }
    if is_text && context.can_send {
        let (view, message) = (view.clone(), message.clone());
        items.push(MenuItem::action("Reply", move |_, cx| {
            let message = message.clone();
            view.update(cx, |_, cx| cx.emit(MessageAction::Reply(message))).ok();
        }).icon(IconName::Reply));
    }
    if is_text {
        let (message, guild) = (message.clone(), context.guild);
        items.push(MenuItem::action("Forward", move |window, cx| super::forward::open(message.clone(), guild, window, cx)).icon(IconName::Forward));
    }
    if context.can_thread && is_text && message.thread.is_none() {
        let (view, message) = (view.clone(), message.clone());
        items.push(MenuItem::action("Create Thread", move |_, cx| {
            let message = message.clone();
            view.update(cx, |_, cx| cx.emit(MessageAction::CreateThread(message))).ok();
        }).icon(IconName::MessageSquareText));
    }
    if is_text && (context.can_manage || context.guild.is_none()) {
        let (store, message) = (context.store.clone(), message.clone());
        let pin = !message.pinned;
        items.push(MenuItem::action(if pin { "Pin Message" } else { "Unpin Message" }, move |_, cx| {
            store.update(cx, |store, cx| store.pin(message.channel_id, message.id, pin, cx));
        }).icon(IconName::Pin));
    }
    if own && message.poll.as_ref().is_some_and(|poll| !poll.ended(jiff::Timestamp::now().as_second())) {
        let (store, message) = (context.store.clone(), message.clone());
        items.push(MenuItem::action("End Poll", move |_, cx| {
            store.update(cx, |store, cx| store.end_poll(message.channel_id, message.id, cx));
        }).icon(IconName::Vote));
    }
    if can_publish {
        let (session, message) = (context.session.clone(), message.clone());
        items.push(MenuItem::action("Publish", move |_, cx| {
            let Some(api) = session.read(cx).api() else { return };
            let request = session::runtime().spawn(message_actions::publish(&api, message.channel_id, message.id));
            cx.background_spawn(async move {
                if let Ok(Err(error)) = request.await {
                    tracing::warn!(%error, "couldn't publish the message");
                }
            })
            .detach();
        }).icon(IconName::Megaphone));
    }
    let hidden = message.flags & message_actions::SUPPRESS_EMBEDS != 0;
    if can_hide_embeds && is_text && (hidden || !message.embeds.is_empty()) {
        let (session, message) = (context.session.clone(), message.clone());
        items.push(MenuItem::action(if hidden { "Show Embeds" } else { "Remove Embeds" }, move |_, cx| {
            let Some(api) = session.read(cx).api() else { return };
            let request = session::runtime().spawn(message_actions::set_embeds_hidden(&api, message.channel_id, message.id, message.flags, !hidden));
            cx.background_spawn(async move {
                if let Ok(Err(error)) = request.await {
                    tracing::warn!(%error, "couldn't change the message's embeds");
                }
            })
            .detach();
        }).icon(IconName::EyeOff));
    }
    {
        let (session, message) = (context.session.clone(), message.clone());
        items.push(MenuItem::action("Mark Unread", move |_, cx| {
            session.update(cx, |session, cx| session.mark_unread(message.channel_id, message.id, cx));
        }).icon(IconName::BellDot));
    }
    items.push(MenuItem::Separator);
    if let Some(text) = text.filter(|text| !text.is_empty()) {
        items.push(MenuItem::copy("Copy Text", text));
    }
    let place = context.guild.map_or_else(|| "@me".to_owned(), |guild| guild.to_string());
    items.push(MenuItem::copy("Copy Message Link", format!("https://discord.com/channels/{place}/{}/{}", message.channel_id, message.id)).icon(IconName::ArrowUpRight));
    items.push(MenuItem::copy("Copy Message ID", message.id.to_string()).icon(IconName::IdCard));
    if own || context.can_manage {
        let (store, message) = (context.store.clone(), message.clone());
        items.push(MenuItem::Separator);
        {
            let view = view.clone();
            let message = message.clone();
            items.push(MenuItem::action("Delete Message", move |window, cx| {
                // Shift skips asking, as on the toolbar.
                if window.modifiers().shift {
                    store.update(cx, |store, cx| store.delete(message.channel_id, message.id, cx));
                } else {
                    let message = message.clone();
                    view.update(cx, |_, cx| cx.emit(MessageAction::Delete(message))).ok();
                }
            }).icon(IconName::Trash).danger());
        }
        if context.can_manage && context.guild.is_some() {
            let message = message.clone();
            items.push(MenuItem::action("Delete From Here", move |_, cx| {
                let message = message.clone();
                view.update(cx, |_, cx| cx.emit(MessageAction::DeleteFrom(message))).ok();
            }).icon(IconName::Trash).danger());
        }
    }
    items
}

/// The box a message is edited in, in place of its text.
fn edit_box(input: Entity<TextareaState>, view: WeakEntity<MessagesView>, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let link = |name: &'static str, text: &'static str| {
        div().id(name).text_color(c.link).cursor_pointer().hover(|this| this.underline()).child(text)
    };
    let cancel = {
        let view = view.clone();
        move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
            view.update(cx, |view, cx| view.end_edit(cx)).ok();
        }
    };
    let save = {
        let view = view.clone();
        move |_: &ClickEvent, window: &mut Window, cx: &mut App| {
            view.update(cx, |view, cx| view.save_edit(window, cx)).ok();
        }
    };
    div()
        .flex()
        .flex_col()
        .gap_1()
        .capture_key_down(move |event: &KeyDownEvent, _, cx| {
            if event.keystroke.key == "escape" {
                view.update(cx, |view, cx| view.end_edit(cx)).ok();
                cx.stop_propagation();
            }
        })
        .child(
            div()
                .px(px(4.))
                .py(px(9.))
                .rounded(px(8.))
                .bg(c.input)
                .border_1()
                .border_color(c.border)
                .child(Textarea::new(&input).appearance(false)),
        )
        .child(
            div()
                .flex()
                .gap_1()
                .text_size(px(12.))
                .text_color(c.text_muted)
                .child("escape to")
                .child(link("edit-cancel", "cancel").on_click(cancel))
                .child("• enter to")
                .child(link("edit-save", "save").on_click(save)),
        )
}

/// The line above a reply: who it answers and the start of what they said.
/// Clicking it scrolls to that message.
fn reply_line(reply: &ReplyPreview, message: &ChatMessage, context: &RowContext, cx: &App) -> impl IntoElement + use<> {
    let c = cx.colors();
    // The curve from above the author's picture to the line.
    let spine = div()
        .absolute()
        .left(px(AVATAR_CENTER) - px(GUTTER))
        .top(px(11.))
        .w(px(GUTTER) - px(AVATAR_CENTER) - px(4.))
        .h(px(9.))
        .border_l_2()
        .border_t_2()
        .rounded_tl(px(6.))
        .border_color(c.text_muted.opacity(0.4));
    let line = div()
        .id(("reply-line", message.id.get()))
        .relative()
        .h(px(REPLY_HEIGHT))
        .flex()
        .items_center()
        .gap_1()
        .text_size(px(13.))
        .text_color(c.text_muted)
        .child(spine);
    match reply {
        ReplyPreview::Message { id, author, text, has_attachments, mentions } => {
            let text = if text.is_empty() && *has_attachments {
                "Click to see attachment".to_owned()
            } else {
                plain_text(&botcord_core::markdown::plain(text), mentions, context, cx)
            };
            let (view, channel, original) = (context.view.clone(), message.channel_id, *id);
            let author_look = look(author, context.guild, &context.session, cx);
            line.cursor_pointer()
                .child(Avatar::new(author_look.avatar_url.clone(), author_look.name.clone(), author.id.get()).size(px(16.)))
                .child(
                    profile_link(div().id(("reply-author", message.id.get())), author.id, context)
                        .flex_none()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(author_look.color.unwrap_or(c.text))
                        .opacity(0.85)
                        .hover(|this| this.opacity(1.).underline())
                        .child(format!("@{}", author_look.name)),
                )
                .child(div().min_w_0().truncate().hover(|this| this.text_color(c.text)).child(text))
                .on_click(move |_, _, cx| {
                    view.update(cx, |view, cx| view.seek(channel, original, cx)).ok();
                })
        }
        ReplyPreview::Deleted => line
            .child(Icon::new(IconName::Reply).size(px(14.)))
            .child(div().italic().child("Original message was deleted")),
    }
}

/// "user used /ping" above a bot's answer to a command, drawn like a reply.
fn command_line(command: &UsedCommand, message: &ChatMessage, context: &RowContext, cx: &App) -> impl IntoElement + use<> {
    let c = cx.colors();
    let spine = div()
        .absolute()
        .left(px(AVATAR_CENTER) - px(GUTTER))
        .top(px(11.))
        .w(px(GUTTER) - px(AVATAR_CENTER) - px(4.))
        .h(px(9.))
        .border_l_2()
        .border_t_2()
        .rounded_tl(px(6.))
        .border_color(c.text_muted.opacity(0.4));
    let author = Author { id: command.user, name: command.user_name.clone(), avatar_url: command.avatar_url.clone(), bot: false, verified: false, flair: Default::default() };
    let user_look = look(&author, context.guild, &context.session, cx);
    let name = if command.slash { format!("/{}", command.name) } else { command.name.clone() };
    div()
        .id(("command-line", message.id.get()))
        .relative()
        .h(px(REPLY_HEIGHT))
        .flex()
        .items_center()
        .gap_1()
        .text_size(px(13.))
        .text_color(c.text_muted)
        .child(spine)
        .child(Avatar::new(user_look.avatar_url.clone(), user_look.name.clone(), command.user.get()).size(px(16.)))
        .child(
            profile_link(div().id(("command-user", message.id.get())), command.user, context)
                .flex_none()
                .font_weight(FontWeight::MEDIUM)
                .text_color(user_look.color.unwrap_or(c.text))
                .opacity(0.85)
                .hover(|this| this.opacity(1.).underline())
                .child(user_look.name),
        )
        .child("used")
        .child(div().flex_none().text_color(c.link).child(name))
}

/// A forwarded message inside the one that passed it on: a bar down its
/// left, "Forwarded", what it said, and where it came from.
fn forwarded(forward: &Forward, context: &RowContext, cx: &App) -> AnyElement {
    let c = cx.colors();
    let inner = &forward.message;
    let id = inner.id.get();
    let model = context.session.read(cx);
    let cache = model.cache();
    let channel = forward.channel.and_then(|channel| cache.and_then(|cache| cache.channel(channel)).map(|found| (channel, found.name.clone().unwrap_or_default(), found.guild_id)));
    let elsewhere = forward.guild.filter(|guild| Some(*guild) != context.guild);
    let place = match (&channel, elsewhere) {
        (Some((_, name, _)), None) => Some(format!("#{name}")),
        (_, Some(guild)) => Some(cache.and_then(|cache| cache.guild(guild).map(|guild| guild.name().to_owned())).unwrap_or_else(|| "Another server".into())),
        (None, None) if forward.guild.is_none() && forward.channel.is_some() => Some("Direct message".into()),
        _ => None,
    };
    let reachable = forward.channel.is_some_and(|channel| model.is_dm(channel)) || channel.is_some();
    let when = messages::format_timestamp(inner.timestamp, context.now, &context.tz);
    let nothing = matches!(&inner.body, Body::Text(text) if text.is_empty()) && inner.attachments.is_empty() && inner.embeds.is_empty() && inner.stickers.is_empty() && inner.components.is_empty();
    let source = forward.channel.zip(Some((forward.guild, forward.source)));
    let footer = div()
        .id(("forward-source", id))
        .flex()
        .items_center()
        .gap_1()
        .text_size(px(12.))
        .text_color(c.text_muted)
        .children(place.map(|place| div().when(reachable, |this| this.text_color(c.text_muted).font_weight(FontWeight::MEDIUM)).child(place)))
        .child(div().child("•"))
        .child(when)
        .when(reachable, |this| {
            this.cursor_pointer().hover(|this| this.text_color(c.text)).child(Icon::new(IconName::ChevronRight).size(px(12.))).on_click(move |_, _, cx| {
                let Some((channel, (guild, message))) = source else { return };
                if let Some(session) = cx.try_global::<crate::session::AppSession>().map(|session| session.0.clone()) {
                    session.update(cx, |session, cx| session.go_to(guild, channel, message, cx));
                }
            })
        });
    div()
        .flex()
        .gap_3()
        .max_w(px(560.))
        .child(div().flex_none().w(px(4.)).rounded(px(2.)).bg(c.text_muted.opacity(0.35)))
        .child(
            div()
                .flex()
                .flex_col()
                .gap_1()
                .min_w_0()
                .py(px(2.))
                .child(div().flex().items_center().gap_1().text_size(px(13.)).italic().text_color(c.text_muted).child(Icon::new(IconName::Forward).size(px(14.))).child("Forwarded"))
                .children(message_text(inner, context, cx))
                .when(nothing, |this| this.child(placeholder("No text to show".into(), cx)))
                .children(attachments::attachments(inner, context, cx))
                .children(inner.embeds.iter().enumerate().map(|(ix, embed)| attachments::embed(inner, ix, embed, context, cx)))
                .children(super::components::components(inner, context, cx))
                .children(stickers::stickers(inner, context, cx))
                .child(footer),
        )
        .into_any_element()
}

/// Message text with mentions written out as names, for one-line previews.
fn plain_text(text: &str, mentions: &[(Id<UserMarker>, String)], context: &RowContext, cx: &App) -> String {
    written_out(text, mentions, context.guild, &context.session, context.now, &context.tz, cx)
}

/// Like `plain_text`, for places outside the message list.
pub(super) fn written_out(
    text: &str,
    mentions: &[(Id<UserMarker>, String)],
    guild: Option<Id<GuildMarker>>,
    session: &Entity<SessionModel>,
    now: i64,
    tz: &TimeZone,
    cx: &App,
) -> String {
    let cache = session.read(cx).cache().cloned();
    let cache = cache.as_deref();
    let mut out = String::new();
    for segment in messages::segments(text) {
        match segment {
            Segment::Text(text) | Segment::Link(text) | Segment::Everyone(text) => out.push_str(text),
            Segment::MaskedLink { label, .. } => out.push_str(label),
            Segment::User(user) => {
                out.push('@');
                out.push_str(&user_name(user, mentions, guild, cache));
            }
            Segment::Role(role) => {
                let name = cache.and_then(|cache| cache.role(role)).map(|role| role.name.clone());
                out.push('@');
                out.push_str(name.as_deref().unwrap_or("deleted-role"));
            }
            Segment::Channel(channel) => {
                let name = cache.and_then(|cache| cache.channel(channel)).and_then(|channel| channel.name.clone());
                out.push('#');
                out.push_str(name.as_deref().unwrap_or("unknown"));
            }
            Segment::Emoji { name, .. } => out.push_str(&format!(":{name}:")),
            Segment::Timestamp { seconds, style } => {
                out.push_str(&messages::format_mention_timestamp(seconds, style, now, tz));
            }
            Segment::Command(name) => out.push_str(&format!("/{name}")),
        }
    }
    out
}

/// The message text with its links, or nothing for a message that is only
/// attachments.
fn message_text(message: &ChatMessage, context: &RowContext, cx: &App) -> Option<AnyElement> {
    let Body::Text(text) = &message.body else { return None };
    // A lone link to a picture shows as just the picture, like in Discord.
    let text = if embeds::only_picture_link(text, &message.embeds) { "" } else { text.as_str() };
    if text.is_empty() && !message.edited {
        return None;
    }
    Some(markdown::markdown(format!("text-{}", message.id).into(), text, &message.mentions, message.edited, context, cx))
}

/// How big custom emoji are fetched: Discord's big size, at 2x.
const EMOJI_SIZE: u16 = 96;

/// Plain text with its Unicode emoji drawn as Twemoji pictures.
pub(super) fn with_emoji(mut rich: RichText, text: &str) -> RichText {
    for piece in emoji::split(text) {
        rich = match piece {
            emoji::Piece::Text(text) => rich.text(text),
            emoji::Piece::Emoji(text) => match assets::twemoji(text) {
                Some(picture) => rich.emoji(picture),
                None => rich.text(text),
            },
        };
    }
    rich
}

/// Text with its links, mentions, emoji and timestamps, as in a message,
/// added to `rich` in the format it has.
pub(super) fn inline_text(
    mut rich: RichText,
    text: &str,
    mentions: &[(Id<UserMarker>, String)],
    context: &RowContext,
    cx: &App,
) -> RichText {
    let c = cx.colors();
    let cache = context.session.read(cx).cache().cloned();
    let cache = cache.as_deref();
    // Mentions look like Discord's: a tint of the accent, filled in on hover.
    let pill = HighlightStyle { color: Some(rgb(0xc9cdfb).into()), background_color: Some(c.accent.opacity(0.3)), ..Default::default() };
    let pill_hover = HighlightStyle { color: Some(gpui_kit::white()), background_color: Some(c.accent), ..Default::default() };
    for segment in messages::segments(text) {
        rich = match segment {
            Segment::Text(text) => with_emoji(rich, text),
            Segment::Link(url) => match link_chip(url, cache) {
                Some((label, guild, channel, message)) => {
                    let session = context.session.clone();
                    rich.action(&label, pill, pill_hover, Rc::new(move |_, _, cx| session.update(cx, |session, cx| session.go_to(guild, channel, message, cx))))
                }
                None => rich.link(url, url.to_owned()),
            },
            Segment::MaskedLink { label, url } => rich.link(label, url.to_owned()),
            Segment::User(user) => {
                let name = format!("@{}", user_name(user, mentions, context.guild, cache));
                match context.profile.clone() {
                    Some((popout, guild)) => rich.action(
                        &name,
                        pill,
                        pill_hover,
                        Rc::new(move |event, window, cx| {
                            let at = point(event.position().x + px(16.), event.position().y - px(20.));
                            popout.update(cx, |popout, cx| popout.open(guild, user, at, Side::Right, window, cx));
                        }),
                    ),
                    None => rich.span(&name, pill),
                }
            }
            Segment::Role(role) => match cache.and_then(|cache| cache.role(role)) {
                Some(role) => {
                    let name = format!("@{}", role.name);
                    match role.colors.primary_color {
                        0 => rich.span(&name, pill),
                        color => {
                            let color: Hsla = rgb(color).into();
                            rich.span(&name, HighlightStyle { color: Some(color), background_color: Some(color.opacity(0.1)), ..Default::default() })
                        }
                    }
                }
                None => rich.span("@deleted-role", pill),
            },
            Segment::Channel(channel) => {
                let found = cache.and_then(|cache| cache.channel(channel)).map(|channel| (channel.name.clone().unwrap_or_default(), channel.guild_id));
                match found {
                    Some((name, guild)) => {
                        let session = context.session.clone();
                        let open = Rc::new(move |_: &ClickEvent, _: &mut Window, cx: &mut App| {
                            session.update(cx, |session, cx| {
                                if let Some(guild) = guild {
                                    session.select_guild(guild, cx);
                                }
                                session.select_channel(channel, cx);
                            })
                        });
                        rich.action(&format!("#{name}"), pill, pill_hover, open)
                    }
                    None => rich.span("#unknown", pill),
                }
            }
            Segment::Everyone(text) => rich.span(text, pill),
            Segment::Emoji { id, animated, .. } => rich.emoji(messages::emoji_url(id, animated, EMOJI_SIZE)),
            Segment::Timestamp { seconds, style } => rich.span(
                &messages::format_mention_timestamp(seconds, style, context.now, &context.tz),
                HighlightStyle { background_color: Some(c.hover), ..Default::default() },
            ),
            Segment::Command(name) => rich.span(&format!("/{name}"), pill),
        };
    }
    rich
}

/// A link to a channel or message the bot can see, shown as Discord does:
/// "#general", or "#general › Message" for a message, with where it goes.
#[allow(clippy::type_complexity)]
fn link_chip(url: &str, cache: Option<&Cache>) -> Option<(String, Option<Id<GuildMarker>>, Id<ChannelMarker>, Option<Id<MessageMarker>>)> {
    let (guild, channel, message) = guilds::parse_link(url)?;
    let channel = Id::<ChannelMarker>::new_checked(channel)?;
    let found = cache?.channel(channel)?;
    if found.guild_id.map(|id| id.get()) != guild {
        return None;
    }
    let name = found.name.clone().unwrap_or_default();
    let label = if message.is_some() { format!("#{name} › Message") } else { format!("#{name}") };
    Some((label, found.guild_id, channel, message.and_then(Id::new_checked)))
}

/// What a mentioned user is called where the message is: their nickname,
/// their display name, or what Discord sent with the message.
fn user_name(user: Id<UserMarker>, mentions: &[(Id<UserMarker>, String)], guild: Option<Id<GuildMarker>>, cache: Option<&Cache>) -> String {
    let nick = guild.zip(cache).and_then(|(guild, cache)| cache.member(guild, user)?.nick().map(str::to_owned));
    let cached = || {
        let user = cache?.user(user)?;
        Some(user.global_name.clone().unwrap_or_else(|| user.name.clone()))
    };
    let sent = || mentions.iter().find(|(id, _)| *id == user).map(|(_, name)| name.clone());
    nick.or_else(cached).or_else(sent).unwrap_or_else(|| "unknown-user".to_owned())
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
fn send_failed(message: &ChatMessage, error: SharedString, store: Entity<MessageStore>, cx: &App) -> impl IntoElement {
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
    div().text_size(px(12.)).text_color(cx.colors().text_muted).child(text)
}

fn placeholder(text: String, cx: &App) -> impl IntoElement {
    div().text_size(px(13.)).italic().text_color(cx.colors().text_muted).child(text)
}

/// The bar along the bottom while reading older messages.
/// "You're viewing older messages", on top of the message box. `above_reply`
/// when the reply bar comes between them.
fn jump_to_present(above_reply: bool, cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id("jump-to-present")
        .h(px(32.))
        .pl_4()
        .pr_3()
        .flex()
        .items_center()
        .justify_between()
        .rounded_t(px(10.))
        .bg(if above_reply { c.card } else { c.sidebar })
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

#[cfg(test)]
mod tests {
    use super::time_left;

    #[test]
    fn time_left_shows_two_parts() {
        assert_eq!(time_left(59), "59s");
        assert_eq!(time_left(272), "4m 32s");
        assert_eq!(time_left(3600), "1h");
        assert_eq!(time_left(604_799), "6d 23h");
    }
}
