//! Message history for the channels the person has opened: fetched from
//! Discord when a channel opens or is scrolled to its top, and kept current
//! with live gateway events.

use std::{collections::HashMap, rc::Rc, sync::Arc};

use botcord_core::{
    messages::{self, Author, Body, ChatMessage, Reaction, ReactionEmoji, ReplyPreview, Sticker},
    embeds::{self, Attachment},
    polls::PollDraft,
    session::{self, Api, ApiError, ReplyTo, Upload},
};
use gpui_kit::*;
use twilight_model::{
    channel::Message,
    user::User,
    gateway::event::Event,
    id::{
        Id,
        marker::{ChannelMarker, MessageMarker, UserMarker},
    },
};

/// How many messages one request asks for; Discord allows up to 100.
const PAGE_SIZE: u16 = 50;
/// Pages asked for while looking for a message to jump to: as big as
/// Discord allows, and only so many before giving up.
const SEEK_PAGE_SIZE: u16 = 100;
const SEEK_PAGES: u32 = 40;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadStatus {
    Loading,
    Loaded,
    Failed(SharedString),
}

/// A message the person sent that Discord hasn't confirmed yet.
#[derive(Clone)]
/// A message about to be sent.
pub struct Outgoing {
    pub content: String,
    pub reply: Option<(ReplyTo, ReplyPreview)>,
    pub uploads: Vec<Upload>,
    pub stickers: Vec<Sticker>,
}

pub struct Pending {
    /// Shown like any other message; its id is the nonce, made from the
    /// time it was sent, so it sorts after everything already there.
    pub message: ChatMessage,
    pub content: String,
    pub reply: Option<ReplyTo>,
    pub uploads: Vec<Upload>,
    pub stickers: Vec<Sticker>,
    /// Why sending failed, if it did.
    pub error: Option<SharedString>,
}

/// What is known of one channel's messages.
pub struct History {
    /// Oldest first. Ids grow with time, so this is also sorted by id.
    pub messages: Vec<ChatMessage>,
    pub status: LoadStatus,
    /// Whether the first message of the channel has been fetched.
    pub reached_start: bool,
    pub loading_older: bool,
    /// Why the last attempt to fetch older messages failed.
    pub older_error: Option<SharedString>,
    /// Sent messages on their way, oldest first.
    pub pending: Vec<Pending>,
    /// Why the last edit or delete didn't go through, until dismissed.
    pub action_error: Option<SharedString>,
    /// A message being looked for, loading older pages until it's held.
    pub seeking: Option<Id<MessageMarker>>,
    seek_pages: u32,
}

impl History {
    fn message_mut(&mut self, id: Id<MessageMarker>) -> Option<&mut ChatMessage> {
        let ix = self.messages.binary_search_by_key(&id, |m| m.id).ok()?;
        self.messages.get_mut(ix)
    }

    fn new() -> Self {
        Self {
            messages: Vec::new(),
            status: LoadStatus::Loading,
            reached_start: false,
            loading_older: false,
            older_error: None,
            pending: Vec::new(),
            action_error: None,
            seeking: None,
            seek_pages: 0,
        }
    }

    fn take_pending(&mut self, nonce: u64) -> Option<Pending> {
        let index = self.pending.iter().position(|p| p.message.id.get() == nonce)?;
        Some(self.pending.remove(index))
    }

    /// Adds or replaces a message, keeping the list in order.
    fn upsert(&mut self, message: ChatMessage) {
        match self.messages.binary_search_by_key(&message.id, |m| m.id) {
            Ok(index) => self.messages[index] = message,
            Err(index) => self.messages.insert(index, message),
        }
    }

    fn remove(&mut self, id: Id<MessageMarker>) -> bool {
        match self.messages.binary_search_by_key(&id, |m| m.id) {
            Ok(index) => {
                self.messages.remove(index);
                true
            }
            Err(_) => false,
        }
    }

    /// Merges a fetched page, newest first as Discord sends it.
    fn merge(&mut self, page: Vec<Message>) {
        for message in page.iter().rev() {
            self.upsert(ChatMessage::from_message(message));
        }
    }
}

/// Sent with the channel whose messages changed.
pub struct HistoryChanged(pub Id<ChannelMarker>);

#[derive(Default)]
pub struct MessageStore {
    api: Option<Arc<dyn Api>>,
    /// Bumped whenever the session changes, so answers to requests made for
    /// an earlier one are dropped.
    generation: u64,
    channels: HashMap<Id<ChannelMarker>, History>,
    /// How many messages were sent, to tell apart nonces made in the same
    /// millisecond.
    sent: u64,
    /// Single messages fetched to preview threads and forum posts; `None`
    /// while on the way, or if Discord wouldn't give them.
    previews: HashMap<Id<MessageMarker>, Option<Rc<ChatMessage>>>,
    /// The newest message seen in each channel this session.
    latest: HashMap<Id<ChannelMarker>, Rc<ChatMessage>>,
    /// Who reacted with what, fetched when someone asks.
    reactors: HashMap<(Id<MessageMarker>, ReactionEmoji), Reactors>,
}

/// The people behind one reaction, as far as they've been fetched.
#[derive(Default)]
pub struct Reactors {
    pub users: Vec<User>,
    pub loading: bool,
    /// Whether every page has been fetched.
    pub done: bool,
    pub error: Option<SharedString>,
}

/// How many pages of 100 reactors are fetched at most.
const REACTOR_PAGES: usize = 10;

const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;

impl EventEmitter<HistoryChanged> for MessageStore {}

/// Messages Discord wouldn't delete, and why.
type Refused = (Vec<Id<MessageMarker>>, ApiError);

impl MessageStore {
    /// Starts over for a new session, or for none.
    pub fn reset(&mut self, api: Option<Arc<dyn Api>>) {
        self.api = api;
        self.generation += 1;
        self.channels.clear();
        self.previews.clear();
        self.latest.clear();
        self.reactors.clear();
    }

    pub fn reactors(&self, message: Id<MessageMarker>, emoji: &ReactionEmoji) -> Option<&Reactors> {
        self.reactors.get(&(message, emoji.clone()))
    }

    /// Fetches who reacted with `emoji`: the first page for a tooltip, or
    /// with `all`, every page (up to a thousand people) for the list.
    pub fn load_reactors(&mut self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, emoji: ReactionEmoji, all: bool, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let key = (message, emoji.clone());
        let entry = self.reactors.entry(key.clone()).or_default();
        if entry.loading || entry.done || (!all && (!entry.users.is_empty() || entry.error.is_some())) {
            return;
        }
        entry.loading = true;
        entry.error = None;
        let after = entry.users.last().map(|user| user.id);
        let have = entry.users.len();
        let generation = self.generation;
        let request = session::runtime().spawn(api.reaction_users(channel, message, emoji.clone(), after));
        cx.spawn(async move |this, cx| {
            let result = match request.await {
                Ok(result) => result,
                Err(error) => Err(ApiError::Network(error.to_string())),
            };
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                // Dropped while on the way, because the reactions changed.
                let Some(entry) = this.reactors.get_mut(&key) else { return };
                if entry.users.len() != have {
                    return;
                }
                entry.loading = false;
                match result {
                    Ok(users) => {
                        entry.done = users.len() < 100 || have + users.len() >= REACTOR_PAGES * 100;
                        entry.users.extend(users);
                    }
                    Err(error) => {
                        tracing::warn!(%error, %channel, "could not load who reacted");
                        entry.error = Some(format!("Couldn't load who reacted: {error}").into());
                    }
                }
                let more = all && !entry.done && entry.error.is_none();
                cx.emit(HistoryChanged(channel));
                if more {
                    this.load_reactors(channel, message, emoji, true, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    /// A message to preview, from what's loaded, else fetched once.
    /// Starts a channel that was just made, so it has no history to fetch.
    pub fn start_empty(&mut self, channel: Id<ChannelMarker>) {
        self.channels.entry(channel).or_insert_with(|| History { status: LoadStatus::Loaded, reached_start: true, ..History::new() });
    }

    pub fn preview(&mut self, channel: Id<ChannelMarker>, id: Id<MessageMarker>, cx: &mut Context<Self>) -> Option<Rc<ChatMessage>> {
        if let Some(latest) = self.latest.get(&channel).filter(|latest| latest.id == id) {
            return Some(latest.clone());
        }
        if let Some(history) = self.channels.get(&channel)
            && let Ok(ix) = history.messages.binary_search_by_key(&id, |m| m.id)
        {
            return Some(Rc::new(history.messages[ix].clone()));
        }
        if let Some(preview) = self.previews.get(&id) {
            return preview.clone();
        }
        let api = self.api.clone()?;
        self.previews.insert(id, None);
        let generation = self.generation;
        let request = session::runtime().spawn(api.message(channel, id));
        cx.spawn(async move |this, cx| {
            let message = match request.await {
                Ok(Ok(message)) => Some(Rc::new(ChatMessage::from_message(&message))),
                Ok(Err(error)) => {
                    tracing::debug!(%error, %channel, "couldn't fetch a message to preview");
                    None
                }
                Err(_) => None,
            };
            this.update(cx, |this, cx| {
                if this.generation == generation && message.is_some() {
                    this.previews.insert(id, message);
                    cx.emit(HistoryChanged(channel));
                }
            })
            .ok();
        })
        .detach();
        None
    }

    /// A message to preview if it's at hand, without fetching it.
    pub fn peek(&self, channel: Id<ChannelMarker>, id: Id<MessageMarker>) -> Option<Rc<ChatMessage>> {
        if let Some(latest) = self.latest.get(&channel).filter(|latest| latest.id == id) {
            return Some(latest.clone());
        }
        if let Some(history) = self.channels.get(&channel)
            && let Ok(ix) = history.messages.binary_search_by_key(&id, |m| m.id)
        {
            return Some(Rc::new(history.messages[ix].clone()));
        }
        self.previews.get(&id).cloned().flatten()
    }

    /// The newest message in a channel, if one is known: seen live, or
    /// loaded with its history.
    pub fn latest(&self, channel: Id<ChannelMarker>) -> Option<Rc<ChatMessage>> {
        let loaded = self.channels.get(&channel).and_then(|history| history.messages.last());
        match (self.latest.get(&channel), loaded) {
            (Some(latest), Some(loaded)) if loaded.id > latest.id => Some(Rc::new(loaded.clone())),
            (Some(latest), _) => Some(latest.clone()),
            (None, loaded) => loaded.cloned().map(Rc::new),
        }
    }

    pub fn history(&self, channel: Id<ChannelMarker>) -> Option<&History> {
        self.channels.get(&channel)
    }

    /// Fetches the latest messages of a channel the first time it opens, or
    /// again if that failed.
    pub fn open(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        // A history is only ever Loading while its first page is on the way.
        if let Some(history) = self.channels.get_mut(&channel) {
            if !matches!(history.status, LoadStatus::Failed(_)) {
                return;
            }
            history.status = LoadStatus::Loading;
        } else {
            self.channels.insert(channel, History::new());
        }
        cx.emit(HistoryChanged(channel));
        self.fetch(channel, None, PAGE_SIZE, cx);
    }

    /// Sends a message, showing it right away while Discord confirms it.
    pub fn send(&mut self, channel: Id<ChannelMarker>, author: Author, outgoing: Outgoing, cx: &mut Context<Self>) {
        let Outgoing { content, reply, uploads, stickers } = outgoing;
        let Some(history) = self.channels.get_mut(&channel) else { return };
        let now = messages::now_micros();
        // A snowflake for now, as Discord makes them, so it sorts like one.
        let nonce = (((now / 1000) as u64).saturating_sub(DISCORD_EPOCH_MS) << 22) | (self.sent & 0xfff);
        self.sent += 1;
        let message = ChatMessage {
            id: Id::new(nonce.max(1)),
            channel_id: channel,
            author,
            body: Body::Text(content.clone()),
            timestamp: now,
            edited: false,
            is_reply: reply.is_some(),
            reply: reply.as_ref().map(|(_, preview)| Box::new(preview.clone())),
            // Shown as cards while they upload.
            attachments: uploads
                .iter()
                .map(|upload| {
                    let name = upload.sent_name();
                    Attachment {
                        kind: embeds::file_kind(None, &name),
                        name,
                        url: String::new(),
                        proxy_url: String::new(),
                        size: upload.bytes.len() as u64,
                        width: None,
                        height: None,
                        spoiler: upload.spoiler,
                        description: None,
                        voice: None,
                    }
                })
                .collect(),
            embeds: Vec::new(),
            stickers: stickers.clone(),
            reactions: Vec::new(),
            mention_everyone: false,
            mention_roles: Vec::new(),
            mentions: Vec::new(),
            thread: None,
            pinned: false,
            components: Vec::new(),
            webhook: false,
            system: Vec::new(),
            forward: None,
            command: None,
            flags: 0,
            poll: None,
        };
        let reply = reply.map(|(reply, _)| reply);
        history.pending.push(Pending { message, content, reply, uploads, stickers, error: None });
        cx.emit(HistoryChanged(channel));
        self.post(channel, nonce, cx);
    }

    /// Tries a failed message again.
    pub fn retry(&mut self, channel: Id<ChannelMarker>, nonce: u64, cx: &mut Context<Self>) {
        let Some(history) = self.channels.get_mut(&channel) else { return };
        let Some(pending) = history.pending.iter_mut().find(|p| p.message.id.get() == nonce) else { return };
        if pending.error.take().is_none() {
            return;
        }
        cx.emit(HistoryChanged(channel));
        self.post(channel, nonce, cx);
    }

    /// Forgets a message that failed to send.
    pub fn discard(&mut self, channel: Id<ChannelMarker>, nonce: u64, cx: &mut Context<Self>) {
        if let Some(history) = self.channels.get_mut(&channel)
            && history.take_pending(nonce).is_some()
        {
            cx.emit(HistoryChanged(channel));
        }
    }

    fn post(&mut self, channel: Id<ChannelMarker>, nonce: u64, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(content) = self
            .channels
            .get(&channel)
            .and_then(|history| history.pending.iter().find(|p| p.message.id.get() == nonce))
            .map(|pending| {
                let stickers = pending.stickers.iter().map(|sticker| Id::new(sticker.id)).collect();
                (pending.content.clone(), pending.reply, pending.uploads.clone(), stickers)
            })
        else {
            return;
        };
        let (content, reply, uploads, stickers) = content;
        let generation = self.generation;
        if !uploads.is_empty() {
            // Redraws now and then so the progress bar moves.
            cx.spawn(async move |this, cx| loop {
                cx.background_executor().timer(std::time::Duration::from_millis(100)).await;
                let going = this
                    .update(cx, |this, cx| {
                        let going = this
                            .channels
                            .get(&channel)
                            .and_then(|history| history.pending.iter().find(|p| p.message.id.get() == nonce))
                            .is_some_and(|pending| pending.error.is_none());
                        if going {
                            cx.notify();
                        }
                        going
                    })
                    .unwrap_or(false);
                if !going {
                    break;
                }
            })
            .detach();
        }
        let request = session::runtime().spawn(api.create_message(channel, content, nonce, reply, uploads, stickers));
        cx.spawn(async move |this, cx| {
            let result = match request.await {
                Ok(result) => result,
                Err(error) => Err(ApiError::Network(error.to_string())),
            };
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                let Some(history) = this.channels.get_mut(&channel) else { return };
                match result {
                    Ok(message) => {
                        history.take_pending(nonce);
                        history.upsert(ChatMessage::from_message(&message));
                    }
                    Err(error) => {
                        tracing::warn!(%error, %channel, "could not send a message");
                        let text = match error {
                            ApiError::Forbidden => "The bot doesn't have permission to send messages here.".into(),
                            error => error.to_string(),
                        };
                        if let Some(pending) = history.pending.iter_mut().find(|p| p.message.id.get() == nonce) {
                            pending.error = Some(text.into());
                        }
                    }
                }
                cx.emit(HistoryChanged(channel));
            })
            .ok();
        })
        .detach();
    }

    /// Changes what one of the bot's messages says, showing it at once and
    /// putting it back if Discord refuses.
    pub fn edit(&mut self, channel: Id<ChannelMarker>, id: Id<MessageMarker>, content: String, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(history) = self.channels.get_mut(&channel) else { return };
        let Ok(index) = history.messages.binary_search_by_key(&id, |m| m.id) else { return };
        let before = history.messages[index].clone();
        if before.body == Body::Text(content.clone()) {
            return;
        }
        let message = &mut history.messages[index];
        message.body = Body::Text(content.clone());
        message.edited = true;
        history.action_error = None;
        cx.emit(HistoryChanged(channel));
        let request = session::runtime().spawn(api.edit_message(channel, id, content));
        self.after(channel, request, move |history, result| match result {
            Ok(message) => {
                if history.messages.binary_search_by_key(&id, |m| m.id).is_ok() {
                    history.upsert(ChatMessage::from_message(&message));
                }
            }
            Err(error) => {
                tracing::warn!(%error, %channel, "could not edit a message");
                if let Ok(index) = history.messages.binary_search_by_key(&id, |m| m.id) {
                    history.messages[index] = before;
                }
                history.action_error = Some(format!("Couldn't edit the message: {error}").into());
            }
        }, cx);
    }

    /// Deletes several messages, taking them away at once. Those under two
    /// weeks old go 100 at a time; Discord only deletes older ones one by
    /// one. Any it refuses come back.
    pub fn delete_many(&mut self, channel: Id<ChannelMarker>, ids: Vec<Id<MessageMarker>>, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(history) = self.channels.get_mut(&channel) else { return };
        let removed: Vec<ChatMessage> = ids.iter().filter_map(|id| history.messages.binary_search_by_key(id, |m| m.id).ok().map(|ix| history.messages.remove(ix))).collect();
        history.action_error = None;
        cx.emit(HistoryChanged(channel));
        // Discord's cutoff, with an hour to spare.
        let cutoff = messages::now_micros() - (14 * 86_400 - 3600) * 1_000_000;
        let (recent, old): (Vec<_>, Vec<_>) = ids.into_iter().partition(|id| messages::snowflake_micros(id.get()) > cutoff);
        let request = session::runtime().spawn(async move {
            let mut failed = Vec::new();
            let mut first_error = None;
            for chunk in recent.chunks(100) {
                let result = match chunk {
                    [one] => api.delete_message(channel, *one).await,
                    many => api.delete_messages(channel, many.to_vec()).await,
                };
                if let Err(error) = result {
                    failed.extend_from_slice(chunk);
                    first_error.get_or_insert(error);
                }
            }
            for id in old {
                if let Err(error) = api.delete_message(channel, id).await {
                    failed.push(id);
                    first_error.get_or_insert(error);
                }
            }
            Ok(first_error.map(|error| (failed, error)))
        });
        self.after(channel, request, move |history, result: Result<Option<Refused>, ApiError>| {
            let Ok(Some((failed, error))) = result else { return };
            tracing::warn!(%error, %channel, count = failed.len(), "could not delete some messages");
            for message in removed.into_iter().filter(|message| failed.contains(&message.id)) {
                history.upsert(message);
            }
            let text = match error {
                ApiError::Forbidden => "The bot doesn't have permission to delete those messages.".to_owned(),
                error => format!("Couldn't delete {} of the messages: {error}", failed.len()),
            };
            history.action_error = Some(text.into());
        }, cx);
    }

    /// Deletes a message, taking it away at once and putting it back if
    /// Discord refuses.
    pub fn delete(&mut self, channel: Id<ChannelMarker>, id: Id<MessageMarker>, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(history) = self.channels.get_mut(&channel) else { return };
        let Ok(index) = history.messages.binary_search_by_key(&id, |m| m.id) else { return };
        let removed = history.messages.remove(index);
        history.action_error = None;
        cx.emit(HistoryChanged(channel));
        let request = session::runtime().spawn(api.delete_message(channel, id));
        self.after(channel, request, move |history, result| {
            if let Err(error) = result {
                tracing::warn!(%error, %channel, "could not delete a message");
                let text = match error {
                    ApiError::Forbidden => "The bot doesn't have permission to delete that message.".into(),
                    error => format!("Couldn't delete the message: {error}"),
                };
                history.upsert(removed);
                history.action_error = Some(text.into());
            }
        }, cx);
    }

    /// Reacts as the bot, or takes its reaction back, showing it straight
    /// away and undoing it if Discord says no.
    pub fn react(&mut self, channel: Id<ChannelMarker>, id: Id<MessageMarker>, emoji: ReactionEmoji, add: bool, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(history) = self.channels.get_mut(&channel) else { return };
        let Some(message) = history.message_mut(id) else { return };
        messages::react(&mut message.reactions, &emoji, add, true);
        history.action_error = None;
        cx.emit(HistoryChanged(channel));
        let request = session::runtime().spawn(api.react(channel, id, emoji.clone(), add));
        self.after(channel, request, move |history, result| {
            if let Err(error) = result {
                tracing::warn!(%error, %channel, "could not react");
                if let Some(message) = history.message_mut(id) {
                    messages::react(&mut message.reactions, &emoji, !add, true);
                }
                let text = match error {
                    ApiError::Forbidden => "The bot doesn't have permission to react here.".into(),
                    error => format!("Couldn't react: {error}"),
                };
                history.action_error = Some(text.into());
            }
        }, cx);
    }

    /// Pins or unpins a message. Discord sends no update for it, so it's
    /// marked here.
    /// Posts a poll. It shows up when the gateway sends it back.
    pub fn send_poll(&mut self, channel: Id<ChannelMarker>, draft: PollDraft, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        if let Some(history) = self.channels.get_mut(&channel) {
            history.action_error = None;
        }
        let request = session::runtime().spawn(api.create_poll(channel, draft));
        self.after(channel, request, move |history, result| match result {
            Ok(message) => history.upsert(ChatMessage::from_message(&message)),
            Err(error) => {
                tracing::warn!(%error, %channel, "could not post a poll");
                let text = match error {
                    ApiError::Forbidden => "The bot doesn't have permission to post polls here.".into(),
                    error => format!("Couldn't post the poll: {error}"),
                };
                history.action_error = Some(text.into());
            }
        }, cx);
    }

    /// Shows a message the bot just sent or changed some other way, like
    /// from the message builder, before the gateway says so.
    pub fn put(&mut self, message: &twilight_model::channel::Message, cx: &mut Context<Self>) {
        let channel = message.channel_id;
        let Some(history) = self.channels.get_mut(&channel) else { return };
        history.upsert(ChatMessage::from_message(message));
        cx.emit(HistoryChanged(channel));
    }

    /// Ends one of the bot's polls early.
    pub fn end_poll(&mut self, channel: Id<ChannelMarker>, id: Id<MessageMarker>, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        if let Some(history) = self.channels.get_mut(&channel) {
            history.action_error = None;
        }
        let request = session::runtime().spawn(api.end_poll(channel, id));
        self.after(channel, request, move |history, result| match result {
            Ok(message) => history.upsert(ChatMessage::from_message(&message)),
            Err(error) => {
                tracing::warn!(%error, %channel, "could not end a poll");
                history.action_error = Some(format!("Couldn't end the poll: {error}").into());
            }
        }, cx);
    }

    pub fn pin(&mut self, channel: Id<ChannelMarker>, id: Id<MessageMarker>, pin: bool, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let Some(history) = self.channels.get_mut(&channel) else { return };
        let Some(message) = history.message_mut(id) else { return };
        message.pinned = pin;
        history.action_error = None;
        cx.emit(HistoryChanged(channel));
        let request = session::runtime().spawn(api.pin(channel, id, pin));
        self.after(channel, request, move |history, result| {
            if let Err(error) = result {
                tracing::warn!(%error, %channel, "could not pin a message");
                if let Some(message) = history.message_mut(id) {
                    message.pinned = !pin;
                }
                let text = match error {
                    ApiError::Forbidden => "The bot doesn't have permission to pin messages here.".into(),
                    error => format!("Couldn't {} the message: {error}", if pin { "pin" } else { "unpin" }),
                };
                history.action_error = Some(text.into());
            }
        }, cx);
    }

    pub fn dismiss_error(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        if let Some(history) = self.channels.get_mut(&channel)
            && history.action_error.take().is_some()
        {
            cx.emit(HistoryChanged(channel));
        }
    }

    /// Runs `done` on the channel's history when a request answers, if the
    /// session it was made in is still the current one.
    fn after<T: Send + 'static>(
        &self,
        channel: Id<ChannelMarker>,
        request: impl Future<Output = Result<Result<T, ApiError>, impl std::fmt::Display>> + 'static,
        done: impl FnOnce(&mut History, Result<T, ApiError>) + 'static,
        cx: &mut Context<Self>,
    ) {
        let generation = self.generation;
        cx.spawn(async move |this, cx| {
            let result = match request.await {
                Ok(result) => result,
                Err(error) => Err(ApiError::Network(error.to_string())),
            };
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                let Some(history) = this.channels.get_mut(&channel) else { return };
                done(history, result);
                cx.emit(HistoryChanged(channel));
            })
            .ok();
        })
        .detach();
    }

    /// Fetches the page before the oldest message held, if there is one.
    pub fn load_older(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        let Some(history) = self.channels.get_mut(&channel) else { return };
        if history.status != LoadStatus::Loaded || history.reached_start || history.loading_older {
            return;
        }
        let Some(oldest) = history.messages.first().map(|m| m.id) else { return };
        history.loading_older = true;
        history.older_error = None;
        cx.emit(HistoryChanged(channel));
        self.fetch(channel, Some(oldest), PAGE_SIZE, cx);
    }

    /// Loads older messages until `target` is held, to jump to it. The
    /// channel should be open.
    pub fn seek(&mut self, channel: Id<ChannelMarker>, target: Id<MessageMarker>, cx: &mut Context<Self>) {
        let Some(history) = self.channels.get_mut(&channel) else { return };
        history.seeking = Some(target);
        history.seek_pages = 0;
        self.continue_seek(channel, cx);
    }

    fn continue_seek(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        let Some(history) = self.channels.get_mut(&channel) else { return };
        let Some(target) = history.seeking else { return };
        // Waits for the first page, or the page on its way.
        if history.status != LoadStatus::Loaded || history.loading_older {
            return;
        }
        let oldest = history.messages.first().map(|message| message.id);
        if history.reached_start || oldest.is_none_or(|oldest| oldest <= target) {
            history.seeking = None;
            if history.message_mut(target).is_none() {
                history.action_error = Some("That message was deleted, or the bot can't see it.".into());
            }
            cx.emit(HistoryChanged(channel));
            return;
        }
        if history.seek_pages >= SEEK_PAGES || history.older_error.is_some() {
            history.seeking = None;
            history.action_error = Some("That message is too far back to jump to.".into());
            cx.emit(HistoryChanged(channel));
            return;
        }
        history.seek_pages += 1;
        history.loading_older = true;
        cx.emit(HistoryChanged(channel));
        self.fetch(channel, oldest, SEEK_PAGE_SIZE, cx);
    }

    fn fetch(&mut self, channel: Id<ChannelMarker>, before: Option<Id<MessageMarker>>, limit: u16, cx: &mut Context<Self>) {
        let Some(api) = self.api.clone() else { return };
        let generation = self.generation;
        let request = session::runtime().spawn(api.channel_messages(channel, before, limit));
        cx.spawn(async move |this, cx| {
            let result = match request.await {
                Ok(result) => result,
                Err(error) => Err(ApiError::Network(error.to_string())),
            };
            this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.fetched(channel, before.is_some(), limit, result, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    fn fetched(
        &mut self,
        channel: Id<ChannelMarker>,
        older: bool,
        limit: u16,
        result: Result<Vec<Message>, ApiError>,
        cx: &mut Context<Self>,
    ) {
        let Some(history) = self.channels.get_mut(&channel) else { return };
        match result {
            Ok(page) => {
                if page.len() < usize::from(limit) {
                    history.reached_start = true;
                }
                history.merge(page);
                if older {
                    history.loading_older = false;
                } else {
                    history.status = LoadStatus::Loaded;
                }
            }
            Err(error) => {
                tracing::warn!(%error, %channel, "could not fetch messages");
                if older {
                    history.loading_older = false;
                    history.older_error = Some(error.to_string().into());
                } else {
                    let text = match error {
                        ApiError::Forbidden => {
                            "The bot doesn't have permission to read this channel's message history.".into()
                        }
                        error => error.to_string(),
                    };
                    history.status = LoadStatus::Failed(text.into());
                }
            }
        }
        cx.emit(HistoryChanged(channel));
        self.continue_seek(channel, cx);
    }

    /// Applies a live event to the channels already open. Messages in other
    /// channels are fetched when those open. `me` is the bot, whose own
    /// reactions are already shown.
    /// Counts a poll vote on a message that's held, telling whether it was.
    fn poll_vote(&mut self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, answer: u8, add: bool) -> bool {
        let latest = self.latest.get(&channel).filter(|latest| latest.id == message).map(|latest| {
            let mut latest = (**latest).clone();
            if let Some(poll) = &mut latest.poll {
                poll.vote(answer, add);
            }
            Rc::new(latest)
        });
        if let Some(latest) = latest {
            self.latest.insert(channel, latest);
        }
        let Some(history) = self.channels.get_mut(&channel) else { return false };
        let Ok(ix) = history.messages.binary_search_by_key(&message, |m| m.id) else { return false };
        let Some(poll) = &mut history.messages[ix].poll else { return false };
        poll.vote(answer, add);
        true
    }

    pub fn handle(&mut self, event: &Event, me: Option<Id<UserMarker>>, cx: &mut Context<Self>) {
        let reaction = |history: &mut History, message: Id<MessageMarker>, change: &dyn Fn(&mut Vec<Reaction>)| -> bool {
            match history.message_mut(message) {
                Some(message) => {
                    change(&mut message.reactions);
                    true
                }
                None => false,
            }
        };
        let channel = match event {
            Event::ReactionAdd(_) | Event::ReactionRemove(_) => {
                let (add, added) = match event {
                    Event::ReactionAdd(add) => (&add.0, true),
                    Event::ReactionRemove(remove) => (&remove.0, false),
                    _ => return,
                };
                let Some(history) = self.channels.get_mut(&add.channel_id) else { return };
                let emoji = ReactionEmoji::from_discord(&add.emoji);
                let mine = Some(add.user_id) == me;
                self.reactors.remove(&(add.message_id, emoji.clone()));
                if !reaction(history, add.message_id, &|reactions| messages::react(reactions, &emoji, added, mine)) {
                    return;
                }
                add.channel_id
            }
            Event::ReactionRemoveAll(removed) => {
                let Some(history) = self.channels.get_mut(&removed.channel_id) else { return };
                self.reactors.retain(|(message, _), _| *message != removed.message_id);
                if !reaction(history, removed.message_id, &|reactions| reactions.clear()) {
                    return;
                }
                removed.channel_id
            }
            Event::ReactionRemoveEmoji(removed) => {
                let Some(history) = self.channels.get_mut(&removed.channel_id) else { return };
                let emoji = ReactionEmoji::from_discord(&removed.emoji);
                self.reactors.remove(&(removed.message_id, emoji.clone()));
                if !reaction(history, removed.message_id, &|reactions| reactions.retain(|reaction| reaction.emoji != emoji)) {
                    return;
                }
                removed.channel_id
            }
            Event::MessageCreate(create) => {
                let message = ChatMessage::from_message(&create.message);
                self.latest.insert(create.message.channel_id, Rc::new(message.clone()));
                let Some(history) = self.channels.get_mut(&create.message.channel_id) else {
                    // Thread previews show the newest message.
                    cx.emit(HistoryChanged(create.message.channel_id));
                    return;
                };
                // Our own message can arrive here before the reply to sending
                // it does; it replaces the copy shown while sending.
                if let Some(index) = history.pending.iter().position(|p| {
                    p.error.is_none() && p.message.author.id == message.author.id && p.content == create.message.content
                }) {
                    history.pending.remove(index);
                }
                history.upsert(message);
                create.message.channel_id
            }
            Event::MessageUpdate(update) => {
                let Some(history) = self.channels.get_mut(&update.0.channel_id) else { return };
                // Only replace what is held: an edit of an older message can
                // arrive for one that was never fetched.
                if history.messages.binary_search_by_key(&update.0.id, |m| m.id).is_err() {
                    return;
                }
                history.upsert(ChatMessage::from_message(&update.0));
                update.0.channel_id
            }
            Event::MessageDelete(delete) => {
                let Some(history) = self.channels.get_mut(&delete.channel_id) else { return };
                if !history.remove(delete.id) {
                    return;
                }
                delete.channel_id
            }
            Event::MessagePollVoteAdd(vote) => {
                if !self.poll_vote(vote.channel_id, vote.message_id, vote.answer_id, true) {
                    return;
                }
                vote.channel_id
            }
            Event::MessagePollVoteRemove(vote) => {
                if !self.poll_vote(vote.channel_id, vote.message_id, vote.answer_id, false) {
                    return;
                }
                vote.channel_id
            }
            Event::MessageDeleteBulk(delete) => {
                let Some(history) = self.channels.get_mut(&delete.channel_id) else { return };
                let mut removed = false;
                for id in &delete.ids {
                    removed |= history.remove(*id);
                }
                if !removed {
                    return;
                }
                delete.channel_id
            }
            _ => return,
        };
        cx.emit(HistoryChanged(channel));
    }
}

#[cfg(test)]
mod tests {
    use botcord_core::messages::{Author, Body, ChatMessage};
    use twilight_model::id::Id;

    use super::History;

    fn message(id: u64, text: &str) -> ChatMessage {
        ChatMessage {
            id: Id::new(id),
            channel_id: Id::new(1),
            author: Author { id: Id::new(1), name: "someone".into(), avatar_url: String::new(), bot: false, verified: false, flair: Default::default() },
            body: Body::Text(text.into()),
            timestamp: 0,
            edited: false,
            is_reply: false,
            reply: None,
            attachments: Vec::new(),
            embeds: Vec::new(),
            stickers: Vec::new(),
            reactions: Vec::new(),
            mention_everyone: false,
            mention_roles: Vec::new(),
            mentions: Vec::new(),
            thread: None,
            pinned: false,
            components: Vec::new(),
            webhook: false,
            system: Vec::new(),
            forward: None,
            command: None,
            flags: 0,
            poll: None,
        }
    }

    fn ids(history: &History) -> Vec<u64> {
        history.messages.iter().map(|m| m.id.get()).collect()
    }

    #[test]
    fn keeps_messages_in_order_and_replaces_by_id() {
        let mut history = History::new();
        for id in [5, 2, 9, 7] {
            history.upsert(message(id, "hi"));
        }
        assert_eq!(ids(&history), [2, 5, 7, 9]);

        history.upsert(message(7, "edited"));
        assert_eq!(ids(&history), [2, 5, 7, 9]);
        assert_eq!(history.messages[2].body, Body::Text("edited".into()));

        assert!(history.remove(Id::new(5)));
        assert!(!history.remove(Id::new(5)));
        assert_eq!(ids(&history), [2, 7, 9]);
    }
}
