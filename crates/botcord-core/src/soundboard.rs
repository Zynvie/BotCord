//! The soundboard: short sounds played into a voice call for everyone in
//! it, Discord's own and each server's, and managing a server's sounds.
//!
//! Twilight 0.18 has no models for these, so they're read from JSON.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, GuildMarker},
};

use crate::server_settings::{data_uri, send_empty, send_json};
use crate::session::{Api, ApiFuture, RawMethod};

/// Sounds over this size are refused.
pub const MAX_BYTES: usize = 512 * 1024;
/// Nor can they be longer than this, in seconds.
pub const MAX_SECONDS: f64 = 5.2;

#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Sound {
    #[serde(deserialize_with = "id_string")]
    pub sound_id: u64,
    pub name: String,
    /// From 0 to 1.
    #[serde(default = "full")]
    pub volume: f64,
    #[serde(default, deserialize_with = "maybe_id")]
    pub emoji_id: Option<u64>,
    #[serde(default)]
    pub emoji_name: Option<String>,
    /// Discord's own sounds have none.
    #[serde(default, deserialize_with = "maybe_id")]
    pub guild_id: Option<u64>,
    #[serde(default = "yes")]
    pub available: bool,
    /// Who uploaded it, if Discord says.
    #[serde(default)]
    pub user: Option<Value>,
}

fn full() -> f64 {
    1.0
}

fn yes() -> bool {
    true
}

fn id_string<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
    let value = Value::deserialize(deserializer)?;
    read_id(&value).ok_or_else(|| serde::de::Error::custom("not an ID"))
}

fn maybe_id<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<u64>, D::Error> {
    Ok(read_id(&Value::deserialize(deserializer)?))
}

fn read_id(value: &Value) -> Option<u64> {
    value.as_str().and_then(|text| text.parse().ok()).or_else(|| value.as_u64())
}

impl Sound {
    /// Where its audio is.
    pub fn url(&self) -> String {
        url(self.sound_id)
    }

    /// Its emoji as text: the Unicode one, or a custom one as `<:name:id>`.
    pub fn emoji(&self) -> Option<String> {
        match (self.emoji_id, &self.emoji_name) {
            (Some(id), name) => Some(format!("<:{}:{id}>", name.as_deref().unwrap_or("emoji"))),
            (None, Some(name)) if !name.is_empty() => Some(name.clone()),
            _ => None,
        }
    }

    /// Who uploaded it: their ID and name.
    pub fn uploader(&self) -> Option<(u64, String)> {
        let user = self.user.as_ref()?;
        let id = read_id(user.get("id")?)?;
        let name = user.get("global_name").and_then(Value::as_str).or_else(|| user.get("username").and_then(Value::as_str))?;
        Some((id, name.to_owned()))
    }
}

pub fn url(sound: u64) -> String {
    format!("https://cdn.discordapp.com/soundboard-sounds/{sound}")
}

/// Reads a list of sounds: a bare array, or `{"items": […]}` as a
/// server's list comes, or `{"soundboard_sounds": […]}` as events have it.
pub fn read_list(value: &Value) -> Vec<Sound> {
    let list = value.get("items").or_else(|| value.get("soundboard_sounds")).unwrap_or(value);
    list.as_array().into_iter().flatten().filter_map(|sound| serde_json::from_value(sound.clone()).ok()).collect()
}

fn sounds(api: &Arc<dyn Api>, path: String) -> ApiFuture<Vec<Sound>> {
    let call = send_json(api, RawMethod::Get, path, None, None);
    Box::pin(async move { call.await.map(|value| read_list(&value)) })
}

/// Discord's own sounds, which every server has.
pub fn default_sounds(api: &Arc<dyn Api>) -> ApiFuture<Vec<Sound>> {
    sounds(api, "soundboard-default-sounds".into())
}

pub fn guild_sounds(api: &Arc<dyn Api>, guild: Id<GuildMarker>) -> ApiFuture<Vec<Sound>> {
    sounds(api, format!("guilds/{guild}/soundboard-sounds"))
}

/// Plays a sound in the voice channel the bot is in. A sound from
/// another server names it.
pub fn play(api: &Arc<dyn Api>, channel: Id<ChannelMarker>, sound: &Sound) -> ApiFuture<()> {
    let mut body = json!({"sound_id": sound.sound_id.to_string()});
    if let Some(guild) = sound.guild_id {
        body["source_guild_id"] = json!(guild.to_string());
    }
    send_empty(api, RawMethod::Post, format!("channels/{channel}/send-soundboard-sound"), Some(body), None)
}

/// What a sound's emoji field takes: a Unicode emoji by name, or a custom
/// one by ID. `:tada:` works too, for the ones that are hard to type.
fn emoji_fields(emoji: &str) -> (Value, Value) {
    let emoji = emoji.trim();
    if emoji.is_empty() {
        return (Value::Null, Value::Null);
    }
    if let Some(unicode) = emoji.strip_prefix(':').and_then(|name| name.strip_suffix(':')).and_then(crate::emoji::by_name) {
        return (Value::Null, json!(unicode));
    }
    match crate::builder::parse_emoji(emoji) {
        Some(parsed) if parsed.get("id").is_some() => (parsed["id"].clone(), Value::Null),
        Some(parsed) => (Value::Null, parsed["name"].clone()),
        None => (Value::Null, Value::Null),
    }
}

pub fn create(api: &Arc<dyn Api>, guild: Id<GuildMarker>, name: &str, bytes: &[u8], file_name: &str, volume: f64, emoji: &str) -> ApiFuture<Value> {
    let (emoji_id, emoji_name) = emoji_fields(emoji);
    let body = json!({"name": name, "sound": data_uri(bytes, file_name), "volume": volume, "emoji_id": emoji_id, "emoji_name": emoji_name});
    send_json(api, RawMethod::Post, format!("guilds/{guild}/soundboard-sounds"), Some(body), None)
}

pub fn edit(api: &Arc<dyn Api>, guild: Id<GuildMarker>, sound: u64, name: &str, volume: f64, emoji: &str) -> ApiFuture<Value> {
    let (emoji_id, emoji_name) = emoji_fields(emoji);
    let body = json!({"name": name, "volume": volume, "emoji_id": emoji_id, "emoji_name": emoji_name});
    send_json(api, RawMethod::Patch, format!("guilds/{guild}/soundboard-sounds/{sound}"), Some(body), None)
}

pub fn delete(api: &Arc<dyn Api>, guild: Id<GuildMarker>, sound: u64) -> ApiFuture<()> {
    send_empty(api, RawMethod::Delete, format!("guilds/{guild}/soundboard-sounds/{sound}"), None, None)
}

/// A sound's name from a file name: 2 to 32 characters.
pub fn name_from_file(file_name: &str) -> String {
    let stem = file_name.rsplit_once('.').map_or(file_name, |(stem, _)| stem);
    let mut name: String = stem.replace(['_', '-'], " ").trim().chars().take(32).collect();
    while name.chars().count() < 2 {
        name.push('_');
    }
    name
}

/// How many sounds a server can have.
pub fn slots(tier: twilight_model::guild::PremiumTier) -> usize {
    use twilight_model::guild::PremiumTier;
    match tier {
        PremiumTier::Tier1 => 24,
        PremiumTier::Tier2 => 36,
        PremiumTier::Tier3 => 48,
        _ => 8,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn takes_emoji_by_name() {
        assert_eq!(emoji_fields(":tada:"), (Value::Null, json!("🎉")));
        assert_eq!(emoji_fields("🦆"), (Value::Null, json!("🦆")));
        assert_eq!(emoji_fields("<:wave:123>"), (json!("123"), Value::Null));
        assert_eq!(emoji_fields(" "), (Value::Null, Value::Null));
    }

    #[test]
    fn reads_sounds() {
        let list = json!({"items": [
            {"name": "quack", "sound_id": "1", "volume": 1.0, "emoji_id": null, "emoji_name": "🦆", "guild_id": "42", "available": true,
             "user": {"id": "7", "username": "ferris", "global_name": "Ferris"}},
            {"name": "airhorn", "sound_id": 2, "volume": 0.5, "emoji_id": "99", "emoji_name": "horn"},
            {"name": "broken"},
        ]});
        let sounds = read_list(&list);
        assert_eq!(sounds.len(), 2);
        assert_eq!(sounds[0].emoji().as_deref(), Some("🦆"));
        assert_eq!(sounds[0].uploader(), Some((7, "Ferris".into())));
        assert_eq!(sounds[1].emoji().as_deref(), Some("<:horn:99>"));
        assert_eq!(sounds[1].guild_id, None);
        assert_eq!(sounds[1].url(), "https://cdn.discordapp.com/soundboard-sounds/2");
        assert_eq!(emoji_fields("<:horn:99>"), (json!("99"), Value::Null));
        assert_eq!(emoji_fields("🦆"), (Value::Null, json!("🦆")));
        assert_eq!(name_from_file("big_air-horn.mp3"), "big air horn");
        assert_eq!(name_from_file("a.ogg"), "a_");
    }
}
