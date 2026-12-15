//! Which channels have messages the bot hasn't seen, and how many times it
//! was mentioned in them. Discord keeps this for people but not for bots,
//! so BotCord keeps it itself, per bot, in `read_states/{bot}.toml`.

use std::{collections::HashMap, fs, io, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::config_dir;

/// What's been read in one channel.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct ReadState {
    /// The last message read.
    pub read: u64,
    /// Mentions of the bot after it.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub mentions: u32,
}

fn is_zero(count: &u32) -> bool {
    *count == 0
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    /// By channel id, as text: TOML keys have to be.
    #[serde(default)]
    channels: HashMap<String, ReadState>,
}

#[derive(Debug, Default)]
pub struct Unreads {
    bot: u64,
    states: HashMap<u64, ReadState>,
    /// The newest message in each channel.
    latest: HashMap<u64, u64>,
}

impl Unreads {
    /// What was saved for `bot`, or nothing read yet.
    pub fn load(bot: u64) -> Self {
        let states = path(bot)
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|text| toml::from_str::<File>(&text).ok())
            .map(|file| file.channels.into_iter().filter_map(|(id, state)| Some((id.parse().ok()?, state))).collect())
            .unwrap_or_default();
        Self { bot, states, latest: HashMap::new() }
    }

    /// What to write to disk, for [`save`] off the main thread.
    pub fn snapshot(&self) -> (u64, HashMap<u64, ReadState>) {
        (self.bot, self.states.clone())
    }

    /// The newest message in a channel, as Discord says when connecting.
    /// The first time a channel is seen, everything in it counts as read.
    pub fn connected(&mut self, channel: u64, latest: u64) {
        let newest = self.latest.entry(channel).or_default();
        *newest = (*newest).max(latest);
        self.states.entry(channel).or_insert(ReadState { read: latest, mentions: 0 });
    }

    /// A message arrived. It's read straight away if its channel is open or
    /// the bot sent it. Returns whether anything shown changed.
    pub fn arrived(&mut self, channel: u64, message: u64, author: u64, mentions_bot: bool, open: bool) -> bool {
        // Discord didn't say what was in it before: only this is new.
        let before = self.latest.get(&channel).copied().unwrap_or(message.saturating_sub(1));
        self.states.entry(channel).or_insert(ReadState { read: before, mentions: 0 });
        let was_unread = self.is_unread(channel);
        let newest = self.latest.entry(channel).or_default();
        *newest = (*newest).max(message);
        if open || author == self.bot {
            return self.mark_read(channel).is_some();
        }
        let state = self.states.entry(channel).or_default();
        if mentions_bot {
            state.mentions += 1;
        }
        mentions_bot || !was_unread
    }

    /// Reads everything in a channel. Returns the last message read before,
    /// if there was anything new.
    pub fn mark_read(&mut self, channel: u64) -> Option<u64> {
        // Nothing known about it yet, so there's nothing to keep.
        let latest = self.latest.get(&channel).copied()?;
        let state = self.states.entry(channel).or_default();
        if state.read >= latest && state.mentions == 0 {
            return None;
        }
        let before = state.read;
        *state = ReadState { read: state.read.max(latest), mentions: 0 };
        Some(before)
    }

    /// Makes `message` and everything after it in a channel unread again.
    pub fn mark_unread(&mut self, channel: u64, message: u64) {
        let newest = self.latest.entry(channel).or_default();
        *newest = (*newest).max(message);
        let state = self.states.entry(channel).or_default();
        *state = ReadState { read: message.saturating_sub(1), mentions: 0 };
    }

    pub fn is_unread(&self, channel: u64) -> bool {
        let latest = self.latest.get(&channel).copied().unwrap_or_default();
        latest > self.states.get(&channel).map_or(0, |state| state.read)
    }

    pub fn mentions(&self, channel: u64) -> u32 {
        self.states.get(&channel).map_or(0, |state| state.mentions)
    }

    /// Mentions waiting in every channel.
    pub fn total_mentions(&self) -> u32 {
        self.states.values().map(|state| state.mentions).sum()
    }
}

fn path(bot: u64) -> Option<PathBuf> {
    Some(config_dir()?.join("read_states").join(format!("{bot}.toml")))
}

/// Writes what [`Unreads::snapshot`] gave.
pub fn save((bot, states): (u64, HashMap<u64, ReadState>)) -> io::Result<()> {
    let Some(path) = path(bot) else { return Ok(()) };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    let file = File { channels: states.into_iter().map(|(id, state)| (id.to_string(), state)).collect() };
    fs::write(path, toml::to_string(&file).map_err(io::Error::other)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn marks_unread_from_a_message() {
        let mut unreads = Unreads { bot: 1, ..Default::default() };
        unreads.connected(10, 100);
        unreads.mark_unread(10, 90);
        assert!(unreads.is_unread(10));
        assert_eq!(unreads.mark_read(10), Some(89));
        assert!(!unreads.is_unread(10));
    }

    #[test]
    fn counts_what_is_new() {
        let mut unreads = Unreads { bot: 1, ..Default::default() };
        unreads.connected(10, 100);
        assert!(!unreads.is_unread(10));
        assert!(unreads.arrived(10, 101, 2, false, false));
        assert!(unreads.is_unread(10));
        // Already unread, so nothing shown changes.
        assert!(!unreads.arrived(10, 102, 2, false, false));
        assert!(unreads.arrived(10, 103, 2, true, false));
        assert_eq!(unreads.mentions(10), 1);
        assert_eq!(unreads.mark_read(10), Some(100));
        assert_eq!((unreads.is_unread(10), unreads.mentions(10)), (false, 0));
        assert_eq!(unreads.mark_read(10), None);
        // The bot's own messages, and ones in the open channel, are read.
        unreads.arrived(10, 104, 1, false, false);
        unreads.arrived(10, 105, 2, true, true);
        assert_eq!((unreads.is_unread(10), unreads.mentions(10)), (false, 0));
        // Something new while away stays unread when connecting again.
        unreads.connected(10, 110);
        assert!(unreads.is_unread(10));
        // A channel Discord said nothing about: only what arrives is new.
        unreads.arrived(20, 200, 2, false, false);
        assert_eq!(unreads.mark_read(20), Some(199));
        assert_eq!(unreads.mark_read(30), None);
        assert!(!unreads.states.contains_key(&30));
    }
}
