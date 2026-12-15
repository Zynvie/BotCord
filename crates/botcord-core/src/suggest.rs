//! What the message box offers for an `@name` or `#channel` being typed, as
//! Discord does: members, then roles, then `@everyone` and `@here`; or the
//! server's channels.

use twilight_model::{
    channel::ChannelType,
    guild::Permissions,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, RoleMarker, UserMarker},
    },
};

use crate::{
    messages::{avatar_url, member_avatar_url},
    session::Cache,
};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Suggestion {
    User {
        id: Id<UserMarker>,
        /// Their name in the server.
        name: String,
        username: String,
        avatar_url: String,
        color: Option<u32>,
    },
    Role {
        id: Id<RoleMarker>,
        name: String,
        color: u32,
    },
    /// `@everyone` or `@here`, with what it does.
    Everyone { text: &'static str, about: &'static str },
    Channel {
        id: Id<ChannelMarker>,
        name: String,
        kind: ChannelType,
        /// The category it's in.
        category: Option<String>,
    },
}

impl Suggestion {
    /// What a typed query is matched against.
    fn names(&self) -> Vec<&str> {
        match self {
            Self::User { name, username, .. } => vec![name, username],
            Self::Role { name, .. } | Self::Channel { name, .. } => vec![name],
            Self::Everyone { text, .. } => vec![&text[1..]],
        }
    }
}

/// The `@` or `#` being typed just before the cursor: where it is, which,
/// and what follows it. It has to start a word, and what follows can't
/// have spaces in it.
pub fn typed(before: &str) -> Option<(usize, char, &str)> {
    let at = before.rfind(['@', '#'])?;
    let mark = before[at..].chars().next()?;
    let query = &before[at + 1..];
    let starts_word = before[..at].chars().next_back().is_none_or(char::is_whitespace);
    let plain = query.chars().all(|c| !c.is_whitespace() && !matches!(c, '@' | '#' | '<' | '>' | ':' | '`' | '*' | '~' | '|'));
    (starts_word && plain && query.chars().count() <= 32).then_some((at, mark, query))
}

/// How well `query` fits: names starting with it first, then names with a
/// word starting with it, then names holding it anywhere.
fn fit(names: &[&str], query: &str) -> Option<u8> {
    if query.is_empty() {
        return Some(0);
    }
    let query = query.to_lowercase();
    names
        .iter()
        .filter_map(|name| {
            let name = name.to_lowercase();
            if name.starts_with(&query) {
                Some(0)
            } else if name.split(|c: char| !c.is_alphanumeric()).any(|word| word.starts_with(&query)) {
                Some(1)
            } else {
                name.contains(&query).then_some(2)
            }
        })
        .min()
}

/// The best `most` of `candidates` for `query`. Each kind stays together, in
/// the order given; inside a kind, better fits and then names come first.
pub fn rank(candidates: Vec<Suggestion>, query: &str, most: usize) -> Vec<Suggestion> {
    let kind = |suggestion: &Suggestion| match suggestion {
        Suggestion::User { .. } => 0,
        Suggestion::Role { .. } => 1,
        Suggestion::Everyone { .. } => 2,
        Suggestion::Channel { .. } => 3,
    };
    let mut fitting: Vec<(u8, u8, String, Suggestion)> = candidates
        .into_iter()
        .filter_map(|suggestion| {
            let fit = fit(&suggestion.names(), query)?;
            Some((kind(&suggestion), fit, suggestion.names()[0].to_lowercase(), suggestion))
        })
        .collect();
    // Better fits win places, whatever their kind.
    fitting.sort_by(|a, b| (a.1, a.0, &a.2).cmp(&(b.1, b.0, &b.2)));
    fitting.truncate(most);
    fitting.sort_by(|a, b| (a.0, a.1, &a.2).cmp(&(b.0, b.1, &b.2)));
    fitting.into_iter().map(|(_, _, _, suggestion)| suggestion).collect()
}

/// Who and what `@query` can mention in `channel`: members who can see it,
/// roles `viewer` may ping, and `@everyone` and `@here` if it may ping those.
/// In a DM, the people in it.
pub fn people(cache: &Cache, guild: Option<Id<GuildMarker>>, channel: Id<ChannelMarker>, viewer: Id<UserMarker>, query: &str, most: usize) -> Vec<Suggestion> {
    let mut candidates = Vec::new();
    let Some(guild) = guild else {
        let recipients = cache.channel(channel).and_then(|channel| channel.recipients.clone()).unwrap_or_default();
        for user in recipients {
            candidates.push(Suggestion::User {
                id: user.id,
                name: user.global_name.clone().unwrap_or_else(|| user.name.clone()),
                username: user.name.clone(),
                avatar_url: avatar_url(user.id, user.avatar, 64),
                color: None,
            });
        }
        return rank(candidates, query, most);
    };
    let permissions = cache.permissions();
    let can_ping_all = permissions.in_channel(viewer, channel).is_ok_and(|permissions| permissions.contains(Permissions::MENTION_EVERYONE));
    for id in cache.guild_members(guild).map(|ids| ids.iter().copied().collect::<Vec<_>>()).unwrap_or_default() {
        // Only those who can see the channel, as Discord offers.
        if permissions.in_channel(id, channel).is_ok_and(|permissions| !permissions.contains(Permissions::VIEW_CHANNEL)) {
            continue;
        }
        let (Some(member), Some(user)) = (cache.member(guild, id), cache.user(id)) else { continue };
        candidates.push(Suggestion::User {
            id,
            name: member.nick().or(user.global_name.as_deref()).unwrap_or(&user.name).to_owned(),
            username: user.name.clone(),
            avatar_url: match member.avatar() {
                Some(hash) => member_avatar_url(guild, id, hash, 64),
                None => avatar_url(id, user.avatar, 64),
            },
            color: crate::members::role_color(cache, member.roles()),
        });
    }
    let mut roles: Vec<_> = cache.guild_roles(guild).map(|ids| ids.iter().filter_map(|id| cache.role(*id)).collect()).unwrap_or_default();
    roles.sort_by_key(|role| std::cmp::Reverse(role.position));
    for role in roles {
        // The everyone role is offered as @everyone below; roles that can't be
        // pinged by the bot would only show as text.
        if role.id.cast() == guild || role.managed && !role.mentionable || !(role.mentionable || can_ping_all) {
            continue;
        }
        candidates.push(Suggestion::Role { id: role.id, name: role.name.clone(), color: role.colors.primary_color });
    }
    if can_ping_all {
        candidates.push(Suggestion::Everyone { text: "@everyone", about: "Notify everyone who has permission to view this channel." });
        candidates.push(Suggestion::Everyone { text: "@here", about: "Notify everyone online who has permission to view this channel." });
    }
    rank(candidates, query, most)
}

/// The channels of `guild` that `viewer` can see, for `#query`. Categories
/// aren't offered.
pub fn channels(cache: &Cache, guild: Id<GuildMarker>, viewer: Id<UserMarker>, query: &str, most: usize) -> Vec<Suggestion> {
    let permissions = cache.permissions();
    let candidates = cache
        .guild_channels(guild)
        .map(|ids| ids.iter().filter_map(|id| cache.channel(*id)).collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter(|channel| channel.kind != ChannelType::GuildCategory && !channel.kind.is_thread())
        .filter(|channel| permissions.in_channel(viewer, channel.id).is_ok_and(|permissions| permissions.contains(Permissions::VIEW_CHANNEL)))
        .map(|channel| Suggestion::Channel {
            id: channel.id,
            name: channel.name.clone().unwrap_or_default(),
            kind: channel.kind,
            category: channel.parent_id.and_then(|parent| cache.channel(parent)?.name.clone()),
        })
        .collect();
    rank(candidates, query, most)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn user(id: u64, name: &str, username: &str) -> Suggestion {
        Suggestion::User { id: Id::new(id), name: name.into(), username: username.into(), avatar_url: String::new(), color: None }
    }

    fn role(id: u64, name: &str) -> Suggestion {
        Suggestion::Role { id: Id::new(id), name: name.into(), color: 0 }
    }

    fn shown(suggestions: &[Suggestion]) -> Vec<&str> {
        suggestions.iter().map(|suggestion| suggestion.names()[0]).collect()
    }

    #[test]
    fn finds_whats_typed() {
        assert_eq!(typed("hi @ze"), Some((3, '@', "ze")));
        assert_eq!(typed("@"), Some((0, '@', "")));
        assert_eq!(typed("see #gen"), Some((4, '#', "gen")));
        assert_eq!(typed("mail@home"), None);
        assert_eq!(typed("@ze and"), None);
        assert_eq!(typed("# heading"), None);
        assert_eq!(typed("a\n#rules"), Some((2, '#', "rules")));
    }

    #[test]
    fn ranks_by_fit_then_name() {
        let candidates = vec![user(1, "Zed", "zed"), user(2, "Freeze", "frz"), user(3, "Bob", "zebob"), role(4, "Zealots"), user(5, "Lazy Zebra", "lz")];
        assert_eq!(shown(&rank(candidates.clone(), "ze", 10)), ["Bob", "Zed", "Lazy Zebra", "Freeze", "Zealots"]);
        // The best fits keep their places when there's no room for all.
        assert_eq!(shown(&rank(candidates.clone(), "ze", 3)), ["Bob", "Zed", "Zealots"]);
        assert_eq!(rank(candidates, "nobody", 10), []);
        let everyone = Suggestion::Everyone { text: "@everyone", about: "" };
        assert_eq!(rank(vec![everyone.clone()], "ev", 10), [everyone]);
    }
}
