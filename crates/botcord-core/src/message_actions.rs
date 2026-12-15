//! What can be done to a message beyond replying, editing and deleting:
//! forwarding it, taking its embeds away, and publishing it from an
//! announcement channel to the servers that follow it.

use std::sync::Arc;

use serde_json::{Value, json};
use twilight_model::{
    channel::{ChannelType, Message},
    guild::Permissions,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker, UserMarker},
    },
};

use crate::dms::DmChannel;
use crate::server_settings::{send_empty, send_json};
use crate::session::{Api, ApiFuture, Cache, RawMethod};

/// Discord's flag for a message whose embeds were taken away.
pub const SUPPRESS_EMBEDS: u64 = 1 << 2;
/// Discord's flag for a message published to following servers.
pub const CROSSPOSTED: u64 = 1 << 0;
/// Discord's flag for a message sent without notifying anyone.
pub const SUPPRESS_NOTIFICATIONS: u64 = 1 << 12;

/// What's left of a message typed as `@silent …`, which Discord sends without
/// notifying anyone, or `None` for an ordinary one.
pub fn silent(content: &str) -> Option<&str> {
    let rest = content.strip_prefix("@silent")?;
    if rest.is_empty() {
        return Some("");
    }
    rest.starts_with(char::is_whitespace).then(|| rest.trim_start())
}

/// Somewhere a message can be forwarded to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Destination {
    pub channel: Id<ChannelMarker>,
    /// The channel's name, or the person's for a DM.
    pub name: String,
    /// The server it's in, or `None` for a DM.
    pub server: Option<String>,
    pub kind: ChannelType,
    /// The person's picture, for a DM.
    pub avatar_url: Option<String>,
    pub user: Option<u64>,
}

/// Where the bot can forward to, DMs first, then each server's text
/// channels in the order of the server list, matching `query`.
pub fn destinations(cache: &Cache, order: &[Id<GuildMarker>], dms: &[DmChannel], viewer: Id<UserMarker>, query: &str, limit: usize) -> Vec<Destination> {
    let query = query.trim().trim_start_matches('#').to_lowercase();
    let matches = |text: &str| query.is_empty() || text.to_lowercase().contains(&query);
    let mut out: Vec<Destination> = dms
        .iter()
        .filter(|dm| matches(&dm.name) || matches(&dm.username))
        .map(|dm| Destination {
            channel: Id::new(dm.channel),
            name: dm.name.clone(),
            server: None,
            kind: ChannelType::Private,
            avatar_url: Some(crate::messages::avatar_url(Id::new(dm.user), dm.avatar.as_deref().and_then(|hash| hash.parse().ok()), 64)),
            user: Some(dm.user),
        })
        .collect();
    for guild in order {
        let Some(found) = cache.guild(*guild) else { continue };
        let server = found.name().to_owned();
        let server_matches = matches(&server);
        let Some(ids) = cache.guild_channels(*guild) else { continue };
        let mut channels: Vec<_> = ids
            .iter()
            .filter_map(|id| cache.channel(*id))
            .filter(|channel| matches!(channel.kind, ChannelType::GuildText | ChannelType::GuildAnnouncement | ChannelType::GuildVoice | ChannelType::GuildStageVoice))
            .filter(|channel| crate::guilds::can_send(cache, channel.id, viewer))
            .filter(|channel| server_matches || matches(channel.name.as_deref().unwrap_or_default()))
            .map(|channel| (channel.position.unwrap_or(0), channel.id, channel.name.clone().unwrap_or_default(), channel.kind))
            .collect();
        // Voice channels' chats come after the text channels, as in the list.
        channels.sort_by_key(|(position, id, _, kind)| (matches!(kind, ChannelType::GuildVoice | ChannelType::GuildStageVoice), *position, *id));
        out.extend(channels.into_iter().map(|(_, channel, name, kind)| Destination { channel, name, server: Some(server.clone()), kind, avatar_url: None, user: None }));
        if out.len() >= limit {
            break;
        }
    }
    out.truncate(limit);
    out
}

/// What forwarding sends: a reference to the original, marked as a forward.
fn forward_body(guild: Option<Id<GuildMarker>>, channel: Id<ChannelMarker>, message: Id<MessageMarker>) -> Value {
    let mut reference = json!({"type": 1, "message_id": message.to_string(), "channel_id": channel.to_string()});
    if let Some(guild) = guild {
        reference["guild_id"] = json!(guild.to_string());
    }
    json!({"message_reference": reference})
}

/// Forwards a message to `to`.
pub fn forward(api: &Arc<dyn Api>, guild: Option<Id<GuildMarker>>, channel: Id<ChannelMarker>, message: Id<MessageMarker>, to: Id<ChannelMarker>) -> ApiFuture<Message> {
    send_json(api, RawMethod::Post, format!("channels/{to}/messages"), Some(forward_body(guild, channel, message)), None)
}

/// Sends `text` on its own, for the note that goes with a forward.
pub fn send_text(api: &Arc<dyn Api>, to: Id<ChannelMarker>, text: &str) -> ApiFuture<Message> {
    send_json(api, RawMethod::Post, format!("channels/{to}/messages"), Some(json!({"content": text})), None)
}

/// Takes a message's embeds away, or brings them back, keeping its other
/// flags.
pub fn set_embeds_hidden(api: &Arc<dyn Api>, channel: Id<ChannelMarker>, message: Id<MessageMarker>, flags: u64, hidden: bool) -> ApiFuture<Message> {
    let flags = if hidden { flags | SUPPRESS_EMBEDS } else { flags & !SUPPRESS_EMBEDS };
    send_json(api, RawMethod::Patch, format!("channels/{channel}/messages/{message}"), Some(json!({"flags": flags})), None)
}

/// Whether the bot may take embeds off a message: its own, or anyone's
/// with Manage Messages.
pub fn can_hide_embeds(cache: &Cache, channel: Id<ChannelMarker>, viewer: Id<UserMarker>, author: Id<UserMarker>) -> bool {
    author == viewer || crate::guilds::can_manage_messages(cache, channel, viewer)
}

/// Publishes a message in an announcement channel to every channel that
/// follows it.
pub fn publish(api: &Arc<dyn Api>, channel: Id<ChannelMarker>, message: Id<MessageMarker>) -> ApiFuture<Message> {
    send_json(api, RawMethod::Post, format!("channels/{channel}/messages/{message}/crosspost"), None, None)
}

/// Whether a message can be published: in an announcement channel, not
/// yet published, and the bot's own or the bot can manage messages.
pub fn can_publish(cache: &Cache, channel: Id<ChannelMarker>, viewer: Id<UserMarker>, author: Id<UserMarker>, flags: u64) -> bool {
    if flags & CROSSPOSTED != 0 || cache.channel(channel).is_none_or(|channel| channel.kind != ChannelType::GuildAnnouncement) {
        return false;
    }
    let Ok(permissions) = cache.permissions().in_channel(viewer, channel) else { return false };
    if author == viewer { permissions.contains(Permissions::SEND_MESSAGES) } else { permissions.contains(Permissions::MANAGE_MESSAGES) }
}

/// Makes `target` follow an announcement channel: its published messages
/// show up there too.
pub fn follow(api: &Arc<dyn Api>, announcement: Id<ChannelMarker>, target: Id<ChannelMarker>) -> ApiFuture<()> {
    send_empty(api, RawMethod::Post, format!("channels/{announcement}/followers"), Some(json!({"webhook_channel_id": target.to_string()})), None)
}

/// Channels the bot could have follow an announcement channel: text
/// channels where it can manage webhooks, by server.
pub fn follow_targets(cache: &Cache, order: &[Id<GuildMarker>], viewer: Id<UserMarker>, announcement: Id<ChannelMarker>) -> Vec<(Id<ChannelMarker>, String, String)> {
    let mut out = Vec::new();
    for guild in order {
        let Some(found) = cache.guild(*guild) else { continue };
        let Some(ids) = cache.guild_channels(*guild) else { continue };
        let mut channels: Vec<_> = ids
            .iter()
            .filter_map(|id| cache.channel(*id))
            .filter(|channel| channel.id != announcement && channel.kind == ChannelType::GuildText)
            .filter(|channel| {
                cache.permissions().in_channel(viewer, channel.id).is_ok_and(|permissions| permissions.contains(Permissions::VIEW_CHANNEL | Permissions::MANAGE_WEBHOOKS))
            })
            .map(|channel| (channel.position.unwrap_or(0), channel.id, channel.name.clone().unwrap_or_default()))
            .collect();
        channels.sort();
        out.extend(channels.into_iter().map(|(_, id, name)| (id, name, found.name().to_owned())));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_silent_messages() {
        assert_eq!(silent("@silent hi there"), Some("hi there"));
        assert_eq!(silent("@silent"), Some(""));
        assert_eq!(silent("@silently"), None);
        assert_eq!(silent("hi @silent"), None);
    }

    #[test]
    fn builds_forwards() {
        let body = forward_body(Some(Id::new(1)), Id::new(2), Id::new(3));
        assert_eq!(body, json!({"message_reference": {"type": 1, "message_id": "3", "channel_id": "2", "guild_id": "1"}}));
        let body = forward_body(None, Id::new(2), Id::new(3));
        assert!(body["message_reference"].get("guild_id").is_none());
    }
}
