//! Servers and channels muted for each bot: no desktop notifications from
//! them, and a muted channel doesn't show as unread. Discord keeps this for
//! people but not for bots, so it's kept in `mutes/<bot>.toml`.

use std::{fs, io, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::config_dir;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mutes {
    pub guilds: Vec<u64>,
    pub channels: Vec<u64>,
}

impl Mutes {
    pub fn load(bot: u64) -> Self {
        path(bot)
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|text| toml::from_str(&text).inspect_err(|error| tracing::warn!(%error, "mutes file is not valid")).ok())
            .unwrap_or_default()
    }

    pub fn guild(&self, guild: u64) -> bool {
        self.guilds.contains(&guild)
    }

    pub fn channel(&self, channel: u64) -> bool {
        self.channels.contains(&channel)
    }

    /// Mutes or unmutes a server.
    pub fn set_guild(&mut self, guild: u64, muted: bool) {
        set(&mut self.guilds, guild, muted);
    }

    /// Mutes or unmutes a channel, thread or DM.
    pub fn set_channel(&mut self, channel: u64, muted: bool) {
        set(&mut self.channels, channel, muted);
    }
}

fn set(list: &mut Vec<u64>, id: u64, muted: bool) {
    list.retain(|other| *other != id);
    if muted {
        list.push(id);
    }
}

fn path(bot: u64) -> Option<PathBuf> {
    Some(config_dir()?.join("mutes").join(format!("{bot}.toml")))
}

pub fn save((bot, mutes): (u64, Mutes)) -> io::Result<()> {
    let Some(path) = path(bot) else { return Ok(()) };
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    fs::write(path, toml::to_string(&mutes).map_err(io::Error::other)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutes_and_unmutes_once() {
        let mut mutes = Mutes::default();
        mutes.set_guild(1, true);
        mutes.set_guild(1, true);
        mutes.set_channel(2, true);
        assert_eq!(mutes.guilds, vec![1]);
        assert!(mutes.channel(2));
        mutes.set_channel(2, false);
        assert!(!mutes.channel(2));
        assert_eq!(toml::from_str::<Mutes>(&toml::to_string(&mutes).unwrap()).unwrap(), mutes);
    }
}
