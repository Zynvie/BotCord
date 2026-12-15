//! The bot's own profile in one server, and the pages a Community server
//! shows new members: Onboarding and the Welcome Screen.

use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use twilight_model::{
    guild::GuildFeature,
    id::{
        Id,
        marker::{GuildMarker, UserMarker},
    },
};

use crate::{
    server_settings::{send_empty, send_json},
    session::{Api, ApiFuture, Cache, RawMethod},
};

/// The bot as a member of one server: what it looks like only there.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct Member {
    #[serde(default)]
    pub nick: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub banner: Option<String>,
    #[serde(default)]
    pub bio: Option<String>,
}

pub fn member(api: &Arc<dyn Api>, guild: Id<GuildMarker>, user: Id<UserMarker>) -> ApiFuture<Member> {
    send_json(api, RawMethod::Get, format!("guilds/{guild}/members/{user}"), None, None)
}

/// Changes the bot's server profile: only the fields in `changes`, of nick,
/// avatar, banner and bio.
pub fn edit_profile(api: &Arc<dyn Api>, guild: Id<GuildMarker>, changes: Value) -> ApiFuture<()> {
    send_empty(api, RawMethod::Patch, format!("guilds/{guild}/members/@me"), Some(changes), None)
}

pub fn member_avatar_url(guild: Id<GuildMarker>, user: Id<UserMarker>, hash: &str) -> String {
    let ext = if hash.starts_with("a_") { "gif" } else { "png" };
    format!("https://cdn.discordapp.com/guilds/{guild}/users/{user}/avatars/{hash}.{ext}?size=256")
}

pub fn member_banner_url(guild: Id<GuildMarker>, user: Id<UserMarker>, hash: &str) -> String {
    let ext = if hash.starts_with("a_") { "gif" } else { "png" };
    format!("https://cdn.discordapp.com/guilds/{guild}/users/{user}/banners/{hash}.{ext}?size=600")
}

/// Whether the server is a Community server, which Onboarding and the
/// Welcome Screen need.
pub fn is_community(cache: &Cache, guild: Id<GuildMarker>) -> bool {
    cache.guild(guild).is_some_and(|guild| guild.features().any(|feature| *feature == GuildFeature::Community))
}

pub fn welcome_enabled(cache: &Cache, guild: Id<GuildMarker>) -> bool {
    cache.guild(guild).is_some_and(|guild| guild.features().any(|feature| *feature == GuildFeature::WelcomeScreenEnabled))
}

/// An emoji as Discord sends it inside onboarding options.
#[derive(Clone, Debug, Default, Deserialize, PartialEq, Eq)]
pub struct EmojiRef {
    #[serde(default)]
    pub id: Option<String>,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub animated: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct PromptOption {
    #[serde(default)]
    pub id: String,
    #[serde(default)]
    pub channel_ids: Vec<String>,
    #[serde(default)]
    pub role_ids: Vec<String>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub description: Option<String>,
    /// How Discord sends the emoji; it takes it back as the fields below.
    #[serde(default, skip_serializing)]
    pub emoji: Option<EmojiRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub emoji_name: Option<String>,
    #[serde(default)]
    pub emoji_animated: bool,
}

/// A question new members answer.
#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Prompt {
    #[serde(default)]
    pub id: String,
    /// 0 multiple choice, 1 dropdown.
    #[serde(rename = "type", default)]
    pub kind: u8,
    #[serde(default)]
    pub options: Vec<PromptOption>,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub single_select: bool,
    #[serde(default)]
    pub required: bool,
    /// Asked before joining, not only in Channels & Roles.
    #[serde(default)]
    pub in_onboarding: bool,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct Onboarding {
    #[serde(default)]
    pub prompts: Vec<Prompt>,
    #[serde(default)]
    pub default_channel_ids: Vec<String>,
    #[serde(default)]
    pub enabled: bool,
    /// 0 counts only default channels, 1 counts questions too.
    #[serde(default)]
    pub mode: u8,
}

impl Onboarding {
    /// Ready to send: emoji moved to the fields Discord takes.
    pub fn for_saving(&self) -> Self {
        let mut onboarding = self.clone();
        for option in onboarding.prompts.iter_mut().flat_map(|prompt| prompt.options.iter_mut()) {
            if let Some(emoji) = option.emoji.take() {
                option.emoji_id = option.emoji_id.take().or(emoji.id);
                option.emoji_name = option.emoji_name.take().or(emoji.name);
                option.emoji_animated |= emoji.animated;
            }
        }
        onboarding
    }
}

pub fn onboarding(api: &Arc<dyn Api>, guild: Id<GuildMarker>) -> ApiFuture<Onboarding> {
    send_json(api, RawMethod::Get, format!("guilds/{guild}/onboarding"), None, None)
}

pub fn edit_onboarding(api: &Arc<dyn Api>, guild: Id<GuildMarker>, onboarding: &Onboarding) -> ApiFuture<Onboarding> {
    let body = serde_json::to_value(onboarding.for_saving()).unwrap_or(Value::Null);
    send_json(api, RawMethod::Put, format!("guilds/{guild}/onboarding"), Some(body), None)
}

/// An ID for a new question or answer: Discord wants one from the client,
/// shaped like a snowflake.
pub fn new_id(nonce: u64) -> String {
    let millis = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|time| time.as_millis() as u64).unwrap_or_default();
    ((millis.saturating_sub(1_420_070_400_000) << 22) | (nonce & 0x3f_ffff)).to_string()
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct WelcomeChannel {
    pub channel_id: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub emoji_id: Option<String>,
    #[serde(default)]
    pub emoji_name: Option<String>,
}

#[derive(Clone, Debug, Default, Deserialize, Serialize, PartialEq, Eq)]
pub struct WelcomeScreen {
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub welcome_channels: Vec<WelcomeChannel>,
}

/// Discord shows at most this many channels.
pub const WELCOME_CHANNELS: usize = 5;

pub fn welcome_screen(api: &Arc<dyn Api>, guild: Id<GuildMarker>) -> ApiFuture<WelcomeScreen> {
    send_json(api, RawMethod::Get, format!("guilds/{guild}/welcome-screen"), None, None)
}

pub fn edit_welcome_screen(api: &Arc<dyn Api>, guild: Id<GuildMarker>, enabled: bool, screen: &WelcomeScreen) -> ApiFuture<WelcomeScreen> {
    let body = json!({ "enabled": enabled, "description": screen.description, "welcome_channels": screen.welcome_channels });
    send_json(api, RawMethod::Patch, format!("guilds/{guild}/welcome-screen"), Some(body), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn moves_emoji_for_saving() {
        let onboarding: Onboarding = serde_json::from_value(json!({
            "enabled": true,
            "mode": 0,
            "default_channel_ids": ["1"],
            "prompts": [{ "id": "5", "type": 0, "title": "What do you like?", "single_select": false, "required": false, "in_onboarding": true,
                "options": [{ "id": "6", "title": "Games", "channel_ids": [], "role_ids": ["9"], "emoji": { "id": null, "name": "🎮", "animated": false } }] }]
        }))
        .unwrap();
        let sent = serde_json::to_value(onboarding.for_saving()).unwrap();
        let option = &sent["prompts"][0]["options"][0];
        assert_eq!(option["emoji_name"], "🎮");
        assert!(option.get("emoji").is_none());
        assert!(option.get("emoji_id").is_none());
        assert_eq!(sent["prompts"][0]["type"], 0);
    }

    #[test]
    fn makes_snowflake_ids() {
        let id: u64 = new_id(3).parse().unwrap();
        assert_eq!(id & 0x3f_ffff, 3);
        assert!(id >> 22 > 0);
    }
}
