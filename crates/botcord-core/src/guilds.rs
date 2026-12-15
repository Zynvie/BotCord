//! Reading servers and their channels out of the cache in the order and
//! shape the UI shows them.

use twilight_model::{
    channel::ChannelType,
    guild::Permissions,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, UserMarker},
    },
};

use crate::session::Cache;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct GuildSummary {
    pub id: Id<GuildMarker>,
    pub name: String,
    /// The server icon on Discord's CDN, if it has one.
    pub icon_url: Option<String>,
}

pub fn guild(cache: &Cache, id: Id<GuildMarker>) -> Option<GuildSummary> {
    let guild = cache.guild(id)?;
    Some(GuildSummary {
        id,
        name: guild.name().to_owned(),
        icon_url: guild.icon().map(|icon| crate::messages::guild_icon_url(id, *icon, 96)),
    })
}

/// What Discord shows on a server without an icon: the first letter of each
/// word, e.g. "Rust Café" becomes "RC".
pub fn initials(name: &str) -> String {
    name.split_whitespace()
        .filter_map(|word| word.chars().next())
        .take(5)
        .collect()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SidebarChannel {
    pub id: Id<ChannelMarker>,
    pub name: String,
    pub kind: ChannelType,
    pub topic: Option<String>,
    pub position: i32,
    pub parent: Option<Id<ChannelMarker>>,
}

impl SidebarChannel {
    /// Voice and stage channels go below text channels in each category.
    pub fn is_voice(&self) -> bool {
        matches!(self.kind, ChannelType::GuildVoice | ChannelType::GuildStageVoice)
    }

    /// Whether it has a chat to show: text channels, threads, DMs and the
    /// chat beside voice channels. Forums show their posts instead.
    pub fn can_open(&self) -> bool {
        matches!(
            self.kind,
            ChannelType::GuildText
                | ChannelType::GuildAnnouncement
                | ChannelType::Private
                | ChannelType::PublicThread
                | ChannelType::PrivateThread
                | ChannelType::AnnouncementThread
                | ChannelType::GuildVoice
                | ChannelType::GuildStageVoice
        )
    }

    /// Whether it can be picked in the sidebar: what can open, and forums.
    pub fn can_select(&self) -> bool {
        self.can_open() || crate::threads::is_forum(self.kind)
    }

    /// Whether threads can be started in it.
    pub fn has_threads(&self) -> bool {
        matches!(self.kind, ChannelType::GuildText | ChannelType::GuildAnnouncement)
    }

    pub fn is_thread(&self) -> bool {
        self.kind.is_thread()
    }

    pub fn is_category(&self) -> bool {
        self.kind == ChannelType::GuildCategory
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChannelGroup {
    /// `None` for the channels above the first category.
    pub category: Option<SidebarChannel>,
    pub channels: Vec<SidebarChannel>,
}

/// Whether `viewer` may post in a channel.
pub fn can_send(cache: &Cache, channel: Id<ChannelMarker>, viewer: Id<UserMarker>) -> bool {
    // Threads have their own permission, and a locked one only takes
    // messages from those who can manage threads.
    let thread = cache.channel(channel).filter(|channel| channel.kind.is_thread()).map(|channel| {
        channel.thread_metadata.as_ref().is_some_and(|metadata| metadata.locked)
    });
    let needed = match thread {
        Some(locked) => in_thread(locked),
        None => Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES,
    };
    cache.permissions().in_channel(viewer, channel).is_ok_and(|permissions| permissions.contains(needed))
}

/// What posting in a thread takes.
fn in_thread(locked: bool) -> Permissions {
    let needed = Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES_IN_THREADS;
    if locked { needed | Permissions::MANAGE_THREADS } else { needed }
}

/// Like `can_send`, for a thread the cache doesn't have, such as an archived
/// one: posting there unarchives it.
pub fn can_send_in_thread(cache: &Cache, parent: Id<ChannelMarker>, locked: bool, viewer: Id<UserMarker>) -> bool {
    cache.permissions().in_channel(viewer, parent).is_ok_and(|permissions| permissions.contains(in_thread(locked)))
}

/// Whether `viewer` may start public threads in a channel, or posts in a forum.
pub fn can_start_threads(cache: &Cache, channel: Id<ChannelMarker>, viewer: Id<UserMarker>) -> bool {
    let forum = cache.channel(channel).is_some_and(|channel| crate::threads::is_forum(channel.kind));
    let needed = if forum {
        Permissions::VIEW_CHANNEL | Permissions::SEND_MESSAGES
    } else {
        Permissions::VIEW_CHANNEL | Permissions::CREATE_PUBLIC_THREADS
    };
    cache.permissions().in_channel(viewer, channel).is_ok_and(|permissions| permissions.contains(needed))
}

/// Whether `viewer` may delete other people's messages in a channel.
pub fn can_manage_messages(cache: &Cache, channel: Id<ChannelMarker>, viewer: Id<UserMarker>) -> bool {
    cache.permissions().in_channel(viewer, channel).is_ok_and(|permissions| permissions.contains(Permissions::MANAGE_MESSAGES))
}

/// What `viewer` may do to `target` in a server: kick, ban and time them
/// out. Discord only allows it on members whose highest role is below the
/// viewer's, and never on the owner.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Moderation {
    pub kick: bool,
    pub ban: bool,
    pub timeout: bool,
    /// Changing their nickname, or the bot's own.
    pub nickname: bool,
}

impl Moderation {
    /// Whether kicking, banning or timing out is allowed.
    pub fn any(self) -> bool {
        self.kick || self.ban || self.timeout
    }
}

pub fn moderation(cache: &Cache, guild: Id<GuildMarker>, viewer: Id<UserMarker>, target: Id<UserMarker>) -> Moderation {
    let Some(server) = cache.guild(guild) else { return Moderation::default() };
    let owner = server.owner_id();
    let permissions = cache.permissions().root(viewer, guild).unwrap_or(Permissions::empty());
    if target == viewer {
        let nickname = permissions.intersects(Permissions::CHANGE_NICKNAME | Permissions::MANAGE_NICKNAMES);
        return Moderation { nickname, ..Moderation::default() };
    }
    if target == owner {
        return Moderation::default();
    }
    let highest = |user: Id<UserMarker>| {
        cache.member(guild, user).map_or(0, |member| {
            member.roles().iter().filter_map(|role| cache.role(*role)).map(|role| role.position).max().unwrap_or(0)
        })
    };
    if viewer != owner && highest(viewer) <= highest(target) {
        return Moderation::default();
    }
    // Timeouts can't be put on admins.
    let target_admin = cache.permissions().root(target, guild).is_ok_and(|permissions| permissions.contains(Permissions::ADMINISTRATOR));
    Moderation {
        kick: permissions.contains(Permissions::KICK_MEMBERS),
        ban: permissions.contains(Permissions::BAN_MEMBERS),
        timeout: permissions.contains(Permissions::MODERATE_MEMBERS) && !target_admin,
        nickname: permissions.contains(Permissions::MANAGE_NICKNAMES),
    }
}

/// Whether `viewer` may add new reactions in a channel. In DMs it always may.
pub fn can_react(cache: &Cache, channel: Id<ChannelMarker>, viewer: Id<UserMarker>) -> bool {
    if cache.channel(channel).is_some_and(|channel| channel.guild_id.is_none()) {
        return true;
    }
    cache.permissions().in_channel(viewer, channel).is_ok_and(|permissions| {
        permissions.contains(Permissions::ADD_REACTIONS | Permissions::READ_MESSAGE_HISTORY)
    })
}

/// Whether a message pings `viewer`: by name, with @everyone or @here, or
/// through one of its roles.
pub fn mentions(cache: &Cache, message: &twilight_model::channel::Message, viewer: Id<UserMarker>) -> bool {
    if message.mention_everyone || message.mentions.iter().any(|user| user.id == viewer) {
        return true;
    }
    if message.mention_roles.is_empty() {
        return false;
    }
    let Some(guild) = message.guild_id else { return false };
    cache.member(guild, viewer).is_some_and(|member| member.roles().iter().any(|role| message.mention_roles.contains(role)))
}

/// Where a Discord link to a channel or message leads: the server (`None`
/// for DMs), the channel and maybe the message.
pub fn parse_link(url: &str) -> Option<(Option<u64>, u64, Option<u64>)> {
    let rest = url.strip_prefix("https://").or_else(|| url.strip_prefix("http://"))?;
    let (host, path) = rest.split_once('/')?;
    let host = host.to_ascii_lowercase();
    let host = host.strip_prefix("ptb.").or_else(|| host.strip_prefix("canary.")).unwrap_or(&host);
    if host != "discord.com" && host != "discordapp.com" {
        return None;
    }
    let path = path.split(['?', '#']).next()?.trim_end_matches('/');
    let mut parts = path.strip_prefix("channels/")?.split('/');
    let guild = match parts.next()? {
        "@me" => None,
        id => Some(id.parse().ok().filter(|id| *id > 0)?),
    };
    let channel = parts.next()?.parse().ok().filter(|id| *id > 0)?;
    let message = match parts.next() {
        Some(id) => Some(id.parse().ok().filter(|id| *id > 0)?),
        None => None,
    };
    parts.next().is_none().then_some((guild, channel, message))
}

/// The channels `viewer` can see in a server, grouped by category in
/// Discord's order.
pub fn sidebar(cache: &Cache, guild: Id<GuildMarker>, viewer: Id<UserMarker>) -> Vec<ChannelGroup> {
    let Some(ids) = cache.guild_channels(guild) else {
        return Vec::new();
    };
    let permissions = cache.permissions();
    let can_view = |id| {
        permissions
            .in_channel(viewer, id)
            .is_ok_and(|permissions| permissions.contains(Permissions::VIEW_CHANNEL))
    };

    let channels = ids
        .iter()
        .filter_map(|id| cache.channel(*id))
        .filter(|channel| !channel.kind.is_thread())
        .map(|channel| SidebarChannel {
            id: channel.id,
            name: channel.name.clone().unwrap_or_default(),
            kind: channel.kind,
            topic: channel.topic.clone(),
            position: channel.position.unwrap_or_default(),
            parent: channel.parent_id,
        })
        .collect::<Vec<_>>();

    group_channels(channels, can_view)
}

/// Any channel or thread of a server the cache has, if `viewer` can see it.
pub fn channel(cache: &Cache, id: Id<ChannelMarker>, viewer: Id<UserMarker>) -> Option<SidebarChannel> {
    let channel = cache.channel(id)?;
    let visible = cache
        .permissions()
        .in_channel(viewer, id)
        .is_ok_and(|permissions| permissions.contains(Permissions::VIEW_CHANNEL));
    visible.then(|| SidebarChannel {
        id: channel.id,
        name: channel.name.clone().unwrap_or_default(),
        kind: channel.kind,
        topic: channel.topic.clone(),
        position: channel.position.unwrap_or_default(),
        parent: channel.parent_id,
    })
}

/// Sorts and groups channels: uncategorized ones first, then each category
/// by position; inside each, text channels above voice channels, then by
/// position and id. Categories with nothing visible in them are left out.
pub fn group_channels(
    channels: Vec<SidebarChannel>,
    can_view: impl Fn(Id<ChannelMarker>) -> bool,
) -> Vec<ChannelGroup> {
    let (mut categories, mut others): (Vec<_>, Vec<_>) =
        channels.into_iter().partition(SidebarChannel::is_category);
    categories.sort_by_key(|category| (category.position, category.id));
    others.retain(|channel| can_view(channel.id));
    others.sort_by_key(|channel| (channel.is_voice(), channel.position, channel.id));

    let in_category = |category: Option<Id<ChannelMarker>>, others: &[SidebarChannel]| {
        others
            .iter()
            .filter(|channel| {
                let parent = channel.parent.filter(|parent| categories.iter().any(|c| c.id == *parent));
                parent == category
            })
            .cloned()
            .collect::<Vec<_>>()
    };

    let mut groups = Vec::new();
    let top = in_category(None, &others);
    if !top.is_empty() {
        groups.push(ChannelGroup { category: None, channels: top });
    }
    for category in &categories {
        let channels = in_category(Some(category.id), &others);
        if !channels.is_empty() || can_view(category.id) {
            groups.push(ChannelGroup { category: Some(category.clone()), channels });
        }
    }
    groups
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_discord_links() {
        assert_eq!(parse_link("https://discord.com/channels/1/2/3"), Some((Some(1), 2, Some(3))));
        assert_eq!(parse_link("https://ptb.discord.com/channels/@me/2"), Some((None, 2, None)));
        assert_eq!(parse_link("https://discord.com/channels/1/2/"), Some((Some(1), 2, None)));
        assert_eq!(parse_link("https://discord.com/invite/abc"), None);
        assert_eq!(parse_link("https://example.com/channels/1/2"), None);
    }

    fn channel(id: u64, name: &str, kind: ChannelType, position: i32, parent: Option<u64>) -> SidebarChannel {
        SidebarChannel {
            id: Id::new(id),
            name: name.into(),
            kind,
            topic: None,
            position,
            parent: parent.map(Id::new),
        }
    }

    fn names(groups: &[ChannelGroup]) -> Vec<(Option<String>, Vec<String>)> {
        groups
            .iter()
            .map(|group| {
                (
                    group.category.as_ref().map(|c| c.name.clone()),
                    group.channels.iter().map(|c| c.name.clone()).collect(),
                )
            })
            .collect()
    }

    #[test]
    fn initials_take_each_word() {
        assert_eq!(initials("Rust Café"), "RC");
        assert_eq!(initials("zync"), "z");
        assert_eq!(initials("  Testing   Grounds "), "TG");
    }

    #[test]
    fn groups_in_discord_order() {
        use ChannelType::*;
        let channels = vec![
            channel(1, "Voice", GuildCategory, 1, None),
            channel(2, "Text", GuildCategory, 0, None),
            channel(3, "lounge", GuildVoice, 0, Some(1)),
            channel(4, "general", GuildText, 5, Some(2)),
            channel(5, "music", GuildVoice, 0, Some(2)),
            channel(6, "rules", GuildText, 1, Some(2)),
            channel(7, "welcome", GuildText, 9, None),
            channel(8, "orphan", GuildText, 0, Some(99)),
        ];
        let groups = group_channels(channels, |_| true);
        assert_eq!(
            names(&groups),
            vec![
                (None, vec!["orphan".into(), "welcome".into()]),
                (Some("Text".into()), vec!["rules".into(), "general".into(), "music".into()]),
                (Some("Voice".into()), vec!["lounge".into()]),
            ]
        );
    }

    #[test]
    fn hides_channels_and_empty_hidden_categories() {
        use ChannelType::*;
        let channels = vec![
            channel(1, "Staff", GuildCategory, 0, None),
            channel(2, "mod-chat", GuildText, 0, Some(1)),
            channel(3, "Empty", GuildCategory, 1, None),
            channel(4, "general", GuildText, 0, None),
        ];
        let groups = group_channels(channels, |id| id == Id::new(3) || id == Id::new(4));
        assert_eq!(
            names(&groups),
            vec![(None, vec!["general".into()]), (Some("Empty".into()), vec![])]
        );
    }
}

/// A server's own emoji, as the emoji picker lists it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerEmoji {
    pub id: u64,
    pub name: String,
    pub animated: bool,
    /// Whether `viewer` can send it in the channel the picker is for.
    pub usable: bool,
}

impl ServerEmoji {
    /// How it's written in a message.
    pub fn code(&self) -> String {
        format!("<{}:{}:{}>", if self.animated { "a" } else { "" }, self.name, self.id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerEmojis {
    pub guild: GuildSummary,
    pub emoji: Vec<ServerEmoji>,
}

/// The emoji of every server `viewer` is in, the channel's own server first
/// and the rest in `order` (the server list's), each marked with whether
/// it can be sent in `channel`: it has to be available, `viewer` needs one
/// of its roles if it's limited to some, and emoji from other servers need
/// Use External Emojis.
pub fn server_emojis(cache: &Cache, channel: Option<Id<ChannelMarker>>, viewer: Id<UserMarker>, order: &[Id<GuildMarker>]) -> Vec<ServerEmojis> {
    let here = channel.and_then(|channel| cache.channel(channel)).and_then(|channel| channel.guild_id);
    let external = match (channel, here) {
        (Some(channel), Some(_)) => {
            cache.permissions().in_channel(viewer, channel).is_ok_and(|permissions| permissions.contains(Permissions::USE_EXTERNAL_EMOJIS))
        }
        // In DMs a bot can use the emoji of every server it's in.
        _ => true,
    };
    let mut guilds: Vec<Id<GuildMarker>> = order.to_vec();
    for cached in cache.iter().guilds() {
        if !guilds.contains(&cached.id()) {
            guilds.push(cached.id());
        }
    }
    if let Some(here) = here {
        guilds.retain(|guild| *guild != here);
        guilds.insert(0, here);
    }
    guilds
        .into_iter()
        .filter_map(|guild| {
            let summary = self::guild(cache, guild)?;
            let ids = cache.guild_emojis(guild)?;
            let member_roles: Vec<_> = cache.member(guild, viewer).map(|member| member.roles().to_vec()).unwrap_or_default();
            let mut emoji: Vec<ServerEmoji> = ids
                .iter()
                .filter_map(|id| cache.emoji(*id))
                .map(|cached| ServerEmoji {
                    id: cached.id().get(),
                    name: cached.name().to_owned(),
                    animated: cached.animated(),
                    usable: cached.available()
                        && (cached.roles().is_empty() || cached.roles().iter().any(|role| member_roles.contains(role)))
                        && (Some(guild) == here || external),
                })
                .collect();
            if emoji.is_empty() {
                return None;
            }
            // Discord lists a server's emoji oldest first.
            emoji.sort_by_key(|emoji| emoji.id);
            Some(ServerEmojis { guild: summary, emoji })
        })
        .collect()
}

/// The stickers a bot can send in `channel`: its own server's, if they're
/// available. Bots can't send other servers' stickers.
pub fn server_stickers(cache: &Cache, channel: Id<ChannelMarker>) -> Option<(GuildSummary, Vec<crate::messages::Sticker>)> {
    let guild = cache.channel(channel)?.guild_id?;
    let ids = cache.guild_stickers(guild)?;
    let mut stickers: Vec<_> = ids
        .iter()
        .filter_map(|id| cache.sticker(*id))
        .filter(|sticker| sticker.available())
        .map(|sticker| crate::messages::Sticker {
            id: sticker.id().get(),
            name: sticker.name().to_owned(),
            format: crate::messages::sticker_format(sticker.format_type()),
        })
        .collect();
    stickers.sort_by_key(|sticker| sticker.id);
    Some((self::guild(cache, guild)?, stickers))
}
