//! Webhooks and the apps added to a server.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, GuildMarker},
};

use crate::server_settings::{send_empty, send_json};
use crate::session::{Api, ApiFuture, RawMethod};

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Creator {
    pub id: String,
    #[serde(default)]
    pub username: String,
    #[serde(default)]
    pub global_name: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
}

impl Creator {
    pub fn name(&self) -> &str {
        self.global_name.as_deref().unwrap_or(&self.username)
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Webhook {
    pub id: String,
    /// 1 is an ordinary webhook, 2 posts what a followed channel posts, 3 belongs to an app.
    #[serde(rename = "type", default = "one")]
    pub kind: u8,
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub avatar: Option<String>,
    #[serde(default)]
    pub channel_id: Option<String>,
    #[serde(default)]
    pub token: Option<String>,
    #[serde(default)]
    pub user: Option<Creator>,
}

fn one() -> u8 {
    1
}

impl Webhook {
    pub fn name(&self) -> &str {
        self.name.as_deref().filter(|name| !name.is_empty()).unwrap_or("Unnamed webhook")
    }

    /// The URL to post to. Only webhooks with a token have one.
    pub fn url(&self) -> Option<String> {
        Some(format!("https://discord.com/api/webhooks/{}/{}", self.id, self.token.as_deref()?))
    }

    pub fn channel(&self) -> Option<Id<ChannelMarker>> {
        self.channel_id.as_deref()?.parse().ok().and_then(Id::new_checked)
    }

    pub fn avatar_url(&self) -> Option<String> {
        Some(format!("https://cdn.discordapp.com/avatars/{}/{}.png?size=80", self.id, self.avatar.as_deref()?))
    }

    /// When it was made, in milliseconds since 1970.
    pub fn created_ms(&self) -> Option<i64> {
        let id: u64 = self.id.parse().ok()?;
        Some(((id >> 22) + 1_420_070_400_000) as i64)
    }
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct App {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub icon: Option<String>,
    #[serde(default)]
    pub description: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Integration {
    pub id: String,
    #[serde(default)]
    pub name: String,
    #[serde(rename = "type", default)]
    pub kind: String,
    #[serde(default)]
    pub user: Option<Creator>,
    #[serde(default)]
    pub application: Option<App>,
}

impl Integration {
    pub fn icon_url(&self) -> Option<String> {
        let app = self.application.as_ref()?;
        Some(format!("https://cdn.discordapp.com/app-icons/{}/{}.png?size=80", app.id, app.icon.as_deref()?))
    }
}

/// Names a new webhook the way Discord does: the first free "Webhook N".
pub fn new_name(taken: &[Webhook]) -> String {
    (1..).map(|n| format!("Webhook {n}")).find(|name| !taken.iter().any(|hook| hook.name.as_deref() == Some(name))).unwrap_or_default()
}

pub fn webhooks(api: &Arc<dyn Api>, guild: Id<GuildMarker>) -> ApiFuture<Vec<Webhook>> {
    send_json(api, RawMethod::Get, format!("guilds/{guild}/webhooks"), None, None)
}

/// One channel's webhooks.
pub fn channel_webhooks(api: &Arc<dyn Api>, channel: Id<ChannelMarker>) -> ApiFuture<Vec<Webhook>> {
    send_json(api, RawMethod::Get, format!("channels/{channel}/webhooks"), None, None)
}

pub fn create_webhook(api: &Arc<dyn Api>, channel: Id<ChannelMarker>, name: &str) -> ApiFuture<Webhook> {
    send_json(api, RawMethod::Post, format!("channels/{channel}/webhooks"), Some(json!({"name": name})), None)
}

pub fn rename_webhook(api: &Arc<dyn Api>, webhook: &str, name: &str) -> ApiFuture<Webhook> {
    send_json(api, RawMethod::Patch, format!("webhooks/{webhook}"), Some(json!({"name": name})), None)
}

pub fn move_webhook(api: &Arc<dyn Api>, webhook: &str, channel: Id<ChannelMarker>) -> ApiFuture<Webhook> {
    send_json(api, RawMethod::Patch, format!("webhooks/{webhook}"), Some(json!({"channel_id": channel.to_string()})), None)
}

/// Gives the webhook a new picture from an image file, or takes it away.
pub fn set_webhook_avatar(api: &Arc<dyn Api>, webhook: &str, image: Option<(&[u8], &str)>) -> ApiFuture<Webhook> {
    let avatar = image.map_or(Value::Null, |(bytes, file_name)| json!(crate::server_settings::data_uri(bytes, file_name)));
    send_json(api, RawMethod::Patch, format!("webhooks/{webhook}"), Some(json!({"avatar": avatar})), None)
}

pub fn delete_webhook(api: &Arc<dyn Api>, webhook: &str) -> ApiFuture<()> {
    send_empty(api, RawMethod::Delete, format!("webhooks/{webhook}"), None, None)
}

pub fn integrations(api: &Arc<dyn Api>, guild: Id<GuildMarker>) -> ApiFuture<Vec<Integration>> {
    send_json(api, RawMethod::Get, format!("guilds/{guild}/integrations"), None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_new_webhooks() {
        let hook = |name: &str| Webhook { id: "1".into(), kind: 1, name: Some(name.into()), avatar: None, channel_id: None, token: Some("t".into()), user: None };
        assert_eq!(new_name(&[hook("Webhook 1"), hook("Webhook 3")]), "Webhook 2");
        assert_eq!(hook("x").url().as_deref(), Some("https://discord.com/api/webhooks/1/t"));
    }
}
