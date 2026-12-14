//! Message history for the channels the person has opened: fetched from
//! Discord when a channel opens or is scrolled to its top, and kept current
//! with live gateway events.

use std::{collections::HashMap, sync::Arc};

use botcord_core::{
    messages::{self, Author, Body, ChatMessage},
    session::{self, Api, ApiError},
};
use gpui_kit::*;
use twilight_model::{
    channel::Message,
    gateway::event::Event,
    id::{
        Id,
        marker::{ChannelMarker, MessageMarker},
    },
};

/// How many messages one request asks for; Discord allows up to 100.
const PAGE_SIZE: u16 = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoadStatus {
    Loading,
    Loaded,
    Failed(SharedString),
}

/// A message the person sent that Discord hasn't confirmed yet.
#[derive(Clone)]
pub struct Pending {
    /// Shown like any other message; its id is the nonce, made from the
    /// time it was sent, so it sorts after everything already there.
    pub message: ChatMessage,
    pub content: String,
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
}

impl History {
    fn new() -> Self {
        Self {
            messages: Vec::new(),
            status: LoadStatus::Loading,
            reached_start: false,
            loading_older: false,
            older_error: None,
            pending: Vec::new(),
        }
    }

    fn take_pending(&mut self, nonce: u64) -> Option<Pending> {
        let index = self
            .pending
            .iter()
            .position(|p| p.message.id.get() == nonce)?;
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
}

const DISCORD_EPOCH_MS: u64 = 1_420_070_400_000;

impl EventEmitter<HistoryChanged> for MessageStore {}

impl MessageStore {
    /// Starts over for a new session, or for none.
    pub fn reset(&mut self, api: Option<Arc<dyn Api>>) {
        self.api = api;
        self.generation += 1;
        self.channels.clear();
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
        self.fetch(channel, None, cx);
    }

    /// Sends a message, showing it right away while Discord confirms it.
    pub fn send(
        &mut self,
        channel: Id<ChannelMarker>,
        content: String,
        author: Author,
        cx: &mut Context<Self>,
    ) {
        let Some(history) = self.channels.get_mut(&channel) else {
            return;
        };
        let now = messages::now_micros();
        // A snowflake for now, as Discord makes them, so it sorts like one.
        let nonce =
            (((now / 1000) as u64).saturating_sub(DISCORD_EPOCH_MS) << 22) | (self.sent & 0xfff);
        self.sent += 1;
        let message = ChatMessage {
            id: Id::new(nonce.max(1)),
            channel_id: channel,
            author,
            body: Body::Text(content.clone()),
            timestamp: now,
            edited: false,
            is_reply: false,
            attachments: Vec::new(),
            embeds: 0,
            stickers: Vec::new(),
            mentions: Vec::new(),
        };
        history.pending.push(Pending {
            message,
            content,
            error: None,
        });
        cx.emit(HistoryChanged(channel));
        self.post(channel, nonce, cx);
    }

    /// Tries a failed message again.
    pub fn retry(&mut self, channel: Id<ChannelMarker>, nonce: u64, cx: &mut Context<Self>) {
        let Some(history) = self.channels.get_mut(&channel) else {
            return;
        };
        let Some(pending) = history
            .pending
            .iter_mut()
            .find(|p| p.message.id.get() == nonce)
        else {
            return;
        };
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
            .map(|pending| pending.content.clone())
        else {
            return;
        };
        let generation = self.generation;
        let request = session::runtime().spawn(api.create_message(channel, content, nonce));
        cx.spawn(async move |this, cx| {
            let result = match request.await {
                Ok(result) => result,
                Err(error) => Err(ApiError::Network(error.to_string())),
            };
            this.update(cx, |this, cx| {
                if this.generation != generation {
                    return;
                }
                let Some(history) = this.channels.get_mut(&channel) else {
                    return;
                };
                match result {
                    Ok(message) => {
                        history.take_pending(nonce);
                        history.upsert(ChatMessage::from_message(&message));
                    }
                    Err(error) => {
                        tracing::warn!(%error, %channel, "could not send a message");
                        let text = match error {
                            ApiError::Forbidden => {
                                "The bot doesn't have permission to send messages here.".into()
                            }
                            error => error.to_string(),
                        };
                        if let Some(pending) = history
                            .pending
                            .iter_mut()
                            .find(|p| p.message.id.get() == nonce)
                        {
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

    /// Fetches the page before the oldest message held, if there is one.
    pub fn load_older(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        let Some(history) = self.channels.get_mut(&channel) else {
            return;
        };
        if history.status != LoadStatus::Loaded || history.reached_start || history.loading_older {
            return;
        }
        let Some(oldest) = history.messages.first().map(|m| m.id) else {
            return;
        };
        history.loading_older = true;
        history.older_error = None;
        cx.emit(HistoryChanged(channel));
        self.fetch(channel, Some(oldest), cx);
    }

    fn fetch(
        &mut self,
        channel: Id<ChannelMarker>,
        before: Option<Id<MessageMarker>>,
        cx: &mut Context<Self>,
    ) {
        let Some(api) = self.api.clone() else { return };
        let generation = self.generation;
        let request = session::runtime().spawn(api.channel_messages(channel, before, PAGE_SIZE));
        cx.spawn(async move |this, cx| {
            let result = match request.await {
                Ok(result) => result,
                Err(error) => Err(ApiError::Network(error.to_string())),
            };
            this.update(cx, |this, cx| {
                if this.generation == generation {
                    this.fetched(channel, before.is_some(), result, cx);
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
        result: Result<Vec<Message>, ApiError>,
        cx: &mut Context<Self>,
    ) {
        let Some(history) = self.channels.get_mut(&channel) else {
            return;
        };
        match result {
            Ok(page) => {
                if page.len() < usize::from(PAGE_SIZE) {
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
    }

    /// Applies a live event to the channels already open. Messages in other
    /// channels are fetched when those open.
    pub fn handle(&mut self, event: &Event, cx: &mut Context<Self>) {
        let channel = match event {
            Event::MessageCreate(create) => {
                let Some(history) = self.channels.get_mut(&create.message.channel_id) else {
                    return;
                };
                let message = ChatMessage::from_message(&create.message);
                // Our own message can arrive here before the reply to sending
                // it does; it replaces the copy shown while sending.
                if let Some(index) = history.pending.iter().position(|p| {
                    p.error.is_none()
                        && p.message.author.id == message.author.id
                        && p.content == create.message.content
                }) {
                    history.pending.remove(index);
                }
                history.upsert(message);
                create.message.channel_id
            }
            Event::MessageUpdate(update) => {
                let Some(history) = self.channels.get_mut(&update.0.channel_id) else {
                    return;
                };
                // Only replace what is held: an edit of an older message can
                // arrive for one that was never fetched.
                if history
                    .messages
                    .binary_search_by_key(&update.0.id, |m| m.id)
                    .is_err()
                {
                    return;
                }
                history.upsert(ChatMessage::from_message(&update.0));
                update.0.channel_id
            }
            Event::MessageDelete(delete) => {
                let Some(history) = self.channels.get_mut(&delete.channel_id) else {
                    return;
                };
                if !history.remove(delete.id) {
                    return;
                }
                delete.channel_id
            }
            Event::MessageDeleteBulk(delete) => {
                let Some(history) = self.channels.get_mut(&delete.channel_id) else {
                    return;
                };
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
            author: Author {
                id: Id::new(1),
                name: "someone".into(),
                avatar_url: String::new(),
                bot: false,
            },
            body: Body::Text(text.into()),
            timestamp: 0,
            edited: false,
            is_reply: false,
            attachments: Vec::new(),
            embeds: 0,
            stickers: Vec::new(),
            mentions: Vec::new(),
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
