//! The quick switcher (Ctrl+K): find any channel, thread, DM or server by
//! name. As in Discord, a leading `#` looks only at text channels, `!` at
//! voice channels, `@` at DMs and `*` at servers.

use twilight_model::{
    channel::ChannelType,
    guild::Permissions,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, UserMarker},
    },
};

use crate::{dms::DmChannel, session::Cache};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HitKind {
    Text,
    Announcement,
    Forum,
    Thread,
    Voice,
    Stage,
    Dm,
    Server,
}

/// One thing the switcher can go to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hit {
    pub kind: HitKind,
    pub name: String,
    /// The server, or category, it's in, shown to the right.
    pub detail: Option<String>,
    pub guild: Option<Id<GuildMarker>>,
    /// `None` for a server.
    pub channel: Option<Id<ChannelMarker>>,
    /// A DM's person, or a server's icon.
    pub picture: Option<String>,
    pub user: Option<u64>,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Only {
    All,
    Text,
    Voice,
    Dms,
    Servers,
}

/// How well `name` fits `query`, lower is better: the whole name, its
/// start, a word's start, anywhere in it, or its letters in order.
fn score(name: &str, query: &str) -> Option<u8> {
    if query.is_empty() {
        return Some(5);
    }
    let name = name.to_lowercase();
    if name == query {
        return Some(0);
    }
    if name.starts_with(query) {
        return Some(1);
    }
    if name.split(|c: char| !c.is_alphanumeric()).any(|word| word.starts_with(query)) {
        return Some(2);
    }
    if name.contains(query) {
        return Some(3);
    }
    let mut letters = name.chars();
    query.chars().filter(|c| !c.is_whitespace()).all(|wanted| letters.any(|c| c == wanted)).then_some(4)
}

/// What `query` finds, best first. With nothing typed, `recent` channels
/// come first, then DMs.
pub fn search(
    cache: &Cache,
    order: &[Id<GuildMarker>],
    dms: &[DmChannel],
    viewer: Id<UserMarker>,
    query: &str,
    recent: &[Id<ChannelMarker>],
    limit: usize,
) -> Vec<Hit> {
    let query = query.trim();
    let (only, query) = match query.chars().next() {
        Some('#') => (Only::Text, &query[1..]),
        Some('!') => (Only::Voice, &query[1..]),
        Some('@') => (Only::Dms, &query[1..]),
        Some('*') => (Only::Servers, &query[1..]),
        _ => (Only::All, query),
    };
    let query = query.trim().to_lowercase();
    if query.is_empty() && only == Only::All {
        return recent_hits(cache, dms, viewer, recent, limit);
    }
    let mut found: Vec<(u8, usize, Hit)> = Vec::new();
    if matches!(only, Only::All | Only::Dms) {
        for dm in dms {
            let Some(rank) = [score(&dm.name, &query), score(&dm.username, &query)].into_iter().flatten().min() else { continue };
            found.push((rank, found.len(), dm_hit(dm)));
        }
    }
    for guild in order {
        let Some(server) = cache.guild(*guild) else { continue };
        let server_name = server.name().to_owned();
        if matches!(only, Only::All | Only::Servers)
            && let Some(rank) = score(&server_name, &query)
        {
            let picture = server.icon().map(|icon| crate::messages::guild_icon_url(*guild, *icon, 64));
            let hit = Hit { kind: HitKind::Server, name: server_name.clone(), detail: None, guild: Some(*guild), channel: None, picture, user: None };
            found.push((rank, found.len(), hit));
        }
        if matches!(only, Only::Dms | Only::Servers) {
            continue;
        }
        let Some(ids) = cache.guild_channels(*guild) else { continue };
        let mut channels: Vec<_> = ids.iter().filter_map(|id| cache.channel(*id)).collect();
        channels.sort_by_key(|channel| (channel.position.unwrap_or(0), channel.id));
        for channel in channels {
            let Some(kind) = kind_of(channel.kind) else { continue };
            let voice = matches!(kind, HitKind::Voice | HitKind::Stage);
            if (only == Only::Voice && !voice) || (only == Only::Text && voice) {
                continue;
            }
            let name = channel.name.clone().unwrap_or_default();
            let Some(rank) = score(&name, &query) else { continue };
            if !visible(cache, channel.id, viewer) {
                continue;
            }
            let hit = Hit { kind, name, detail: Some(server_name.clone()), guild: Some(*guild), channel: Some(channel.id), picture: None, user: None };
            found.push((rank, found.len(), hit));
        }
    }
    found.sort_by_key(|(rank, at, _)| (*rank, *at));
    found.into_iter().take(limit).map(|(_, _, hit)| hit).collect()
}

fn kind_of(kind: ChannelType) -> Option<HitKind> {
    Some(match kind {
        ChannelType::GuildText => HitKind::Text,
        ChannelType::GuildAnnouncement => HitKind::Announcement,
        ChannelType::GuildForum | ChannelType::GuildMedia => HitKind::Forum,
        ChannelType::PublicThread | ChannelType::PrivateThread | ChannelType::AnnouncementThread => HitKind::Thread,
        ChannelType::GuildVoice => HitKind::Voice,
        ChannelType::GuildStageVoice => HitKind::Stage,
        _ => return None,
    })
}

fn visible(cache: &Cache, channel: Id<ChannelMarker>, viewer: Id<UserMarker>) -> bool {
    cache.permissions().in_channel(viewer, channel).is_ok_and(|permissions| permissions.contains(Permissions::VIEW_CHANNEL))
}

fn dm_hit(dm: &DmChannel) -> Hit {
    Hit {
        kind: HitKind::Dm,
        name: dm.name.clone(),
        detail: Some(dm.username.clone()),
        guild: None,
        channel: Some(Id::new(dm.channel)),
        picture: Some(crate::messages::avatar_url(Id::new(dm.user), dm.avatar.as_deref().and_then(|hash| hash.parse().ok()), 64)),
        user: Some(dm.user),
    }
}

fn recent_hits(cache: &Cache, dms: &[DmChannel], viewer: Id<UserMarker>, recent: &[Id<ChannelMarker>], limit: usize) -> Vec<Hit> {
    let mut out: Vec<Hit> = recent
        .iter()
        .filter_map(|id| {
            let channel = cache.channel(*id)?;
            let guild = channel.guild_id?;
            let kind = kind_of(channel.kind)?;
            visible(cache, *id, viewer).then(|| Hit {
                kind,
                name: channel.name.clone().unwrap_or_default(),
                detail: cache.guild(guild).map(|guild| guild.name().to_owned()),
                guild: Some(guild),
                channel: Some(*id),
                picture: None,
                user: None,
            })
        })
        .collect();
    out.extend(dms.iter().map(dm_hit));
    out.truncate(limit);
    out
}

#[cfg(test)]
mod tests {
    use super::score;

    #[test]
    fn ranks_names() {
        assert_eq!(score("general", "general"), Some(0));
        assert_eq!(score("general", "gen"), Some(1));
        assert_eq!(score("bot-spam", "spam"), Some(2));
        assert_eq!(score("welcome", "come"), Some(3));
        assert_eq!(score("dev-log", "dlg"), Some(4));
        assert_eq!(score("rules", "xyz"), None);
    }
}
