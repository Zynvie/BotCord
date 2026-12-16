//! Server and channel settings: what the bot may change, and the requests
//! that change it. Requests go through [`Api::request`] as JSON, so each
//! setting doesn't need its own typed call.

use std::sync::Arc;

use serde::de::DeserializeOwned;
use serde_json::{Value, json};
use twilight_model::{
    guild::{Permissions, Role},
    id::{
        Id,
        marker::{GuildMarker, RoleMarker, UserMarker},
    },
};

use crate::session::{Api, ApiError, ApiFuture, Cache, RawMethod, RawResponse};

/// What Discord said, as an error the UI can show: its message, and the
/// first field it complained about.
pub(crate) fn refusal(response: &RawResponse) -> ApiError {
    if response.status == 403 {
        return ApiError::Forbidden;
    }
    let body: Value = serde_json::from_str(&response.body).unwrap_or(Value::Null);
    let mut message = body["message"].as_str().unwrap_or("Discord didn't accept that.").to_owned();
    if let Some(detail) = first_error(&body["errors"]) {
        message = detail;
    }
    ApiError::Rejected(message)
}

/// Discord nests field errors as `{"name": {"_errors": [{"message": ..}]}}`.
fn first_error(errors: &Value) -> Option<String> {
    let map = errors.as_object()?;
    if let Some(list) = map.get("_errors").and_then(Value::as_array) {
        return list.first().and_then(|error| error["message"].as_str()).map(str::to_owned);
    }
    map.values().find_map(first_error)
}

fn send(api: &Arc<dyn Api>, method: RawMethod, path: String, body: Option<Value>, reason: Option<String>) -> ApiFuture<String> {
    let call = api.request(method, path, body.map(|body| body.to_string()), reason);
    Box::pin(async move {
        let response = call.await?;
        if (200..300).contains(&response.status) { Ok(response.body) } else { Err(refusal(&response)) }
    })
}

pub(crate) fn send_json<T: DeserializeOwned + Send + 'static>(
    api: &Arc<dyn Api>,
    method: RawMethod,
    path: String,
    body: Option<Value>,
    reason: Option<String>,
) -> ApiFuture<T> {
    let call = send(api, method, path, body, reason);
    Box::pin(async move {
        let body = call.await?;
        serde_json::from_str(&body).map_err(|error| ApiError::Network(format!("Discord answered with something unexpected: {error}")))
    })
}

pub(crate) fn send_empty(api: &Arc<dyn Api>, method: RawMethod, path: String, body: Option<Value>, reason: Option<String>) -> ApiFuture<()> {
    let call = send(api, method, path, body, reason);
    Box::pin(async move { call.await.map(drop) })
}

/// Changes the server: only the fields in `changes`.
pub fn edit_guild(api: &Arc<dyn Api>, guild: Id<GuildMarker>, changes: Value) -> ApiFuture<()> {
    send_empty(api, RawMethod::Patch, format!("guilds/{guild}"), Some(changes), None)
}

pub fn create_role(api: &Arc<dyn Api>, guild: Id<GuildMarker>, name: &str) -> ApiFuture<Role> {
    send_json(api, RawMethod::Post, format!("guilds/{guild}/roles"), Some(json!({ "name": name })), None)
}

pub fn edit_role(api: &Arc<dyn Api>, guild: Id<GuildMarker>, role: Id<RoleMarker>, changes: Value) -> ApiFuture<Role> {
    send_json(api, RawMethod::Patch, format!("guilds/{guild}/roles/{role}"), Some(changes), None)
}

pub fn delete_role(api: &Arc<dyn Api>, guild: Id<GuildMarker>, role: Id<RoleMarker>) -> ApiFuture<()> {
    send_empty(api, RawMethod::Delete, format!("guilds/{guild}/roles/{role}"), None, None)
}

/// Moves roles: each gets the position given.
pub fn move_roles(api: &Arc<dyn Api>, guild: Id<GuildMarker>, positions: &[(Id<RoleMarker>, i64)]) -> ApiFuture<()> {
    let body = positions.iter().map(|(id, position)| json!({ "id": id.to_string(), "position": position })).collect();
    send_empty(api, RawMethod::Patch, format!("guilds/{guild}/roles"), Some(Value::Array(body)), None)
}

/// Takes the bot out of the server.
pub fn leave_guild(api: &Arc<dyn Api>, guild: Id<GuildMarker>) -> ApiFuture<()> {
    send_empty(api, RawMethod::Delete, format!("users/@me/guilds/{guild}"), None, None)
}

/// An image as Discord takes it in JSON: `data:image/png;base64,...`.
pub fn data_uri(bytes: &[u8], file_name: &str) -> String {
    let extension = file_name.rsplit('.').next().unwrap_or_default().to_ascii_lowercase();
    let mime = match extension.as_str() {
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "mp3" => "audio/mpeg",
        "ogg" => "audio/ogg",
        _ => "image/png",
    };
    format!("data:{mime};base64,{}", base64(bytes))
}

fn base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for index in 0..4 {
            if index <= chunk.len() {
                out.push(TABLE[(n >> (18 - 6 * index) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// The server's roles, highest first, as Discord lists them: by position,
/// then the older role first. @everyone is last.
pub fn roles(cache: &Cache, guild: Id<GuildMarker>) -> Vec<Role> {
    let mut roles: Vec<Role> = cache
        .guild_roles(guild)
        .map(|ids| ids.iter().filter_map(|id| cache.role(*id).map(|role| role.resource().clone())).collect())
        .unwrap_or_default();
    sort_roles(&mut roles, guild);
    roles
}

fn sort_roles(roles: &mut [Role], guild: Id<GuildMarker>) {
    roles.sort_by(|a, b| {
        let everyone = |role: &Role| role.id.cast() == guild;
        everyone(a).cmp(&everyone(b)).then(b.position.cmp(&a.position)).then(a.id.cmp(&b.id))
    });
}

/// How many people have each role, among the members the cache knows.
pub fn role_counts(cache: &Cache, guild: Id<GuildMarker>) -> std::collections::HashMap<Id<RoleMarker>, usize> {
    let mut counts = std::collections::HashMap::new();
    for user in cache.guild_members(guild).map(|ids| ids.iter().copied().collect::<Vec<_>>()).unwrap_or_default() {
        if let Some(member) = cache.member(guild, user) {
            for role in member.roles() {
                *counts.entry(*role).or_insert(0) += 1;
            }
        }
    }
    counts
}

/// What the bot may do with the server's settings, worked out once from
/// the cache.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Powers {
    /// The bot's permissions in the server, everything if it's an admin.
    pub permissions: Permissions,
    /// Owners can do anything, whatever the roles say.
    pub owner: bool,
    /// Where the bot's highest role sits, and its ID: roles at or above it
    /// can't be changed by it.
    pub top: (i64, Option<Id<RoleMarker>>),
}

impl Powers {
    pub fn of(cache: &Cache, guild: Id<GuildMarker>, bot: Id<UserMarker>) -> Self {
        let owner = cache.guild(guild).is_some_and(|guild| guild.owner_id() == bot);
        let mut permissions = cache.permissions().root(bot, guild).unwrap_or(Permissions::empty());
        if owner || permissions.contains(Permissions::ADMINISTRATOR) {
            permissions = Permissions::all();
        }
        let mut top = (0, None);
        if let Some(member) = cache.member(guild, bot) {
            let mut mine: Vec<Role> = member.roles().iter().filter_map(|id| cache.role(*id).map(|role| role.resource().clone())).collect();
            sort_roles(&mut mine, guild);
            if let Some(role) = mine.first() {
                top = (role.position, Some(role.id));
            }
        }
        Self { permissions, owner, top }
    }

    pub fn can(&self, permission: Permissions) -> bool {
        self.permissions.contains(permission)
    }

    /// Whether the bot may change this role: it needs Manage Roles, and the
    /// role has to be below its own highest one. A role at the same
    /// position doesn't count: Discord compares positions only. Roles that
    /// belong to an integration or a bot can only be renamed and recolored
    /// by anyone, so they count too.
    pub fn can_edit_role(&self, role: &Role, guild: Id<GuildMarker>) -> bool {
        if !self.can(Permissions::MANAGE_ROLES) {
            return false;
        }
        if self.owner || role.id.cast() == guild {
            return true;
        }
        role.position < self.top.0
    }

    /// Whether the bot may hand out a permission: it has to have it.
    pub fn can_grant(&self, permission: Permissions) -> bool {
        self.permissions.contains(permission)
    }
}

/// One permission as the role and channel pages list it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PermissionInfo {
    pub flag: Permissions,
    pub name: &'static str,
    pub description: &'static str,
}

const fn info(flag: Permissions, name: &'static str, description: &'static str) -> PermissionInfo {
    PermissionInfo { flag, name, description }
}

/// The role page's permissions, grouped like Discord groups them.
pub const ROLE_PERMISSIONS: &[(&str, &[PermissionInfo])] = &[
    ("General Server Permissions", &[
        info(Permissions::VIEW_CHANNEL, "View Channels", "Allows members to view channels by default (excluding private channels)."),
        info(Permissions::MANAGE_CHANNELS, "Manage Channels", "Allows members to create, edit, or delete channels."),
        info(Permissions::MANAGE_ROLES, "Manage Roles", "Allows members to create new roles and edit or delete roles lower than their highest role."),
        info(Permissions::CREATE_GUILD_EXPRESSIONS, "Create Expressions", "Allows members to add custom emoji, stickers, and sounds in this server."),
        info(Permissions::MANAGE_GUILD_EXPRESSIONS, "Manage Expressions", "Allows members to edit or remove custom emoji, stickers, and sounds in this server."),
        info(Permissions::VIEW_AUDIT_LOG, "View Audit Log", "Allows members to view a record of who made which changes in this server."),
        info(Permissions::VIEW_GUILD_INSIGHTS, "View Server Insights", "Allows members to view Server Insights."),
        info(Permissions::MANAGE_WEBHOOKS, "Manage Webhooks", "Allows members to create, edit, or delete webhooks, which can post messages from other apps or sites into this server."),
        info(Permissions::MANAGE_GUILD, "Manage Server", "Allows members to change this server's name, switch regions, view all invites, add apps and create and update AutoMod rules."),
    ]),
    ("Membership Permissions", &[
        info(Permissions::CREATE_INVITE, "Create Invite", "Allows members to invite new people to this server."),
        info(Permissions::CHANGE_NICKNAME, "Change Nickname", "Allows members to change their own nickname."),
        info(Permissions::MANAGE_NICKNAMES, "Manage Nicknames", "Allows members to change the nicknames of other members."),
        info(Permissions::KICK_MEMBERS, "Kick, Approve, and Reject Members", "Kick will remove other members from this server. Kicked members will be able to rejoin if they have another invite."),
        info(Permissions::BAN_MEMBERS, "Ban Members", "Allows members to permanently ban and delete the message history of other members from this server."),
        info(Permissions::MODERATE_MEMBERS, "Timeout Members", "When you put a user in timeout they will not be able to send messages in chat, reply within threads, react to messages, or speak in voice."),
    ]),
    ("Text Channel Permissions", &[
        info(Permissions::SEND_MESSAGES, "Send Messages and Create Posts", "Allows members to send messages in text channels and create posts in forum channels."),
        info(Permissions::SEND_MESSAGES_IN_THREADS, "Send Messages in Threads and Posts", "Allows members to send messages in threads and in posts on forum channels."),
        info(Permissions::CREATE_PUBLIC_THREADS, "Create Public Threads", "Allows members to create threads that everyone in a channel can view."),
        info(Permissions::CREATE_PRIVATE_THREADS, "Create Private Threads", "Allows members to create invite-only threads."),
        info(Permissions::EMBED_LINKS, "Embed Links", "Allows links that members share to show embedded content in text channels."),
        info(Permissions::ATTACH_FILES, "Attach Files", "Allows members to upload files or media in text channels."),
        info(Permissions::ADD_REACTIONS, "Add Reactions", "Allows members to add new emoji reactions to a message."),
        info(Permissions::USE_EXTERNAL_EMOJIS, "Use External Emoji", "Allows members to use emoji from other servers, if they're a Discord Nitro member."),
        info(Permissions::USE_EXTERNAL_STICKERS, "Use External Stickers", "Allows members to use stickers from other servers, if they're a Discord Nitro member."),
        info(Permissions::MENTION_EVERYONE, "Mention @everyone, @here, and All Roles", "Allows members to use @everyone or @here, and to @mention all roles, even if the role's \"Allow anyone to mention this role\" permission is disabled."),
        info(Permissions::MANAGE_MESSAGES, "Manage Messages", "Allows members to delete messages by other members."),
        info(Permissions::PIN_MESSAGES, "Pin Messages", "Allows members to pin or unpin any message."),
        info(Permissions::BYPASS_SLOWMODE, "Bypass Slowmode", "Allows members to send messages without being affected by slowmode."),
        info(Permissions::MANAGE_THREADS, "Manage Threads and Posts", "Allows members to rename, delete, close, and turn on slow mode for threads and posts."),
        info(Permissions::READ_MESSAGE_HISTORY, "Read Message History", "Allows members to read previous messages sent in channels."),
        info(Permissions::SEND_TTS_MESSAGES, "Send Text-to-Speech Messages", "Allows members to send text-to-speech messages by starting a message with /tts."),
        info(Permissions::SEND_VOICE_MESSAGES, "Send Voice Messages", "Allows members to send voice messages."),
        info(Permissions::SEND_POLLS, "Create Polls", "Allows members to create polls."),
    ]),
    ("Voice Channel Permissions", &[
        info(Permissions::CONNECT, "Connect", "Allows members to join voice channels and hear others."),
        info(Permissions::SPEAK, "Speak", "Allows members to talk in voice channels."),
        info(Permissions::STREAM, "Video", "Allows members to share their video, screen share, or stream a game in this server."),
        info(Permissions::USE_SOUNDBOARD, "Use Soundboard", "Allows members to send sounds from the server soundboard."),
        info(Permissions::USE_EXTERNAL_SOUNDS, "Use External Sounds", "Allows members to use sounds from other servers, if they're a Discord Nitro member."),
        info(Permissions::USE_VAD, "Use Voice Activity", "Allows members to speak in voice channels by simply talking."),
        info(Permissions::PRIORITY_SPEAKER, "Priority Speaker", "Allows members to be more easily heard in voice channels."),
        info(Permissions::MUTE_MEMBERS, "Mute Members", "Allows members to mute other members in voice channels for everyone."),
        info(Permissions::DEAFEN_MEMBERS, "Deafen Members", "Allows members to deafen other members in voice channels."),
        info(Permissions::MOVE_MEMBERS, "Move Members", "Allows members to disconnect or move other members between voice channels."),
    ]),
    ("Apps Permissions", &[
        info(Permissions::USE_SLASH_COMMANDS, "Use Application Commands", "Allows members to use commands from applications, including slash commands and context menu commands."),
        info(Permissions::USE_EMBEDDED_ACTIVITIES, "Use Activities", "Allows members to use Activities."),
        info(Permissions::USE_EXTERNAL_APPS, "Use External Apps", "Allows apps that members have added to their account to post messages in this server."),
    ]),
    ("Events Permissions", &[
        info(Permissions::CREATE_EVENTS, "Create Events", "Allows members to create events."),
        info(Permissions::MANAGE_EVENTS, "Manage Events", "Allows members to edit and cancel events."),
    ]),
    ("Advanced Permissions", &[
        info(Permissions::ADMINISTRATOR, "Administrator", "Members with this permission will have every permission and will also bypass all channel specific permissions or restrictions. This is a dangerous permission to grant."),
    ]),
];

/// The permissions a channel's overrides can set, for text-like channels.
pub const TEXT_CHANNEL_PERMISSIONS: &[(&str, &[PermissionInfo])] = &[
    ("General Channel Permissions", &[
        info(Permissions::VIEW_CHANNEL, "View Channel", "Allows members to view this channel by default."),
        info(Permissions::MANAGE_CHANNELS, "Manage Channel", "Allows members to change this channel's name, description, and text settings. They can also delete the channel."),
        info(Permissions::MANAGE_ROLES, "Manage Permissions", "Allows members to change this channel's permissions."),
        info(Permissions::MANAGE_WEBHOOKS, "Manage Webhooks", "Allows members to create, edit, or delete webhooks in this channel."),
    ]),
    ("Membership Permissions", &[
        info(Permissions::CREATE_INVITE, "Create Invite", "Allows members to invite new people to this server."),
    ]),
    ("Text Channel Permissions", &[
        info(Permissions::SEND_MESSAGES, "Send Messages", "Allows members to send messages in this channel."),
        info(Permissions::SEND_MESSAGES_IN_THREADS, "Send Messages in Threads", "Allows members to send messages in threads."),
        info(Permissions::CREATE_PUBLIC_THREADS, "Create Public Threads", "Allows members to create threads that everyone in a channel can view."),
        info(Permissions::CREATE_PRIVATE_THREADS, "Create Private Threads", "Allows members to create invite-only threads."),
        info(Permissions::EMBED_LINKS, "Embed Links", "Allows links that members share to show embedded content."),
        info(Permissions::ATTACH_FILES, "Attach Files", "Allows members to upload files or media."),
        info(Permissions::ADD_REACTIONS, "Add Reactions", "Allows members to add new emoji reactions to a message."),
        info(Permissions::USE_EXTERNAL_EMOJIS, "Use External Emoji", "Allows members to use emoji from other servers."),
        info(Permissions::USE_EXTERNAL_STICKERS, "Use External Stickers", "Allows members to use stickers from other servers."),
        info(Permissions::MENTION_EVERYONE, "Mention @everyone, @here, and All Roles", "Allows members to use @everyone or @here, and to @mention all roles."),
        info(Permissions::MANAGE_MESSAGES, "Manage Messages", "Allows members to delete messages by other members."),
        info(Permissions::PIN_MESSAGES, "Pin Messages", "Allows members to pin or unpin any message."),
        info(Permissions::BYPASS_SLOWMODE, "Bypass Slowmode", "Allows members to send messages without being affected by slowmode."),
        info(Permissions::MANAGE_THREADS, "Manage Threads", "Allows members to rename, delete, close, and turn on slow mode for threads."),
        info(Permissions::READ_MESSAGE_HISTORY, "Read Message History", "Allows members to read previous messages sent in this channel."),
        info(Permissions::SEND_TTS_MESSAGES, "Send Text-to-Speech Messages", "Allows members to send text-to-speech messages."),
        info(Permissions::SEND_VOICE_MESSAGES, "Send Voice Messages", "Allows members to send voice messages."),
        info(Permissions::SEND_POLLS, "Create Polls", "Allows members to create polls."),
    ]),
    ("Apps Permissions", &[
        info(Permissions::USE_SLASH_COMMANDS, "Use Application Commands", "Allows members to use commands from applications."),
        info(Permissions::USE_EXTERNAL_APPS, "Use External Apps", "Allows apps that members have added to their account to post messages here."),
    ]),
];

/// Every permission a role can have, for counting and searching.
pub fn all_role_permissions() -> impl Iterator<Item = &'static PermissionInfo> {
    ROLE_PERMISSIONS.iter().flat_map(|(_, list)| list.iter())
}

/// A role color as Discord stores it, 0 meaning no color.
pub fn color_hex(color: u32) -> String {
    format!("#{color:06X}")
}

/// Reads `#rrggbb`, `rrggbb` or `#rgb`.
pub fn parse_color(text: &str) -> Option<u32> {
    let hex = text.trim().trim_start_matches('#');
    match hex.len() {
        6 => u32::from_str_radix(hex, 16).ok(),
        3 => {
            let short = u32::from_str_radix(hex, 16).ok()?;
            let (r, g, b) = ((short >> 8) & 0xf, (short >> 4) & 0xf, short & 0xf);
            Some((r * 17) << 16 | (g * 17) << 8 | (b * 17))
        }
        _ => None,
    }
}

/// The colors Discord offers as swatches on the role page.
pub const ROLE_COLORS: [u32; 20] = [
    0x1abc9c, 0x2ecc71, 0x3498db, 0x9b59b6, 0xe91e63, 0xf1c40f, 0xe67e22, 0xe74c3c, 0x95a5a6, 0x607d8b,
    0x11806a, 0x1f8b4c, 0x206694, 0x71368a, 0xad1457, 0xc27c0e, 0xa84300, 0x992d22, 0x979c9f, 0x546e7a,
];

/// Where roles go when one is dragged: `order` is the roles the bot can
/// move, top first, as the list now shows them, and `ceiling` the position
/// of the bot's highest role (None for the owner). The roles take the
/// positions they already hold, so none ends up at or above the bot's own
/// role, which Discord refuses. Servers often have gaps and repeats in
/// their positions; repeats are spread out under the ceiling. Only roles
/// whose position changes are sent. None if they can't fit under it.
pub fn new_positions(roles: &[Role], order: &[Id<RoleMarker>], ceiling: Option<i64>) -> Option<Vec<(Id<RoleMarker>, i64)>> {
    let now = |id: &Id<RoleMarker>| roles.iter().find(|role| role.id == *id).map(|role| role.position);
    let mut slots: Vec<i64> = order.iter().filter_map(now).collect();
    slots.sort_unstable_by(|a, b| b.cmp(a));
    let below = |slot: &i64| *slot >= 1 && ceiling.is_none_or(|ceiling| *slot < ceiling);
    let distinct = slots.windows(2).all(|pair| pair[0] > pair[1]);
    if !distinct || !slots.iter().all(below) {
        let count = slots.len() as i64;
        if ceiling.is_some_and(|ceiling| count >= ceiling) {
            return None;
        }
        slots = (1..=count).rev().collect();
    }
    Some(order.iter().zip(slots).filter_map(|(id, slot)| (now(id)? != slot).then_some((*id, slot))).collect())
}

/// A permission override's setting for one permission.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Override {
    Deny,
    Inherit,
    Allow,
}

impl Override {
    pub fn of(allow: Permissions, deny: Permissions, flag: Permissions) -> Self {
        if allow.contains(flag) {
            Self::Allow
        } else if deny.contains(flag) {
            Self::Deny
        } else {
            Self::Inherit
        }
    }

    /// Sets it in an override's allow and deny.
    pub fn apply(self, allow: &mut Permissions, deny: &mut Permissions, flag: Permissions) {
        allow.remove(flag);
        deny.remove(flag);
        match self {
            Self::Allow => allow.insert(flag),
            Self::Deny => deny.insert(flag),
            Self::Inherit => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(id: u64, position: i64) -> Role {
        serde_json::from_value(json!({
            "id": id.to_string(), "name": format!("r{id}"), "color": 0, "colors": {"primary_color": 0}, "hoist": false, "managed": false,
            "mentionable": false, "permissions": "0", "position": position, "flags": 0,
        }))
        .unwrap()
    }

    #[test]
    fn sorts_roles_like_discord() {
        let guild = Id::new(1);
        let mut roles = vec![role(1, 0), role(5, 1), role(3, 2), role(4, 1)];
        sort_roles(&mut roles, guild);
        let ids: Vec<u64> = roles.iter().map(|role| role.id.get()).collect();
        assert_eq!(ids, [3, 4, 5, 1]);
    }

    #[test]
    fn edits_only_roles_below_its_own() {
        let guild = Id::new(1);
        let powers = Powers { permissions: Permissions::MANAGE_ROLES, owner: false, top: (3, Some(Id::new(30))) };
        assert!(powers.can_edit_role(&role(10, 2), guild));
        assert!(!powers.can_edit_role(&role(11, 4), guild));
        assert!(!powers.can_edit_role(&role(30, 3), guild));
        assert!(powers.can_edit_role(&role(1, 0), guild), "@everyone");
        let weak = Powers { permissions: Permissions::empty(), ..powers };
        assert!(!weak.can_edit_role(&role(10, 2), guild));
    }

    #[test]
    fn sends_only_moved_roles() {
        let roles = vec![role(2, 3), role(3, 2), role(4, 1)];
        let moved = new_positions(&roles, &[Id::new(3), Id::new(2), Id::new(4)], Some(4));
        assert_eq!(moved, Some(vec![(Id::new(3), 3), (Id::new(2), 2)]));
    }

    #[test]
    fn keeps_moved_roles_under_the_bots_own() {
        // Gaps: the roles keep the positions they had.
        let roles = vec![role(2, 9), role(3, 5), role(4, 2)];
        let moved = new_positions(&roles, &[Id::new(4), Id::new(2), Id::new(3)], Some(10));
        assert_eq!(moved, Some(vec![(Id::new(4), 9), (Id::new(2), 5), (Id::new(3), 2)]));
        // Repeats: spread out from 1, under the bot's role at 5.
        let roles = vec![role(2, 1), role(3, 1), role(4, 1)];
        let moved = new_positions(&roles, &[Id::new(4), Id::new(2), Id::new(3)], Some(5)).unwrap();
        assert_eq!(moved, [(Id::new(4), 3), (Id::new(2), 2)]);
        assert_eq!(new_positions(&roles, &[Id::new(4), Id::new(2), Id::new(3)], Some(2)), None);
    }

    #[test]
    fn encodes_images() {
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
        assert_eq!(data_uri(b"hi", "Icon.JPG"), "data:image/jpeg;base64,aGk=");
    }

    #[test]
    fn reads_colors() {
        assert_eq!(parse_color("#e67e22"), Some(0xe67e22));
        assert_eq!(parse_color("fff"), Some(0xffffff));
        assert_eq!(parse_color("nope"), None);
        assert_eq!(color_hex(0x3498db), "#3498DB");
    }

    #[test]
    fn sets_overrides() {
        let (mut allow, mut deny) = (Permissions::SEND_MESSAGES, Permissions::empty());
        Override::Deny.apply(&mut allow, &mut deny, Permissions::SEND_MESSAGES);
        assert_eq!(Override::of(allow, deny, Permissions::SEND_MESSAGES), Override::Deny);
        Override::Inherit.apply(&mut allow, &mut deny, Permissions::SEND_MESSAGES);
        assert_eq!((allow, deny), (Permissions::empty(), Permissions::empty()));
    }

    #[test]
    fn reads_discords_field_errors() {
        let response = RawResponse {
            status: 400,
            body: r#"{"message":"Invalid Form Body","code":50035,"errors":{"name":{"_errors":[{"code":"BASE_TYPE_MAX_LENGTH","message":"Must be 100 or fewer in length."}]}}}"#.into(),
        };
        assert_eq!(refusal(&response), ApiError::Rejected("Must be 100 or fewer in length.".into()));
        assert_eq!(refusal(&RawResponse { status: 403, body: String::new() }), ApiError::Forbidden);
    }
}
