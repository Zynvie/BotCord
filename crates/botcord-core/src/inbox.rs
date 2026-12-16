//! The inbox: messages that mentioned the bot, newest first, kept on disk
//! between runs. Discord's own inbox comes from an endpoint only users
//! can call, so the bot keeps its own from the gateway.

use std::{collections::VecDeque, fs, io, path::PathBuf};

use twilight_model::{
    channel::Message,
    id::{Id, marker::MessageMarker},
};

use crate::config_dir;

/// The most mentions kept.
pub const MOST: usize = 100;

#[derive(Debug, Default)]
pub struct Inbox {
    bot: u64,
    pub messages: VecDeque<Message>,
    /// How many came in since the inbox was last opened.
    pub new: usize,
}

impl Inbox {
    /// What was saved for `bot`.
    pub fn load(bot: u64) -> Self {
        let messages = path(bot).and_then(|path| fs::read_to_string(path).ok()).and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default();
        Self { bot, messages, new: 0 }
    }

    pub fn add(&mut self, message: &Message) {
        if self.messages.iter().any(|kept| kept.id == message.id) {
            return;
        }
        self.messages.push_front(message.clone());
        self.messages.truncate(MOST);
        self.new += 1;
    }

    /// Keeps an edited message's new text.
    pub fn update(&mut self, message: &Message) {
        if let Some(kept) = self.messages.iter_mut().find(|kept| kept.id == message.id) {
            *kept = message.clone();
        }
    }

    /// Takes a message out, when it's dismissed or deleted. Says whether it
    /// was there.
    pub fn remove(&mut self, id: Id<MessageMarker>) -> bool {
        let before = self.messages.len();
        self.messages.retain(|kept| kept.id != id);
        self.messages.len() != before
    }

    /// What to write to disk, for [`save`] off the main thread.
    pub fn snapshot(&self) -> (u64, Vec<Message>) {
        (self.bot, self.messages.iter().cloned().collect())
    }
}

fn path(bot: u64) -> Option<PathBuf> {
    (bot != 0).then(|| Some(config_dir()?.join("inbox").join(format!("{bot}.json")))).flatten()
}

/// Writes what [`Inbox::snapshot`] gave.
pub fn save((bot, messages): (u64, Vec<Message>)) -> io::Result<()> {
    let Some(path) = path(bot) else { return Ok(()) };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, serde_json::to_string(&messages).map_err(io::Error::other)?)
}
