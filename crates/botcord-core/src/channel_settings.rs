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

/// A slow mode's wait in words, like "5 seconds" or "1 hour".
pub fn slowmode_words(secs: u16) -> String {
    let (count, unit) = match secs {
        0..60 => (secs, "second"),
        60..3600 if secs.is_multiple_of(60) => (secs / 60, "minute"),
        3600.. if secs.is_multiple_of(3600) => (secs / 3600, "hour"),
        3600.. if secs.is_multiple_of(60) => (secs / 60, "minute"),
        _ => (secs, "second"),
    };
    format!("{count} {unit}{}", if count == 1 { "" } else { "s" })
}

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

/// The kinds of channel the Create Channel box offers, as Discord does.
pub const CREATABLE: [(ChannelType, &str, &str); 5] = [
    (ChannelType::GuildText, "Text", "Send messages, images, GIFs, emoji, opinions, and puns"),
    (ChannelType::GuildVoice, "Voice", "Hang out together with voice, video, and screen share"),
    (ChannelType::GuildForum, "Forum", "Create a space for organized discussions"),
    (ChannelType::GuildAnnouncement, "Announcement", "Important updates for people in and out of the server"),
    (ChannelType::GuildStageVoice, "Stage", "Host events with an audience"),
];

/// A name as Discord will keep it: text-like channels are lowercased, with
/// dashes for spaces.
pub fn clean_name(kind: ChannelType, name: &str) -> String {
    let name = name.trim();
    match kind {
        ChannelType::GuildText | ChannelType::GuildAnnouncement | ChannelType::GuildForum => name.to_lowercase().split_whitespace().collect::<Vec<_>>().join("-"),
        _ => name.to_owned(),
    }
}

/// Whether the bot can add, change and move the server's channels.
pub fn can_manage_channels(cache: &Cache, guild: Id<GuildMarker>, viewer: Id<UserMarker>) -> bool {
    cache.permissions().root(viewer, guild).is_ok_and(|permissions| permissions.contains(Permissions::MANAGE_CHANNELS))
}

/// Makes a channel, or a category, in `parent` if given. A private one is
/// hidden from @everyone.
pub fn create_channel(
    api: &Arc<dyn Api>,
    guild: Id<GuildMarker>,
    name: &str,
    kind: ChannelType,
    parent: Option<Id<ChannelMarker>>,
    private: bool,
) -> ApiFuture<twilight_model::channel::Channel> {
    let mut body = json!({"name": clean_name(kind, name), "type": u8::from(kind)});
    if let Some(parent) = parent.filter(|_| kind != ChannelType::GuildCategory) {
        body["parent_id"] = json!(parent.to_string());
    }
    if private {
        body["permission_overwrites"] = json!([{"id": guild.to_string(), "type": 0, "allow": "0", "deny": Permissions::VIEW_CHANNEL.bits().to_string()}]);
    }
    send_json(api, RawMethod::Post, format!("guilds/{guild}/channels"), Some(body), None)
}

/// A channel or category, as far as moving it goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Slot {
    pub id: Id<ChannelMarker>,
    pub category: bool,
    /// Voice channels sit below text ones in a category, whatever their
    /// position says.
    pub voice: bool,
    pub position: i32,
    pub parent: Option<Id<ChannelMarker>>,
}

/// One entry of the reorder request.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Move {
    pub id: Id<ChannelMarker>,
    pub position: i32,
    /// Set when it changes category; `Some(None)` takes it out of one.
    pub parent: Option<Option<Id<ChannelMarker>>>,
}

/// The server's channels and categories, for [`moves`].
pub fn slots(cache: &Cache, guild: Id<GuildMarker>) -> Vec<Slot> {
    let Some(ids) = cache.guild_channels(guild) else { return Vec::new() };
    ids.iter()
        .filter_map(|id| cache.channel(*id))
        .filter(|channel| !channel.kind.is_thread())
        .map(|channel| Slot {
            id: channel.id,
            category: channel.kind == ChannelType::GuildCategory,
            voice: matches!(channel.kind, ChannelType::GuildVoice | ChannelType::GuildStageVoice),
            position: channel.position.unwrap_or(0),
            parent: channel.parent_id,
        })
        .collect()
}

/// What changes when `dragged` is dropped on `target`: a category goes
/// above the target's category; a channel goes above the target channel,
/// or to the top of a category dropped on.
pub fn moves(slots: &[Slot], dragged: Id<ChannelMarker>, target: Id<ChannelMarker>) -> Vec<Move> {
    let (Some(moving), Some(onto)) = (slots.iter().find(|slot| slot.id == dragged), slots.iter().find(|slot| slot.id == target)) else { return Vec::new() };
    if dragged == target {
        return Vec::new();
    }
    let ordered = |mut list: Vec<Slot>| {
        list.sort_by_key(|slot| (slot.voice, slot.position, slot.id));
        list
    };
    let (parent, mut siblings, at) = if moving.category {
        let above = if onto.category { Some(onto.id) } else { onto.parent };
        let list = ordered(slots.iter().filter(|slot| slot.category && slot.id != dragged).copied().collect());
        let at = above.and_then(|above| list.iter().position(|slot| slot.id == above)).unwrap_or(0);
        (None, list, at)
    } else {
        let parent = if onto.category { Some(onto.id) } else { onto.parent };
        let list = ordered(slots.iter().filter(|slot| !slot.category && slot.parent == parent && slot.id != dragged).copied().collect());
        let at = if onto.category {
            // The top of its text channels, or of its voice channels.
            list.iter().position(|slot| slot.voice == moving.voice).unwrap_or(list.len())
        } else {
            list.iter().position(|slot| slot.id == target).unwrap_or(list.len())
        };
        (parent, list, at)
    };
    siblings.insert(at, *moving);
    let siblings = if moving.category { siblings } else { ordered_keep(siblings) };
    siblings
        .iter()
        .enumerate()
        .filter_map(|(position, slot)| {
            let position = position as i32;
            let moved_category = slot.id == dragged && !moving.category && slot.parent != parent;
            (slot.position != position || moved_category).then_some(Move {
                id: slot.id,
                position,
                parent: moved_category.then_some(parent),
            })
        })
        .collect()
}

/// Keeps text channels above voice ones without reordering within each.
fn ordered_keep(list: Vec<Slot>) -> Vec<Slot> {
    let (text, voice): (Vec<_>, Vec<_>) = list.into_iter().partition(|slot| !slot.voice);
    text.into_iter().chain(voice).collect()
}

/// Sends the new positions in one request.
pub fn reorder(api: &Arc<dyn Api>, guild: Id<GuildMarker>, moves: &[Move]) -> ApiFuture<()> {
    let body: Vec<Value> = moves
        .iter()
        .map(|change| {
            let mut entry = json!({"id": change.id.to_string(), "position": change.position});
            if let Some(parent) = change.parent {
                entry["parent_id"] = json!(parent.map(|parent| parent.to_string()));
                entry["lock_permissions"] = json!(false);
            }
            entry
        })
        .collect();
    send_empty(api, RawMethod::Patch, format!("guilds/{guild}/channels"), Some(Value::Array(body)), None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn words_slowmodes() {
        assert_eq!(slowmode_words(1), "1 second");
        assert_eq!(slowmode_words(5), "5 seconds");
        assert_eq!(slowmode_words(60), "1 minute");
        assert_eq!(slowmode_words(90), "90 seconds");
        assert_eq!(slowmode_words(7200), "2 hours");
        assert_eq!(slowmode_words(5400), "90 minutes");
    }

    fn slot(id: u64, category: bool, voice: bool, position: i32, parent: Option<u64>) -> Slot {
        Slot { id: Id::new(id), category, voice, position, parent: parent.map(Id::new) }
    }

    #[test]
    fn moves_channels() {
        let slots = [
            slot(1, true, false, 0, None),
            slot(2, true, false, 1, None),
            slot(10, false, false, 0, Some(1)),
            slot(11, false, false, 1, Some(1)),
            slot(12, false, true, 2, Some(1)),
            slot(20, false, false, 0, Some(2)),
        ];
        // 11 above 10.
        let found = moves(&slots, Id::new(11), Id::new(10));
        assert_eq!(found, vec![Move { id: Id::new(11), position: 0, parent: None }, Move { id: Id::new(10), position: 1, parent: None }]);
        // 20 into the first category, onto its header: to the top.
        let found = moves(&slots, Id::new(20), Id::new(1));
        assert!(found.contains(&Move { id: Id::new(20), position: 0, parent: Some(Some(Id::new(1))) }));
        // A voice channel dropped on a category goes to the top of its voice channels.
        let found = moves(&slots, Id::new(12), Id::new(2));
        assert_eq!(found, vec![Move { id: Id::new(12), position: 1, parent: Some(Some(Id::new(2))) }]);
        // The second category above the first.
        let found = moves(&slots, Id::new(2), Id::new(10));
        assert_eq!(found, vec![Move { id: Id::new(2), position: 0, parent: None }, Move { id: Id::new(1), position: 1, parent: None }]);
    }

    #[test]
    fn cleans_names() {
        assert_eq!(clean_name(ChannelType::GuildText, " Off Topic  Chat "), "off-topic-chat");
        assert_eq!(clean_name(ChannelType::GuildVoice, " Late Night "), "Late Night");
    }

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
