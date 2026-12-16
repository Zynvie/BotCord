//! App settings, kept in `settings.toml` next to `accounts.toml`.

use std::{collections::BTreeMap, fs, io, path::Path};

use serde::{Deserialize, Serialize};

use crate::config_dir;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Records logs, gateway events and API calls for DevTools.
    pub developer_mode: bool,
    /// Websites whose links open without asking first.
    pub trusted_domains: Vec<String>,
    /// Emoji picked lately, newest first: Unicode emoji or `<:name:id>`.
    pub recent_emoji: Vec<String>,
    /// The skin tone the emoji picker uses, 0 for none and 1–5 for the tones.
    pub skin_tone: u8,
    /// Hides the profile panel beside DMs; it shows unless turned off.
    pub hide_dm_profile: bool,
    /// How wide the channel and DM list is, if it was resized.
    pub sidebar_width: Option<u32>,
    /// How wide the thread and forum post panel is, if it was resized.
    pub side_panel_width: Option<u32>,
    /// How wide the member list is, if it was resized.
    pub member_list_width: Option<u32>,
    /// How wide the profile panel beside DMs is, if it was resized.
    pub dm_profile_width: Option<u32>,
    /// Turns desktop notifications for mentions and DMs off.
    pub disable_notifications: bool,
    /// How zoomed in the app is, in percent, if not 100%.
    pub zoom: Option<u32>,
    /// The theme: empty for Dark, "onyx", a color theme's id or "custom".
    pub theme: String,
    /// The custom color theme's gradient, top and bottom.
    pub custom_theme: Option<[u32; 2]>,
    /// Microphone, speakers and how the bot talks in calls.
    pub voice: VoiceSettings,
}

/// The Voice & Audio settings.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct VoiceSettings {
    /// The microphone by name, or the system's default.
    pub input_device: Option<String>,
    /// The speakers by name, or the system's default.
    pub output_device: Option<String>,
    /// In percent, up to 200.
    pub input_volume: u32,
    pub output_volume: u32,
    /// Sends only while a key is held, instead of whenever it hears enough.
    pub push_to_talk: bool,
    /// The key, as GPUI names it, like `f13` or `space`.
    pub push_to_talk_key: Option<String>,
    /// How loud sound must be to send, in dBFS, from -100 to 0.
    pub sensitivity: i32,
    /// Takes background noise out of the microphone.
    pub noise_suppression: bool,
    /// Keys that mute and deafen from anywhere on the desktop, named as
    /// `push_to_talk_key` is.
    pub mute_key: Option<String>,
    pub deafen_key: Option<String>,
    /// How loud each person is, in percent up to 200, by user ID; 100 if
    /// not here.
    pub user_volumes: BTreeMap<String, u32>,
}

impl Default for VoiceSettings {
    fn default() -> Self {
        Self { input_device: None, output_device: None, input_volume: 100, output_volume: 100, push_to_talk: false, push_to_talk_key: None, sensitivity: -50, noise_suppression: true, mute_key: None, deafen_key: None, user_volumes: BTreeMap::new() }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum SettingsError {
    #[error("could not read or write settings.toml: {0}")]
    Io(#[from] io::Error),
    #[error("settings.toml is not valid: {0}")]
    Parse(#[from] toml::de::Error),
    #[error("could not write settings.toml: {0}")]
    Serialize(#[from] toml::ser::Error),
}

impl Settings {
    pub fn load() -> Result<Self, SettingsError> {
        match config_dir() {
            Some(dir) => Self::load_from(&dir.join("settings.toml")),
            None => Ok(Self::default()),
        }
    }

    pub fn save(&self) -> Result<(), SettingsError> {
        match config_dir() {
            Some(dir) => self.save_to(&dir.join("settings.toml")),
            None => Ok(()),
        }
    }

    pub fn load_from(path: &Path) -> Result<Self, SettingsError> {
        match fs::read_to_string(path) {
            Ok(text) => Ok(toml::from_str(&text)?),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Self::default()),
            Err(error) => Err(error.into()),
        }
    }

    pub fn save_to(&self, path: &Path) -> Result<(), SettingsError> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(path, toml::to_string_pretty(self)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trip_and_unknown_keys() {
        let dir = std::env::temp_dir().join(format!("botcord-settings-{}", std::process::id()));
        let path = dir.join("settings.toml");
        assert_eq!(Settings::load_from(&path).unwrap(), Settings::default());

        let settings = Settings { developer_mode: true, hide_dm_profile: true, disable_notifications: true, trusted_domains: vec!["example.com".into()], recent_emoji: vec!["👍".into()], skin_tone: 2,
            sidebar_width: Some(300), side_panel_width: Some(520), member_list_width: Some(260), dm_profile_width: Some(360), zoom: Some(125), theme: "onyx".into(), custom_theme: Some([1, 2]),
            voice: VoiceSettings { input_device: Some("USB Mic".into()), push_to_talk: true, push_to_talk_key: Some("f13".into()), mute_key: Some("f14".into()), sensitivity: -40, user_volumes: BTreeMap::from([("42".into(), 150)]), ..VoiceSettings::default() } };
        settings.save_to(&path).unwrap();
        assert_eq!(Settings::load_from(&path).unwrap(), settings);

        fs::write(&path, "future_setting = 3\n").unwrap();
        assert_eq!(Settings::load_from(&path).unwrap(), Settings::default());
        fs::remove_dir_all(dir).unwrap();
    }
}
