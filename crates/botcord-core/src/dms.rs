//! The bot's direct messages. Discord won't list a bot's DMs, so BotCord
//! keeps the ones it has seen, per bot, in `dms/{bot}.toml`: people who
//! messaged the bot, and DMs opened from BotCord.

use std::{fs, io, path::PathBuf};

use serde::{Deserialize, Serialize};
use twilight_model::{id::Id, user::User, util::ImageHash};

use crate::config_dir;

/// One DM, with enough about the other person to list it before the cache
/// knows them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DmChannel {
    pub channel: u64,
    pub user: u64,
    /// Their display name, or their username if they have none.
    pub name: String,
    pub username: String,
    /// Their avatar's hash on Discord's CDN.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub avatar: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub bot: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub verified: bool,
    /// The newest message in it, for the order of the list.
    #[serde(default)]
    pub last_message: u64,
}

impl DmChannel {
    pub fn new(channel: u64, user: &User) -> Self {
        Self {
            channel,
            user: user.id.get(),
            name: user.global_name.clone().unwrap_or_else(|| user.name.clone()),
            username: crate::members::username(&user.name, user.discriminator),
            avatar: user.avatar.map(|hash| hash.to_string()),
            bot: user.bot,
            verified: crate::members::verified_bot(user),
            last_message: 0,
        }
    }

    /// Where it goes in the list: its newest message's time, or when it was
    /// made if it has none, as Discord sorts DMs. Both are snowflakes.
    fn recency(&self) -> u64 {
        self.last_message.max(self.channel)
    }

    /// Their picture on Discord's CDN, or the default one.
    pub fn avatar_url(&self, size: u16) -> String {
        let hash = self.avatar.as_deref().and_then(|hash| ImageHash::parse(hash.as_bytes()).ok());
        crate::messages::avatar_url(Id::new(self.user.max(1)), hash, size)
    }
}

#[derive(Default, Serialize, Deserialize)]
struct File {
    #[serde(default)]
    dms: Vec<DmChannel>,
}

#[derive(Debug, Default, Clone)]
pub struct Dms {
    bot: u64,
    /// Newest first.
    list: Vec<DmChannel>,
}

impl Dms {
    pub fn load(bot: u64) -> Self {
        let mut list = path(bot)
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|text| toml::from_str::<File>(&text).ok())
            .map(|file| file.dms)
            .unwrap_or_default();
        sort(&mut list);
        Self { bot, list }
    }

    pub fn list(&self) -> &[DmChannel] {
        &self.list
    }

    pub fn get(&self, channel: u64) -> Option<&DmChannel> {
        self.list.iter().find(|dm| dm.channel == channel)
    }

    pub fn with_user(&self, user: u64) -> Option<&DmChannel> {
        self.list.iter().find(|dm| dm.user == user)
    }

    /// A message arrived in a DM. `other` is who the bot is talking to, if
    /// the message says: it doesn't when the bot sent it. Returns whether
    /// the list changed.
    pub fn arrived(&mut self, channel: u64, message: u64, other: Option<&User>) -> bool {
        let known = self.list.iter().position(|dm| dm.channel == channel);
        let mut dm = match (known, other) {
            (Some(ix), _) => self.list.remove(ix),
            (None, Some(user)) => DmChannel::new(channel, user),
            // The bot wrote in a DM BotCord didn't know: nothing to list it by.
            (None, None) => return false,
        };
        if let Some(user) = other {
            // They may have changed their name or picture since.
            dm = DmChannel { last_message: dm.last_message, ..DmChannel::new(channel, user) };
        }
        dm.last_message = dm.last_message.max(message);
        self.list.push(dm);
        sort(&mut self.list);
        true
    }

    /// A DM opened from BotCord, listed by its last message if it's new.
    pub fn opened(&mut self, dm: DmChannel) {
        match self.list.iter_mut().find(|known| known.channel == dm.channel) {
            Some(known) => known.last_message = known.last_message.max(dm.last_message),
            None => self.list.push(dm),
        }
        sort(&mut self.list);
    }

    /// Takes a DM off the list. It comes back if they write again.
    pub fn close(&mut self, channel: u64) {
        self.list.retain(|dm| dm.channel != channel);
    }

    /// What to write to disk, for [`save`] off the main thread.
    pub fn snapshot(&self) -> (u64, Vec<DmChannel>) {
        (self.bot, self.list.clone())
    }
}

/// Newest message first.
fn sort(list: &mut [DmChannel]) {
    list.sort_by_key(|dm| std::cmp::Reverse(dm.recency()));
}

fn path(bot: u64) -> Option<PathBuf> {
    Some(config_dir()?.join("dms").join(format!("{bot}.toml")))
}

pub fn save((bot, dms): (u64, Vec<DmChannel>)) -> io::Result<()> {
    let Some(path) = path(bot) else { return Ok(()) };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, toml::to_string(&File { dms }).map_err(io::Error::other)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: u64, name: &str) -> User {
        serde_json::from_value(serde_json::json!({"id": id.to_string(), "username": name, "global_name": null, "avatar": null, "discriminator": "0"})).unwrap()
    }

    #[test]
    fn keeps_the_newest_first() {
        let mut dms = Dms::default();
        assert!(!dms.arrived(10, 100, None));
        assert!(dms.arrived(10, 100, Some(&user(1, "a"))));
        assert!(dms.arrived(20, 101, Some(&user(2, "b"))));
        assert_eq!(dms.list().iter().map(|dm| dm.channel).collect::<Vec<_>>(), [20, 10]);
        // The bot answering in a known DM moves it up.
        assert!(dms.arrived(10, 102, None));
        assert_eq!(dms.list()[0].channel, 10);
        assert_eq!(dms.with_user(2).map(|dm| dm.channel), Some(20));
        dms.close(20);
        assert!(dms.get(20).is_none());
    }

    #[test]
    fn sorts_by_the_last_message() {
        let mut dms = Dms::default();
        dms.arrived(10, 300, Some(&user(1, "a")));
        dms.arrived(20, 200, Some(&user(2, "b")));
        // An older message doesn't jump the list.
        assert_eq!(dms.list().iter().map(|dm| dm.channel).collect::<Vec<_>>(), [10, 20]);
        // One opened with older messages goes where they put it, and one
        // with none by when it was made.
        dms.opened(DmChannel { last_message: 250, ..DmChannel::new(30, &user(3, "c")) });
        dms.opened(DmChannel::new(400, &user(4, "d")));
        assert_eq!(dms.list().iter().map(|dm| dm.channel).collect::<Vec<_>>(), [400, 10, 30, 20]);
    }
}
