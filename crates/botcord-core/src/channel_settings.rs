//! Channel settings: editing a channel, its permission overrides and its
//! invites. Overrides are saved one target at a time, as Discord takes them.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use twilight_model::{
    channel::{
        ChannelType,
        permission_overwrite::{PermissionOverwrite, PermissionOverwriteType},
    },
    guild::Permissions,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, UserMarker},
    },
    user::User,
};

use crate::server_settings::{PermissionInfo, ROLE_PERMISSIONS, TEXT_CHANNEL_PERMISSIONS, send_empty, send_json};
use crate::session::{Api, ApiFuture, Cache, RawMethod};

/// Changes the channel: only the fields in `changes`.
pub fn edit_channel(api: &Arc<dyn Api>, channel: Id<ChannelMarker>, changes: Value) -> ApiFuture<()> {
    send_empty(api, RawMethod::Patch, format!("channels/{channel}"), Some(changes), None)
}

pub fn delete_channel(api: &Arc<dyn Api>, channel: Id<ChannelMarker>) -> ApiFuture<()> {
    send_empty(api, RawMethod::Delete, format!("channels/{channel}"), None, None)
}

fn kind_number(kind: PermissionOverwriteType) -> u8 {
    match kind {
        PermissionOverwriteType::Member => 1,
        _ => 0,
    }
}

/// Saves `after` over `before`: changed and new overrides are put, gone
/// ones deleted, one request each. Ones that only grant go first, so a
/// deny can't lock the bot out before its own access is saved.
pub fn save_overrides(api: &Arc<dyn Api>, channel: Id<ChannelMarker>, before: &[PermissionOverwrite], after: &[PermissionOverwrite]) -> ApiFuture<()> {
    let mut calls = Vec::new();
    let mut after: Vec<&PermissionOverwrite> = after.iter().collect();
    after.sort_by_key(|entry| !entry.deny.is_empty());
    for entry in after.iter().copied() {
        if before.iter().any(|old| old == entry) {
            continue;
        }
        let body = json!({"type": kind_number(entry.kind), "allow": entry.allow.bits().to_string(), "deny": entry.deny.bits().to_string()});
        calls.push(send_empty(api, RawMethod::Put, format!("channels/{channel}/permissions/{}", entry.id), Some(body), None));
    }
    for old in before {
        if !after.iter().any(|entry| entry.id == old.id) {
            calls.push(send_empty(api, RawMethod::Delete, format!("channels/{channel}/permissions/{}", old.id), None, None));
        }
    }
    Box::pin(async move {
        for call in calls {
            call.await?;
        }
        Ok(())
    })
}

/// Whether two lists hold the same overrides, in any order.
pub fn same_overrides(a: &[PermissionOverwrite], b: &[PermissionOverwrite]) -> bool {
    let set = |list: &[PermissionOverwrite]| {
        let mut list: Vec<_> = list.iter().filter(|entry| !entry.allow.is_empty() || !entry.deny.is_empty()).map(|entry| (entry.id, kind_number(entry.kind), entry.allow.bits(), entry.deny.bits())).collect();
        list.sort();
        list
    };
    set(a) == set(b)
}

/// Whether the channel's overrides match its category's, if it has one.
pub fn synced(cache: &Cache, channel: Id<ChannelMarker>) -> Option<bool> {
    let channel = cache.channel(channel)?;
    let parent = cache.channel(channel.parent_id?)?;
    Some(same_overrides(channel.permission_overwrites.as_deref().unwrap_or_default(), parent.permission_overwrites.as_deref().unwrap_or_default()))
}

/// What the bot may do in the channel.
pub fn permissions_in(cache: &Cache, channel: Id<ChannelMarker>, bot: Id<UserMarker>) -> Permissions {
    cache.permissions().in_channel(bot, channel).unwrap_or(Permissions::empty())
}

/// The permissions a channel of `kind` can override, grouped.
pub fn permission_groups(kind: ChannelType) -> Vec<(&'static str, Vec<&'static PermissionInfo>)> {
    let text = || TEXT_CHANNEL_PERMISSIONS.iter().map(|(name, list)| (*name, list.iter().collect::<Vec<_>>()));
    let voice = || ROLE_PERMISSIONS.iter().filter(|(name, _)| *name == "Voice Channel Permissions").map(|(name, list)| (*name, list.iter().collect::<Vec<_>>()));
    match kind {
        ChannelType::GuildVoice | ChannelType::GuildStageVoice => {
            let mut groups: Vec<_> = text().filter(|(name, _)| matches!(*name, "General Channel Permissions" | "Membership Permissions")).collect();
            groups.extend(voice());
            groups
        }
        ChannelType::GuildCategory => text().chain(voice()).collect(),
        _ => text().collect(),
    }
}

/// Whether @everyone can't see the channel.
pub fn is_private(overrides: &[PermissionOverwrite], everyone: Id<twilight_model::id::marker::GenericMarker>) -> bool {
    overrides.iter().any(|entry| entry.id == everyone && entry.deny.contains(Permissions::VIEW_CHANNEL))
}

/// Slow mode choices, in seconds.
pub const SLOWMODES: &[(u16, &str)] = &[
    (0, "Off"), (5, "5s"), (10, "10s"), (15, "15s"), (30, "30s"), (60, "1m"), (120, "2m"), (300, "5m"), (600, "10m"), (900, "15m"),
    (1800, "30m"), (3600, "1h"), (7200, "2h"), (21600, "6h"),
];

/// Bitrates a voice channel can use without boosts, in bits a second.
pub const BITRATES: &[(u32, &str)] = &[(8000, "8kbps"), (32000, "32kbps"), (64000, "64kbps"), (96000, "96kbps")];

/// An invite, read loosely.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Invite {
    pub code: String,
    #[serde(default)]
    pub uses: u64,
    #[serde(default)]
    pub max_uses: u64,
    /// Seconds it lasts; 0 is forever.
    #[serde(default)]
    pub max_age: u64,
    #[serde(default)]
    pub temporary: bool,
    pub created_at: Option<String>,
    pub inviter: Option<User>,
    /// Where it leads, in a server's list of invites.
    pub channel: Option<InviteChannel>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct InviteChannel {
    pub id: String,
    pub name: Option<String>,
}

impl Invite {
    /// When it runs out, in milliseconds since 1970, if it does.
    pub fn expires_ms(&self) -> Option<i64> {
        if self.max_age == 0 {
            return None;
        }
        let created: jiff::Timestamp = self.created_at.as_deref()?.parse().ok()?;
        Some(created.as_millisecond() + self.max_age as i64 * 1000)
    }
}

/// How long until `ms`, like Discord's invite table: "6d 23h", "41m".
pub fn countdown(ms: i64, now_ms: i64) -> String {
    let left = (ms - now_ms).max(0) / 1000;
    let (days, hours, minutes) = (left / 86_400, left % 86_400 / 3600, left % 3600 / 60);
    match (days, hours) {
        (0, 0) => format!("{}m", minutes.max(1)),
        (0, _) => format!("{hours}h {minutes}m"),
        _ => format!("{days}d {hours}h"),
    }
}

pub fn invites(api: &Arc<dyn Api>, channel: Id<ChannelMarker>) -> ApiFuture<Vec<Invite>> {
    send_json(api, RawMethod::Get, format!("channels/{channel}/invites"), None, None)
}

/// Every invite to the server.
pub fn guild_invites(api: &Arc<dyn Api>, guild: Id<GuildMarker>) -> ApiFuture<Vec<Invite>> {
    send_json(api, RawMethod::Get, format!("guilds/{guild}/invites"), None, None)
}

/// The server widget's settings.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Widget {
    #[serde(default)]
    pub enabled: bool,
    pub channel_id: Option<String>,
}

pub fn widget(api: &Arc<dyn Api>, guild: Id<GuildMarker>) -> ApiFuture<Widget> {
    send_json(api, RawMethod::Get, format!("guilds/{guild}/widget"), None, None)
}

pub fn edit_widget(api: &Arc<dyn Api>, guild: Id<GuildMarker>, enabled: bool, channel: Option<Id<ChannelMarker>>) -> ApiFuture<Widget> {
    send_json(api, RawMethod::Patch, format!("guilds/{guild}/widget"), Some(json!({"enabled": enabled, "channel_id": channel.map(|id| id.to_string())})), None)
}

pub fn create_invite(api: &Arc<dyn Api>, channel: Id<ChannelMarker>, max_age: u64, max_uses: u64) -> ApiFuture<Invite> {
    send_json(api, RawMethod::Post, format!("channels/{channel}/invites"), Some(json!({"max_age": max_age, "max_uses": max_uses, "unique": true})), None)
}

pub fn delete_invite(api: &Arc<dyn Api>, code: &str) -> ApiFuture<()> {
    send_empty(api, RawMethod::Delete, format!("invites/{code}"), None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(id: u64, member: bool, allow: u64, deny: u64) -> PermissionOverwrite {
        PermissionOverwrite {
            id: Id::new(id),
            kind: if member { PermissionOverwriteType::Member } else { PermissionOverwriteType::Role },
            allow: Permissions::from_bits_truncate(allow),
            deny: Permissions::from_bits_truncate(deny),
        }
    }

    #[test]
    fn compares_overrides_in_any_order() {
        let a = [entry(1, false, 1024, 0), entry(2, true, 0, 2048)];
        let b = [entry(2, true, 0, 2048), entry(1, false, 1024, 0), entry(3, false, 0, 0)];
        assert!(same_overrides(&a, &b));
        assert!(!same_overrides(&a, &[entry(1, false, 1024, 0)]));
    }

    #[test]
    fn counts_down_to_expiry() {
        let invite = Invite { code: "abc".into(), uses: 0, max_uses: 0, max_age: 604_800, temporary: false, created_at: Some("2026-12-14T12:00:00Z".into()), inviter: None, channel: None };
        let created = jiff::Timestamp::from_second(1_797_249_600).unwrap().as_millisecond();
        assert_eq!(invite.expires_ms(), Some(created + 604_800_000));
        assert_eq!(countdown(created + 604_800_000, created + 3_600_000), "6d 23h");
        assert_eq!(countdown(created + 90_000, created), "1m");
        assert_eq!(countdown(created + 7_500_000, created), "2h 5m");
    }

    #[test]
    fn voice_channels_get_voice_permissions() {
        let names: Vec<_> = permission_groups(ChannelType::GuildVoice).into_iter().map(|(name, _)| name).collect();
        assert_eq!(names, ["General Channel Permissions", "Membership Permissions", "Voice Channel Permissions"]);
    }
}
