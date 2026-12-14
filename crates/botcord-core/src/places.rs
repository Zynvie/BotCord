//! Where the app was for each bot: the open server, its channel in every
//! server, and whether DMs were open, so it comes back to the same place.

use std::{fs, io, path::PathBuf};

use serde::{Deserialize, Serialize};

use crate::config_dir;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Places {
    /// The server open last.
    pub guild: Option<u64>,
    /// Whether DMs were open rather than a server.
    pub home: bool,
    /// The DM open last.
    pub dm: Option<u64>,
    /// The channel open last in each server.
    pub channels: Vec<Place>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Place {
    pub guild: u64,
    pub channel: u64,
}

impl Places {
    pub fn load(bot: u64) -> Self {
        path(bot)
            .and_then(|path| fs::read_to_string(path).ok())
            .and_then(|text| toml::from_str(&text).ok())
            .unwrap_or_default()
    }
}

fn path(bot: u64) -> Option<PathBuf> {
    Some(config_dir()?.join("places").join(format!("{bot}.toml")))
}

pub fn save((bot, places): (u64, Places)) -> io::Result<()> {
    let Some(path) = path(bot) else { return Ok(()) };
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent)?;
    }
    fs::write(path, toml::to_string(&places).map_err(io::Error::other)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_through_toml() {
        let places = Places { guild: Some(1), home: false, dm: Some(9), channels: vec![Place { guild: 1, channel: 2 }, Place { guild: 3, channel: 4 }] };
        let text = toml::to_string(&places).unwrap();
        assert_eq!(toml::from_str::<Places>(&text).unwrap(), places);
        assert_eq!(toml::from_str::<Places>("").unwrap(), Places::default());
    }
}
