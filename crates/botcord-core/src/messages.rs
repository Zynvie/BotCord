//! Messages as the chat view shows them.

use jiff::{Timestamp, Zoned, civil::Date, tz::TimeZone};
use twilight_model::{
    channel::{Message, message::MessageType},
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker, UserMarker},
    },
    util::ImageHash,
};

/// The most characters a bot can put in one message.
pub const MAX_LENGTH: usize = 2000;

/// How far apart two messages from the same person can be and still be
/// shown as one group under a single name.
const GROUP_WINDOW_MICROS: i64 = 7 * 60 * 1_000_000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Author {
    pub id: Id<UserMarker>,
    /// Server nickname, else display name, else username.
    pub name: String,
    pub avatar_url: String,
    pub bot: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// What the person wrote.
    Text(String),
    /// Something Discord itself posts, like "joined the server", already
    /// worded without the author's name in front.
    System(String),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentLink {
    pub name: String,
    pub url: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChatMessage {
    pub id: Id<MessageMarker>,
    pub channel_id: Id<ChannelMarker>,
    pub author: Author,
    pub body: Body,
    /// Microseconds since the Unix epoch.
    pub timestamp: i64,
    pub edited: bool,
    /// Replies always start a new group, like in Discord.
    pub is_reply: bool,
    pub attachments: Vec<AttachmentLink>,
    pub embeds: usize,
    pub stickers: Vec<String>,
}

impl ChatMessage {
    pub fn from_message(message: &Message) -> Self {
        let user = &message.author;
        let member = message.member.as_ref();
        let name = member
            .and_then(|member| member.nick.clone())
            .or_else(|| user.global_name.clone())
            .unwrap_or_else(|| user.name.clone());
        let avatar_url = match (member.and_then(|member| member.avatar), message.guild_id) {
            (Some(hash), Some(guild)) => member_avatar_url(guild, user.id, hash, 80),
            _ => avatar_url(user.id, user.avatar, 80),
        };
        let body = match system_text(message.kind) {
            Some(text) => Body::System(text.to_owned()),
            None => Body::Text(message.content.clone()),
        };

        Self {
            id: message.id,
            channel_id: message.channel_id,
            author: Author { id: user.id, name, avatar_url, bot: user.bot },
            body,
            timestamp: message.timestamp.as_micros(),
            edited: message.edited_timestamp.is_some(),
            is_reply: message.kind == MessageType::Reply,
            attachments: message
                .attachments
                .iter()
                .map(|attachment| AttachmentLink { name: attachment.filename.clone(), url: attachment.url.clone() })
                .collect(),
            embeds: message.embeds.len(),
            stickers: message.sticker_items.iter().map(|sticker| sticker.name.clone()).collect(),
        }
    }

    fn is_text(&self) -> bool {
        matches!(self.body, Body::Text(_))
    }
}

/// The words Discord shows after the author's name for its own messages, or
/// `None` for messages people write.
fn system_text(kind: MessageType) -> Option<&'static str> {
    Some(match kind {
        MessageType::Regular
        | MessageType::Reply
        | MessageType::ChatInputCommand
        | MessageType::ContextMenuCommand
        | MessageType::ThreadStarterMessage => return None,
        MessageType::UserJoin => "joined the server.",
        MessageType::ChannelMessagePinned => "pinned a message to this channel.",
        MessageType::GuildBoost => "just boosted the server!",
        MessageType::GuildBoostTier1 => "just boosted the server! It reached Level 1!",
        MessageType::GuildBoostTier2 => "just boosted the server! It reached Level 2!",
        MessageType::GuildBoostTier3 => "just boosted the server! It reached Level 3!",
        MessageType::ThreadCreated => "started a thread.",
        MessageType::ChannelFollowAdd => "added a channel to follow its updates here.",
        MessageType::ChannelNameChange => "changed the channel name.",
        MessageType::ChannelIconChange => "changed the channel icon.",
        MessageType::StageStart => "started a stage.",
        MessageType::StageEnd => "ended the stage.",
        MessageType::StageSpeaker => "is now a speaker.",
        MessageType::StageTopic => "changed the stage topic.",
        MessageType::AutoModerationAction => "had a message blocked by AutoMod.",
        MessageType::PollResult => "posted poll results.",
        _ => "sent a message BotCord can't show yet.",
    })
}

/// Whether `next` is shown under `previous`'s name instead of starting a
/// group of its own.
pub fn continues_group(previous: &ChatMessage, next: &ChatMessage, tz: &TimeZone) -> bool {
    previous.author.id == next.author.id
        && previous.is_text()
        && next.is_text()
        && !next.is_reply
        && next.timestamp - previous.timestamp < GROUP_WINDOW_MICROS
        && local_day(previous.timestamp, tz) == local_day(next.timestamp, tz)
}

pub fn local_day(timestamp: i64, tz: &TimeZone) -> Date {
    zoned(timestamp, tz).date()
}

fn zoned(timestamp: i64, tz: &TimeZone) -> Zoned {
    Timestamp::from_microsecond(timestamp).unwrap_or(Timestamp::UNIX_EPOCH).to_zoned(tz.clone())
}

/// The time next to a name: "Today at 2:32 PM", "Yesterday at 9:05 AM" or
/// "12/14/2026 2:32 PM".
pub fn format_timestamp(timestamp: i64, now: i64, tz: &TimeZone) -> String {
    let day = local_day(timestamp, tz);
    let today = local_day(now, tz);
    let time = format_time(timestamp, tz);
    if day == today {
        format!("Today at {time}")
    } else if today.yesterday().ok() == Some(day) {
        format!("Yesterday at {time}")
    } else {
        format!("{} {time}", day.strftime("%m/%d/%Y"))
    }
}

/// Just the time, shown beside messages that continue a group: "2:32 PM".
pub fn format_time(timestamp: i64, tz: &TimeZone) -> String {
    zoned(timestamp, tz).strftime("%-I:%M %p").to_string()
}

/// A divider between days: "December 14, 2026".
pub fn format_day(day: Date) -> String {
    day.strftime("%B %-d, %Y").to_string()
}

/// A short date, like "Mar 3, 2019".
pub fn format_date(timestamp: i64, tz: &TimeZone) -> String {
    local_day(timestamp, tz).strftime("%b %-d, %Y").to_string()
}

/// When a Discord ID was made, in microseconds since the Unix epoch.
pub fn snowflake_micros(id: u64) -> i64 {
    const DISCORD_EPOCH_MS: i64 = 1_420_070_400_000;
    ((id >> 22) as i64 + DISCORD_EPOCH_MS) * 1000
}

pub fn now_micros() -> i64 {
    Timestamp::now().as_microsecond()
}

const CDN: &str = "https://cdn.discordapp.com";

pub fn avatar_url(user: Id<UserMarker>, avatar: Option<ImageHash>, size: u16) -> String {
    match avatar {
        Some(hash) => format!("{CDN}/avatars/{user}/{hash}.png?size={size}"),
        // Accounts without an avatar get one of Discord's six default ones.
        None => format!("{CDN}/embed/avatars/{}.png", (user.get() >> 22) % 6),
    }
}

pub(crate) fn member_avatar_url(guild: Id<GuildMarker>, user: Id<UserMarker>, avatar: ImageHash, size: u16) -> String {
    format!("{CDN}/guilds/{guild}/users/{user}/avatars/{avatar}.png?size={size}")
}

/// A profile banner. Animated ones (hash starting `a_`) get their still frame.
pub fn banner_url(user: Id<UserMarker>, banner: ImageHash, size: u16) -> String {
    format!("{CDN}/banners/{user}/{banner}.png?size={size}")
}

pub fn guild_icon_url(guild: Id<GuildMarker>, icon: ImageHash, size: u16) -> String {
    format!("{CDN}/icons/{guild}/{icon}.png?size={size}")
}

/// A piece of message text: plain, or a web link.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment<'a> {
    Text(&'a str),
    Link(&'a str),
}

/// Splits text into plain parts and http(s) links. A link written as
/// `<https://…>` (which only stops Discord from embedding it) loses the
/// brackets, as in Discord.
pub fn segments(text: &str) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    let mut plain_start = 0;
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        if !(rest.starts_with("https://") || rest.starts_with("http://")) || !at_word_start(text, i) {
            i += rest.chars().next().map_or(1, char::len_utf8);
            continue;
        }
        let bracketed = text[..i].ends_with('<');
        let end = i + rest.find(|c: char| c.is_whitespace() || (bracketed && c == '>')).unwrap_or(rest.len());
        let end = if bracketed { end } else { i + trim_trailing_punctuation(&text[i..end]).len() };
        let link_start = if bracketed { i - 1 } else { i };
        let link = &text[i..end];
        if link.len() <= "https://".len() {
            i = end.max(i + 1);
            continue;
        }
        if plain_start < link_start {
            out.push(Segment::Text(&text[plain_start..link_start]));
        }
        out.push(Segment::Link(link));
        i = if bracketed && text[end..].starts_with('>') { end + 1 } else { end };
        plain_start = i;
    }
    if plain_start < text.len() {
        out.push(Segment::Text(&text[plain_start..]));
    }
    out
}

fn at_word_start(text: &str, index: usize) -> bool {
    text[..index].chars().next_back().is_none_or(|c| !c.is_alphanumeric())
}

/// Drops punctuation that most likely ends the sentence rather than the link,
/// keeping a closing parenthesis that has its opening one inside the link.
fn trim_trailing_punctuation(link: &str) -> &str {
    let mut link = link;
    loop {
        let Some(last) = link.chars().next_back() else { return link };
        let drop = match last {
            '.' | ',' | ':' | ';' | '!' | '?' | '\'' | '"' => true,
            ')' => link.matches('(').count() < link.matches(')').count(),
            _ => false,
        };
        if !drop {
            return link;
        }
        link = &link[..link.len() - last.len_utf8()];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn utc() -> TimeZone {
        TimeZone::UTC
    }

    fn at(rfc3339: &str) -> i64 {
        rfc3339.parse::<Timestamp>().unwrap().as_microsecond()
    }

    fn message(author: u64, timestamp: i64) -> ChatMessage {
        ChatMessage {
            id: Id::new(1),
            channel_id: Id::new(1),
            author: Author { id: Id::new(author), name: "someone".into(), avatar_url: String::new(), bot: false },
            body: Body::Text("hi".into()),
            timestamp,
            edited: false,
            is_reply: false,
            attachments: Vec::new(),
            embeds: 0,
            stickers: Vec::new(),
        }
    }

    #[test]
    fn formats_like_discord() {
        let now = at("2026-12-14T18:00:00Z");
        assert_eq!(format_timestamp(at("2026-12-14T14:32:00Z"), now, &utc()), "Today at 2:32 PM");
        assert_eq!(format_timestamp(at("2026-12-13T09:05:00Z"), now, &utc()), "Yesterday at 9:05 AM");
        assert_eq!(format_timestamp(at("2026-11-02T00:10:00Z"), now, &utc()), "11/02/2026 12:10 AM");
        assert_eq!(format_time(at("2026-12-14T23:59:00Z"), &utc()), "11:59 PM");
        assert_eq!(format_day(local_day(at("2026-12-04T10:00:00Z"), &utc())), "December 4, 2026");
    }

    #[test]
    fn groups_same_author_within_seven_minutes_on_one_day() {
        let tz = utc();
        let first = message(1, at("2026-12-14T10:00:00Z"));
        assert!(continues_group(&first, &message(1, at("2026-12-14T10:06:59Z")), &tz));
        assert!(!continues_group(&first, &message(1, at("2026-12-14T10:07:00Z")), &tz));
        assert!(!continues_group(&first, &message(2, at("2026-12-14T10:01:00Z")), &tz));

        let late = message(1, at("2026-12-14T23:58:00Z"));
        assert!(!continues_group(&late, &message(1, at("2026-12-15T00:01:00Z")), &tz));

        let mut reply = message(1, at("2026-12-14T10:01:00Z"));
        reply.is_reply = true;
        assert!(!continues_group(&first, &reply, &tz));

        let mut joined = message(1, at("2026-12-14T10:01:00Z"));
        joined.body = Body::System("joined the server.".into());
        assert!(!continues_group(&first, &joined, &tz));
    }

    #[test]
    fn finds_links() {
        use Segment::*;
        assert_eq!(segments("no links here"), [Text("no links here")]);
        assert_eq!(
            segments("see https://example.com/a?b=c, then (https://en.wikipedia.org/wiki/Rust_(language)) ok"),
            [
                Text("see "),
                Link("https://example.com/a?b=c"),
                Text(", then ("),
                Link("https://en.wikipedia.org/wiki/Rust_(language)"),
                Text(") ok"),
            ]
        );
        assert_eq!(segments("<https://x.dev/no-embed> hi"), [Link("https://x.dev/no-embed"), Text(" hi")]);
        assert_eq!(segments("https://a.b."), [Link("https://a.b"), Text(".")]);
        assert_eq!(segments("xhttps://not.a.link"), [Text("xhttps://not.a.link")]);
        assert_eq!(segments("ünï https://ü.dev ✨"), [Text("ünï "), Link("https://ü.dev"), Text(" ✨")]);
        assert_eq!(segments("https://"), [Text("https://")]);
    }

    #[test]
    fn default_avatars_follow_the_user_id() {
        let url = avatar_url(Id::new(80351110224678912), None, 80);
        assert_eq!(url, format!("{CDN}/embed/avatars/{}.png", (80351110224678912u64 >> 22) % 6));
    }
}
