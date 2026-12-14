//! Threads and forum posts. The gateway sends a server's active threads,
//! which the cache keeps; archived ones come from the REST API on request.

use std::cmp::Reverse;

use twilight_model::{
    channel::{Channel, ChannelFlags, ChannelType, forum::ForumTag},
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, TagMarker, UserMarker},
    },
};

use crate::{messages::snowflake_micros, session::Cache};

/// A thread, or a post in a forum, which is a thread too.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Thread {
    pub id: Id<ChannelMarker>,
    pub name: String,
    pub parent: Option<Id<ChannelMarker>>,
    pub guild: Option<Id<GuildMarker>>,
    /// Who started it.
    pub owner: Option<Id<UserMarker>>,
    /// Not counting the first message of a forum post.
    pub message_count: u32,
    pub archived: bool,
    pub locked: bool,
    pub private: bool,
    /// Microseconds since the Unix epoch.
    pub created: i64,
    /// Its newest message, or the thread itself without one, for sorting by
    /// activity.
    pub last_activity: u64,
    pub tags: Vec<Id<TagMarker>>,
    /// Pinned to the top of its forum.
    pub pinned: bool,
}

impl Thread {
    pub fn from_channel(channel: &Channel) -> Option<Self> {
        if !channel.kind.is_thread() {
            return None;
        }
        let metadata = channel.thread_metadata.as_ref();
        Some(Self {
            id: channel.id,
            name: channel.name.clone().unwrap_or_default(),
            parent: channel.parent_id,
            guild: channel.guild_id,
            owner: channel.owner_id,
            message_count: channel.message_count.unwrap_or_default(),
            archived: metadata.is_some_and(|metadata| metadata.archived),
            locked: metadata.is_some_and(|metadata| metadata.locked),
            private: channel.kind == ChannelType::PrivateThread,
            // Threads made before 2022 don't say; their id does.
            created: metadata
                .and_then(|metadata| metadata.create_timestamp)
                .map_or_else(|| snowflake_micros(channel.id.get()), |created| created.as_micros()),
            last_activity: channel.last_message_id.map_or(channel.id.get(), |id| id.get().max(channel.id.get())),
            tags: channel.applied_tags.clone().unwrap_or_default(),
            pinned: channel.flags.is_some_and(|flags| flags.contains(ChannelFlags::PINNED)),
        })
    }

    /// When it was last active, in microseconds.
    pub fn active_at(&self) -> i64 {
        snowflake_micros(self.last_activity)
    }
}

/// Any thread the cache has, archived or not.
pub fn thread(cache: &Cache, id: Id<ChannelMarker>) -> Option<Thread> {
    Thread::from_channel(&*cache.channel(id)?)
}

/// The active threads in `parent`, most recently active first.
pub fn active_threads(cache: &Cache, guild: Id<GuildMarker>, parent: Id<ChannelMarker>) -> Vec<Thread> {
    let Some(ids) = cache.guild_channels(guild) else { return Vec::new() };
    let mut threads: Vec<Thread> = ids
        .iter()
        .filter_map(|id| cache.channel(*id))
        .filter(|channel| channel.parent_id == Some(parent))
        .filter_map(|channel| Thread::from_channel(&channel))
        .filter(|thread| !thread.archived)
        .collect();
    threads.sort_by_key(|thread| Reverse(thread.last_activity));
    threads
}

/// A tag a forum's posts can have.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tag {
    pub id: Id<TagMarker>,
    pub name: String,
    /// A Unicode emoji, if it has one. Custom emoji aren't shown.
    pub emoji: Option<String>,
}

/// The tags of a forum, in the order its moderators put them.
pub fn forum_tags(cache: &Cache, forum: Id<ChannelMarker>) -> Vec<Tag> {
    let Some(channel) = cache.channel(forum) else { return Vec::new() };
    channel.available_tags.as_deref().unwrap_or_default().iter().map(tag).collect()
}

fn tag(tag: &ForumTag) -> Tag {
    Tag { id: tag.id, name: tag.name.clone(), emoji: tag.emoji_name.clone().filter(|_| tag.emoji_id.is_none()) }
}

/// How a forum's posts are listed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum PostOrder {
    #[default]
    Activity,
    Created,
}

impl PostOrder {
    pub fn label(self) -> &'static str {
        match self {
            Self::Activity => "Recent activity",
            Self::Created => "Creation date",
        }
    }

    pub fn other(self) -> Self {
        match self {
            Self::Activity => Self::Created,
            Self::Created => Self::Activity,
        }
    }
}

/// The posts to show: matching `query` in their title and having `tag` if
/// one is picked, the pinned one first and archived ones last, each in `order`.
pub fn list_posts(mut posts: Vec<Thread>, query: &str, tag: Option<Id<TagMarker>>, order: PostOrder) -> Vec<Thread> {
    let query = query.trim().to_lowercase();
    posts.retain(|post| {
        (query.is_empty() || post.name.to_lowercase().contains(&query)) && tag.is_none_or(|tag| post.tags.contains(&tag))
    });
    posts.sort_by_key(|post| {
        let when = match order {
            PostOrder::Activity => post.last_activity,
            PostOrder::Created => post.id.get(),
        };
        (!post.pinned, post.archived, Reverse(when))
    });
    posts.dedup_by_key(|post| post.id);
    posts
}

/// Whether a channel kind lists posts instead of messages.
pub fn is_forum(kind: ChannelType) -> bool {
    matches!(kind, ChannelType::GuildForum | ChannelType::GuildMedia)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn post(id: u64, name: &str, last: u64, archived: bool, tags: &[u64]) -> Thread {
        Thread {
            id: Id::new(id),
            name: name.into(),
            parent: None,
            guild: None,
            owner: None,
            message_count: 0,
            archived,
            locked: false,
            private: false,
            created: 0,
            last_activity: last,
            tags: tags.iter().map(|tag| Id::new(*tag)).collect(),
            pinned: false,
        }
    }

    fn names(posts: &[Thread]) -> Vec<&str> {
        posts.iter().map(|post| post.name.as_str()).collect()
    }

    #[test]
    fn lists_posts() {
        let posts = vec![
            post(1, "Old bug", 50, false, &[7]),
            post(2, "New idea", 20, false, &[8]),
            post(3, "Closed bug", 90, true, &[7]),
        ];
        assert_eq!(names(&list_posts(posts.clone(), "", None, PostOrder::Activity)), ["Old bug", "New idea", "Closed bug"]);
        assert_eq!(names(&list_posts(posts.clone(), "", None, PostOrder::Created)), ["New idea", "Old bug", "Closed bug"]);
        assert_eq!(names(&list_posts(posts.clone(), "BUG", None, PostOrder::Activity)), ["Old bug", "Closed bug"]);
        assert_eq!(names(&list_posts(posts, "", Some(Id::new(8)), PostOrder::Activity)), ["New idea"]);
    }
}
