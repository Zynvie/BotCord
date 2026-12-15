//! Messages as the chat view shows them.

use jiff::{Timestamp, Zoned, civil::Date, tz::TimeZone};

use crate::embeds::{self, Attachment, Embed};
use twilight_model::{
    channel::{
        Message,
        message::{EmojiReactionType, MessageType},
    },
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker, UserMarker},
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
    /// A bot Discord has verified, shown with a check in its APP tag.
    pub verified: bool,
    /// Their server tag and picture frame, as sent with the message.
    pub flair: Option<Box<crate::names::Flair>>,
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
    /// What a reply answers, for the line above it.
    pub reply: Option<Box<ReplyPreview>>,
    pub attachments: Vec<Attachment>,
    pub embeds: Vec<Embed>,
    pub stickers: Vec<Sticker>,
    pub reactions: Vec<Reaction>,
    /// The names of the people it mentions, as Discord sent them, for when
    /// the cache doesn't know them.
    pub mentions: Vec<(Id<UserMarker>, String)>,
    /// Whether it pings everyone, with @everyone or @here.
    pub mention_everyone: bool,
    pub mention_roles: Vec<Id<RoleMarker>>,
    /// The thread started on it, or, for "started a thread", the thread.
    pub thread: Option<ThreadLink>,
    pub pinned: bool,
    pub poll: Option<Box<crate::polls::PollView>>,
    /// Buttons, menus and layout pieces, in order.
    pub components: Vec<crate::components::Block>,
    /// Sent by a webhook, whose ID is the author's.
    pub webhook: bool,
    /// How Discord words its own messages, with the author's name, bold
    /// parts and links in place; empty for messages people write.
    pub system: Vec<SystemPiece>,
    /// A message passed on from somewhere else, shown inside this one.
    pub forward: Option<Box<Forward>>,
    /// The command a bot's message answers, for "used /ping" above it.
    pub command: Option<Box<UsedCommand>>,
    /// Discord's flags for it, such as embeds taken away or published.
    pub flags: u64,
}

/// One part of how Discord words its own messages.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SystemPiece {
    Text(String),
    Bold(String),
    /// The author's name, as a link to their profile.
    Author,
    /// "a message", jumping to the message that was pinned.
    Pinned(Id<MessageMarker>),
    /// "pinned messages", opening the channel's pins.
    AllPins,
}

/// A forwarded message: what it said, as it was when forwarded, and where
/// it came from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forward {
    /// Drawn like any message, with this one's ID and author.
    pub message: ChatMessage,
    pub guild: Option<Id<GuildMarker>>,
    pub channel: Option<Id<ChannelMarker>>,
    pub source: Option<Id<MessageMarker>>,
}

/// Who ran which command that a bot's message answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UsedCommand {
    pub user: Id<UserMarker>,
    /// Their name where it was used.
    pub user_name: String,
    pub avatar_url: String,
    /// The command's name, without the slash.
    pub name: String,
    /// A slash command, written with "/"; menu commands aren't.
    pub slash: bool,
}

/// A thread as a message mentions it. The cache has the live name and
/// count once the thread is active.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThreadLink {
    pub id: Id<ChannelMarker>,
    pub name: String,
    pub message_count: Option<u32>,
}

impl ChatMessage {
    /// Whether it pings `user`, who has `roles`.
    pub fn pings(&self, user: Id<UserMarker>, roles: &[Id<RoleMarker>]) -> bool {
        self.mention_everyone
            || self.mentions.iter().any(|(id, _)| *id == user)
            || self.mention_roles.iter().any(|role| roles.contains(role))
    }
}

/// The message a reply answers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ReplyPreview {
    Message {
        id: Id<MessageMarker>,
        author: Author,
        /// Its text on one line.
        text: String,
        has_attachments: bool,
        /// Names of the people it mentions, for writing them out.
        mentions: Vec<(Id<UserMarker>, String)>,
    },
    /// Discord no longer has it.
    Deleted,
}

impl ReplyPreview {
    fn from_reply(message: &Message) -> Option<Box<Self>> {
        if message.kind != MessageType::Reply {
            return None;
        }
        let preview = match &message.referenced_message {
            Some(original) => Self::Message {
                id: original.id,
                author: author(original),
                text: original.content.split_whitespace().collect::<Vec<_>>().join(" "),
                has_attachments: !original.attachments.is_empty(),
                mentions: mention_names(original),
            },
            None => Self::Deleted,
        };
        Some(Box::new(preview))
    }
}

/// The people a message mentions, by the names Discord sent with it.
fn mention_names(message: &Message) -> Vec<(Id<UserMarker>, String)> {
    message
        .mentions
        .iter()
        .map(|mention| {
            let name = mention.member.as_ref().and_then(|member| member.nick.clone()).unwrap_or_else(|| mention.name.clone());
            (mention.id, name)
        })
        .collect()
}

/// Who wrote a message, by the name they have where it was sent.
fn author(message: &Message) -> Author {
    let user = &message.author;
    let member = message.member.as_ref();
    let name = member
        .and_then(|member| member.nick.clone())
        .or_else(|| user.global_name.clone())
        .unwrap_or_else(|| user.name.clone());
    let avatar_url = match (member.and_then(|member| member.avatar), message.guild_id) {
        (Some(hash), Some(guild)) => member_avatar_url(guild, user.id, hash, 128),
        _ => avatar_url(user.id, user.avatar, 128),
    };
    let flair = crate::names::Flair::of(user, member.and_then(|member| member.avatar_decoration_data.as_ref())).boxed();
    Author { id: user.id, name, avatar_url, bot: user.bot, verified: crate::members::verified_bot(user), flair }
}

/// An emoji a message was reacted with.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ReactionEmoji {
    Unicode(String),
    /// A server's emoji. The name is empty if the emoji was deleted.
    Custom { id: u64, name: String, animated: bool },
}

impl ReactionEmoji {
    pub fn from_discord(emoji: &EmojiReactionType) -> Self {
        match emoji {
            EmojiReactionType::Unicode { name } => ReactionEmoji::Unicode(name.clone()),
            EmojiReactionType::Custom { id, name, animated } => {
                ReactionEmoji::Custom { id: id.get(), name: name.clone().unwrap_or_default(), animated: *animated }
            }
        }
    }

    /// A Unicode emoji, or a server emoji written as `<:name:id>`.
    pub fn parse(text: &str) -> Option<Self> {
        if let Some(code) = text.strip_prefix('<').and_then(|text| text.strip_suffix('>')) {
            let (animated, code) = match code.strip_prefix("a:") {
                Some(code) => (true, code),
                None => (false, code.strip_prefix(':')?),
            };
            let (name, id) = code.split_once(':')?;
            return Some(ReactionEmoji::Custom { id: id.parse().ok()?, name: name.to_owned(), animated });
        }
        (!text.is_empty()).then(|| ReactionEmoji::Unicode(text.to_owned()))
    }

    /// How it goes in a request's path: the emoji itself, or `name:id`.
    pub fn path(&self) -> String {
        match self {
            ReactionEmoji::Unicode(emoji) => emoji.clone(),
            ReactionEmoji::Custom { id, name, .. } => format!("{name}:{id}"),
        }
    }

    /// Its name as Discord shows it, like `:joy:`.
    pub fn label(&self) -> String {
        match self {
            ReactionEmoji::Unicode(emoji) => match crate::emoji::entry(emoji) {
                Some(entry) => format!(":{}:", entry.name()),
                None => emoji.clone(),
            },
            ReactionEmoji::Custom { name, .. } if name.is_empty() => ":unknown:".into(),
            ReactionEmoji::Custom { name, .. } => format!(":{name}:"),
        }
    }
}

/// One emoji's reactions on a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reaction {
    pub emoji: ReactionEmoji,
    pub count: u64,
    /// Whether the bot reacted with it.
    pub me: bool,
}

/// Counts one reaction added or taken away. `mine` is whether it's the
/// bot's own: shown as soon as it's clicked, so the gateway's word on it
/// afterwards changes nothing.
pub fn react(reactions: &mut Vec<Reaction>, emoji: &ReactionEmoji, add: bool, mine: bool) {
    let found = reactions.iter().position(|reaction| reaction.emoji == *emoji);
    if add {
        let ix = found.unwrap_or_else(|| {
            reactions.push(Reaction { emoji: emoji.clone(), count: 0, me: false });
            reactions.len() - 1
        });
        let reaction = &mut reactions[ix];
        if mine {
            if reaction.me {
                return;
            }
            reaction.me = true;
        }
        reaction.count += 1;
    } else if let Some(ix) = found {
        let reaction = &mut reactions[ix];
        if mine {
            if !reaction.me {
                return;
            }
            reaction.me = false;
        }
        reaction.count = reaction.count.saturating_sub(1);
        if reaction.count == 0 {
            reactions.remove(ix);
        }
    }
}

impl ChatMessage {
    pub fn from_message(message: &Message) -> Self {
        let system = system_pieces(message);
        let body = if system.is_empty() { Body::Text(message.content.clone()) } else { Body::System(flatten(&system)) };

        let mut chat = Self {
            id: message.id,
            channel_id: message.channel_id,
            author: author(message),
            body,
            timestamp: message.timestamp.as_micros(),
            edited: message.edited_timestamp.is_some(),
            is_reply: message.kind == MessageType::Reply,
            reply: ReplyPreview::from_reply(message),
            attachments: message.attachments.iter().map(Attachment::from_discord).collect(),
            embeds: embeds::embeds(&message.embeds),
            stickers: message.sticker_items.iter().map(Sticker::from_discord).collect(),
            poll: message.poll.as_ref().map(|poll| Box::new(crate::polls::PollView::new(poll))),
            reactions: message
                .reactions
                .iter()
                .map(|reaction| Reaction {
                    emoji: ReactionEmoji::from_discord(&reaction.emoji),
                    count: reaction.count,
                    me: reaction.me || reaction.me_burst,
                })
                .collect(),
            mentions: mention_names(message),
            mention_everyone: message.mention_everyone,
            mention_roles: message.mention_roles.clone(),
            thread: thread_link(message),
            pinned: message.pinned,
            components: Vec::new(),
            webhook: message.webhook_id.is_some(),
            system,
            forward: forward(message),
            command: used_command(message),
            flags: message.flags.map_or(0, |flags| flags.bits()),
        };
        let mut components = crate::components::blocks(&message.components);
        crate::components::take_attachments(&mut components, &mut chat.attachments);
        chat.components = components;
        chat
    }

    fn is_text(&self) -> bool {
        matches!(self.body, Body::Text(_))
    }
}

fn thread_link(message: &Message) -> Option<ThreadLink> {
    if let Some(thread) = &message.thread {
        return Some(ThreadLink { id: thread.id, name: thread.name.clone().unwrap_or_default(), message_count: thread.message_count });
    }
    // "Started a thread" says which in its reference, and names it in its text.
    if message.kind == MessageType::ThreadCreated {
        let id = message.reference.as_ref()?.channel_id?;
        return Some(ThreadLink { id, name: message.content.clone(), message_count: None });
    }
    None
}

/// What a forward says, from the snapshot Discord keeps of the original.
fn forward(message: &Message) -> Option<Box<Forward>> {
    let snapshot = message.message_snapshots.first()?;
    let original = &snapshot.message;
    let reference = message.reference.as_ref();
    let mut inner = ChatMessage::empty_like(message);
    inner.body = Body::Text(original.content.clone());
    inner.timestamp = original.timestamp.as_micros();
    inner.edited = original.edited_timestamp.is_some();
    inner.attachments = original.attachments.iter().map(Attachment::from_discord).collect();
    inner.embeds = embeds::embeds(&original.embeds);
    inner.stickers = original.sticker_items.iter().map(Sticker::from_discord).collect();
    inner.mentions = original
        .mentions
        .iter()
        .map(|mention| (mention.id, mention.member.as_ref().and_then(|member| member.nick.clone()).unwrap_or_else(|| mention.name.clone())))
        .collect();
    inner.mention_roles = original.mention_roles.clone();
    let mut components = crate::components::blocks(&original.components);
    crate::components::take_attachments(&mut components, &mut inner.attachments);
    inner.components = components;
    Some(Box::new(Forward {
        message: inner,
        guild: reference.and_then(|reference| reference.guild_id).or(snapshot.guild_id),
        channel: reference.and_then(|reference| reference.channel_id),
        source: reference.and_then(|reference| reference.message_id),
    }))
}

/// The command a bot's message answers.
#[allow(deprecated)]
fn used_command(message: &Message) -> Option<Box<UsedCommand>> {
    let slash = match message.kind {
        MessageType::ChatInputCommand => true,
        MessageType::ContextMenuCommand => false,
        _ => return None,
    };
    // Discord still sends the command's name only in the older field.
    let old = message.interaction.as_ref()?;
    let user = message.interaction_metadata.as_ref().map_or(&old.user, |metadata| &metadata.user);
    let nick = old.member.as_ref().and_then(|member| member.nick.clone());
    let user_name = nick.or_else(|| user.global_name.clone()).unwrap_or_else(|| user.name.clone());
    Some(Box::new(UsedCommand { user: user.id, user_name, avatar_url: avatar_url(user.id, user.avatar, 64), name: old.name.clone(), slash }))
}

impl ChatMessage {
    /// A message with nothing in it yet, from `message`'s author and place.
    fn empty_like(message: &Message) -> Self {
        Self {
            id: message.id,
            channel_id: message.channel_id,
            author: author(message),
            body: Body::Text(String::new()),
            timestamp: message.timestamp.as_micros(),
            edited: false,
            is_reply: false,
            reply: None,
            attachments: Vec::new(),
            embeds: Vec::new(),
            stickers: Vec::new(),
            reactions: Vec::new(),
            mentions: Vec::new(),
            mention_everyone: false,
            mention_roles: Vec::new(),
            thread: None,
            pinned: false,
            poll: None,
            components: Vec::new(),
            webhook: false,
            system: Vec::new(),
            forward: None,
            command: None,
            flags: 0,
        }
    }
}

/// What Discord picks from to welcome someone, by when they joined.
const WELCOMES: [(&str, &str); 13] = [
    ("", " joined the party."),
    ("", " is here."),
    ("Welcome, ", ". We hope you brought pizza."),
    ("A wild ", " appeared."),
    ("", " just landed."),
    ("", " just slid into the server."),
    ("", " just showed up!"),
    ("Welcome ", ". Say hi!"),
    ("", " hopped into the server."),
    ("Everyone welcome ", "!"),
    ("Glad you're here, ", "."),
    ("Good to see you, ", "."),
    ("Yay you made it, ", "!"),
];

/// How Discord words its own messages, or nothing for messages people
/// write.
fn system_pieces(message: &Message) -> Vec<SystemPiece> {
    use SystemPiece::*;
    let text = |text: &str| Text(text.to_owned());
    let content = message.content.trim();
    let server = || match message.guild_id {
        Some(_) => "the server".to_owned(),
        None => "this place".to_owned(),
    };
    match message.kind {
        MessageType::Regular
        | MessageType::Reply
        | MessageType::ChatInputCommand
        | MessageType::ContextMenuCommand
        | MessageType::ThreadStarterMessage => Vec::new(),
        MessageType::UserJoin => {
            let (before, after) = WELCOMES[(message.timestamp.as_micros() / 1000).rem_euclid(WELCOMES.len() as i64) as usize];
            [(!before.is_empty()).then(|| text(before)), Some(Author), Some(text(after))].into_iter().flatten().collect()
        }
        MessageType::ChannelMessagePinned => {
            let pinned = message.reference.as_ref().and_then(|reference| reference.message_id);
            let mut pieces = vec![Author, text(" pinned ")];
            match pinned {
                Some(id) => pieces.push(Pinned(id)),
                None => pieces.push(text("a message")),
            }
            pieces.extend([text(" to this channel. See all "), AllPins, text(".")]);
            pieces
        }
        MessageType::GuildBoost => match content.parse::<u32>() {
            Ok(times) if times > 1 => vec![Author, text(" just boosted the server "), Bold(times.to_string()), text(" times!")],
            _ => vec![Author, text(" just boosted the server!")],
        },
        MessageType::GuildBoostTier1 => vec![Author, text(" just boosted the server! It has achieved "), Bold("Level 1!".into())],
        MessageType::GuildBoostTier2 => vec![Author, text(" just boosted the server! It has achieved "), Bold("Level 2!".into())],
        MessageType::GuildBoostTier3 => vec![Author, text(" just boosted the server! It has achieved "), Bold("Level 3!".into())],
        MessageType::ThreadCreated => vec![Author, text(" started a thread.")],
        MessageType::ChannelFollowAdd => vec![Author, text(" has added "), Bold(content.to_owned()), text(" to this channel. Its most important updates will show up here.")],
        MessageType::ChannelNameChange => vec![Author, text(" changed the channel name: "), Bold(content.to_owned())],
        MessageType::ChannelIconChange => vec![Author, text(" changed the channel icon.")],
        MessageType::RecipientAdd => vec![Author, text(" added someone to the group.")],
        MessageType::RecipientRemove => vec![Author, text(" left the group.")],
        MessageType::Call => vec![Author, text(" started a call.")],
        MessageType::StageStart => vec![Author, text(" started "), Bold(content.to_owned())],
        MessageType::StageEnd => vec![Author, text(" ended "), Bold(content.to_owned())],
        MessageType::StageSpeaker => vec![Author, text(" is now a speaker.")],
        MessageType::StageTopic => vec![Author, text(" changed the Stage topic: "), Bold(content.to_owned())],
        MessageType::AutoModerationAction => vec![text("AutoMod has blocked a message from "), Author, text(".")],
        MessageType::GuildDiscoveryDisqualified => vec![text("This server has been removed from Server Discovery because it no longer passes all the requirements.")],
        MessageType::GuildDiscoveryRequalified => vec![text("This server is eligible for Server Discovery again and has been automatically relisted!")],
        MessageType::GuildDiscoveryGracePeriodInitialWarning => vec![text("This server has failed Discovery activity requirements for 1 week.")],
        MessageType::GuildDiscoveryGracePeriodFinalWarning => vec![text("This server has failed Discovery activity requirements for 3 weeks in a row.")],
        MessageType::GuildInviteReminder => vec![text("Wondering who to invite? Start by inviting anyone who can help you build "), Bold(server()), text("!")],
        MessageType::GuildIncidentAlertModeEnabled => vec![Author, text(" enabled security actions until "), Bold(content.to_owned()), text(".")],
        MessageType::GuildIncidentAlertModeDisabled => vec![Author, text(" disabled security actions.")],
        MessageType::GuildIncidentReportRaid => vec![Author, text(" reported a raid in "), Bold(server()), text(".")],
        MessageType::GuildIncidentReportRaidFalseAlarm => vec![Author, text(" reported a false alarm in "), Bold(server()), text(".")],
        MessageType::PollResult => vec![Author, text("'s poll has closed.")],
        // Subscriptions and purchases aren't shown: they're barely out.
        _ => vec![Author, text(" sent a message BotCord can't show yet.")],
    }
}

/// System words as plain text, without the author's name in front, for
/// previews.
fn flatten(pieces: &[SystemPiece]) -> String {
    let text: String = pieces
        .iter()
        .map(|piece| match piece {
            SystemPiece::Text(text) | SystemPiece::Bold(text) => text.as_str(),
            SystemPiece::Author => "",
            SystemPiece::Pinned(_) => "a message",
            SystemPiece::AllPins => "pinned messages",
        })
        .collect();
    text.trim().to_owned()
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
/// How long ago, as briefly as Discord's thread and post lists put it:
/// "just now", "12m ago", "3h ago", "2d ago", then "5w ago".
pub fn format_ago(timestamp: i64, now: i64) -> String {
    let minutes = (now - timestamp).max(0) / 60_000_000;
    match minutes {
        0 => "just now".into(),
        1..60 => format!("{minutes}m ago"),
        60..1440 => format!("{}h ago", minutes / 60),
        1440..10080 => format!("{}d ago", minutes / 1440),
        _ => format!("{}w ago", minutes / 10080),
    }
}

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

/// A piece of message text: plain, a web link, or one of Discord's `<…>`
/// tokens.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment<'a> {
    Text(&'a str),
    Link(&'a str),
    /// `[label](https://…)`, which Discord shows as just the label.
    MaskedLink { label: &'a str, url: &'a str },
    /// `<@id>` or `<@!id>`.
    User(Id<UserMarker>),
    /// `<@&id>`.
    Role(Id<RoleMarker>),
    /// `<#id>`.
    Channel(Id<ChannelMarker>),
    /// `@everyone` or `@here`, as written.
    Everyone(&'a str),
    /// `<:name:id>`, or `<a:name:id>` when animated.
    Emoji { name: &'a str, id: u64, animated: bool },
    /// `<t:seconds>` or `<t:seconds:style>`, style being one of `tTdDfFR`.
    Timestamp { seconds: i64, style: char },
    /// `</name:id>`, a slash command.
    Command(&'a str),
}

/// Splits text into plain parts, links and mentions. A link written as
/// `<https://…>` (which only stops Discord from embedding it) loses the
/// brackets, as in Discord.
pub fn segments(text: &str) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    for part in masked_links(text) {
        let Segment::Text(part) = part else {
            out.push(part);
            continue;
        };
        for segment in links(part) {
            match segment {
                Segment::Text(text) => tokens(text, &mut out),
                other => out.push(other),
            }
        }
    }
    out
}

/// Where links and `[label](https://…)` links are in `text`, as byte
/// ranges, so that markdown inside them is left alone.
pub fn link_ranges(text: &str) -> Vec<std::ops::Range<usize>> {
    let offset = |part: &str| part.as_ptr() as usize - text.as_ptr() as usize;
    let mut out = Vec::new();
    for part in masked_links(text) {
        match part {
            Segment::MaskedLink { label, url } => {
                let url_end = offset(url) + url.len();
                let end = text[url_end..].find(')').map_or(url_end, |at| url_end + at + 1);
                out.push(offset(label) - 1..end);
            }
            Segment::Text(part) => out.extend(links(part).into_iter().filter_map(|segment| match segment {
                Segment::Link(link) => Some(offset(link)..offset(link) + link.len()),
                _ => None,
            })),
            _ => {}
        }
    }
    out
}

/// Finds `[label](https://…)` links, leaving the rest as text.
fn masked_links(text: &str) -> Vec<Segment<'_>> {
    let mut out = Vec::new();
    let mut plain_start = 0;
    let mut search = 0;
    while let Some(open) = text[search..].find('[').map(|at| search + at) {
        let found = (|| {
            let close = open + text[open..].find("](")?;
            let label = &text[open + 1..close];
            if label.trim().is_empty() || label.contains(['[', ']', '\n']) {
                return None;
            }
            let url_start = close + 2;
            let url_end = url_start + text[url_start..].find(')')?;
            let url = text[url_start..url_end].trim_start_matches('<').trim_end_matches('>');
            let valid = (url.starts_with("https://") || url.starts_with("http://")) && !url.contains(char::is_whitespace);
            valid.then_some((label, url, url_end + 1))
        })();
        match found {
            Some((label, url, end)) => {
                if plain_start < open {
                    out.push(Segment::Text(&text[plain_start..open]));
                }
                out.push(Segment::MaskedLink { label, url });
                plain_start = end;
                search = end;
            }
            None => search = open + 1,
        }
    }
    if plain_start < text.len() {
        out.push(Segment::Text(&text[plain_start..]));
    }
    out
}

/// Finds `<…>` tokens and `@everyone`/`@here` in plain text.
fn tokens<'a>(text: &'a str, out: &mut Vec<Segment<'a>>) {
    let mut plain_start = 0;
    let mut i = 0;
    while i < text.len() {
        let rest = &text[i..];
        let found = if rest.starts_with('<') {
            rest.find('>')
                .filter(|&end| end <= 100)
                .and_then(|end| token(&rest[1..end]).map(|token| (token, end + 1)))
        } else if rest.starts_with("@everyone") && at_word_start(text, i) {
            Some((Segment::Everyone(&rest[.."@everyone".len()]), "@everyone".len()))
        } else if rest.starts_with("@here") && at_word_start(text, i) {
            Some((Segment::Everyone(&rest[.."@here".len()]), "@here".len()))
        } else {
            None
        };
        match found {
            Some((token, len)) => {
                if plain_start < i {
                    out.push(Segment::Text(&text[plain_start..i]));
                }
                out.push(token);
                i += len;
                plain_start = i;
            }
            None => i += rest.chars().next().map_or(1, char::len_utf8),
        }
    }
    if plain_start < text.len() {
        out.push(Segment::Text(&text[plain_start..]));
    }
}

/// What's between `<` and `>`, if it's one of Discord's tokens.
fn token(inner: &str) -> Option<Segment<'_>> {
    fn id<T>(digits: &str) -> Option<Id<T>> {
        digits.parse::<u64>().ok().and_then(Id::new_checked)
    }
    if let Some(rest) = inner.strip_prefix("@&") {
        return id(rest).map(Segment::Role);
    }
    if let Some(rest) = inner.strip_prefix('@') {
        return id(rest.strip_prefix('!').unwrap_or(rest)).map(Segment::User);
    }
    if let Some(rest) = inner.strip_prefix('#') {
        return id(rest).map(Segment::Channel);
    }
    if let Some(rest) = inner.strip_prefix("t:") {
        let (seconds, style) = match rest.split_once(':') {
            Some((seconds, style)) if style.len() == 1 && "tTdDfFR".contains(style) => (seconds, style.chars().next()?),
            Some(_) => return None,
            None => (rest, 'f'),
        };
        return seconds.parse().ok().map(|seconds| Segment::Timestamp { seconds, style });
    }
    if let Some(rest) = inner.strip_prefix('/') {
        let (name, command_id) = rest.rsplit_once(':')?;
        let valid = !name.is_empty() && name.len() <= 100 && !name.contains(['<', '>', '\n']);
        return (valid && command_id.parse::<u64>().is_ok()).then_some(Segment::Command(name));
    }
    let (animated, rest) = match inner.strip_prefix("a:") {
        Some(rest) => (true, rest),
        None => (false, inner.strip_prefix(':')?),
    };
    let (name, emoji_id) = rest.split_once(':')?;
    let valid_name = (2..=32).contains(&name.len())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
    let emoji_id = emoji_id.parse::<u64>().ok()?;
    valid_name.then_some(Segment::Emoji {
        name,
        id: emoji_id,
        animated,
    })
}

/// How Discord shows `<t:…>` in English, in local time.
pub fn format_mention_timestamp(seconds: i64, style: char, now: i64, tz: &TimeZone) -> String {
    let Ok(at) = Timestamp::from_second(seconds) else {
        return format!("<t:{seconds}>");
    };
    let zoned = at.to_zoned(tz.clone());
    match style {
        't' => zoned.strftime("%-I:%M %p").to_string(),
        'T' => zoned.strftime("%-I:%M:%S %p").to_string(),
        'd' => zoned.strftime("%m/%d/%Y").to_string(),
        'D' => zoned.strftime("%B %-d, %Y").to_string(),
        'F' => zoned.strftime("%A, %B %-d, %Y at %-I:%M %p").to_string(),
        'R' => relative(at.as_second() - now.div_euclid(1_000_000)),
        _ => zoned.strftime("%B %-d, %Y at %-I:%M %p").to_string(),
    }
}

/// "in 5 minutes" or "3 days ago", rounded down like Discord.
fn relative(delta: i64) -> String {
    let amount = delta.unsigned_abs();
    let (count, unit) = match amount {
        0..60 => (amount, "second"),
        60..3600 => (amount / 60, "minute"),
        3600..86_400 => (amount / 3600, "hour"),
        86_400..2_592_000 => (amount / 86_400, "day"),
        2_592_000..31_536_000 => (amount / 2_592_000, "month"),
        _ => (amount / 31_536_000, "year"),
    };
    let unit = if count == 1 {
        unit.to_owned()
    } else {
        format!("{unit}s")
    };
    if delta >= 0 { format!("in {count} {unit}") } else { format!("{count} {unit} ago") }
}

/// How a sticker is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StickerFormat {
    Png,
    /// An animated PNG.
    Apng,
    /// A Lottie animation, like Discord's own Wumpus stickers.
    Lottie,
    Gif,
}

/// A sticker sent in a message.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Sticker {
    pub id: u64,
    pub name: String,
    pub format: StickerFormat,
}

impl Sticker {
    pub fn from_discord(sticker: &twilight_model::channel::message::sticker::MessageSticker) -> Self {
        Self { id: sticker.id.get(), name: sticker.name.clone(), format: sticker_format(sticker.format_type) }
    }

    /// Where its picture or animation is.
    pub fn url(&self) -> String {
        sticker_url(self.id, self.format)
    }
}

pub fn sticker_format(format: twilight_model::channel::message::sticker::StickerFormatType) -> StickerFormat {
    use twilight_model::channel::message::sticker::StickerFormatType;
    match format {
        StickerFormatType::Apng => StickerFormat::Apng,
        StickerFormatType::Lottie => StickerFormat::Lottie,
        StickerFormatType::Gif => StickerFormat::Gif,
        _ => StickerFormat::Png,
    }
}

/// Where a sticker's picture or animation is. GIF stickers are only on the
/// media server.
pub fn sticker_url(id: u64, format: StickerFormat) -> String {
    match format {
        StickerFormat::Png | StickerFormat::Apng => format!("{CDN}/stickers/{id}.png"),
        StickerFormat::Lottie => format!("{CDN}/stickers/{id}.json"),
        StickerFormat::Gif => format!("https://media.discordapp.net/stickers/{id}.gif"),
    }
}

/// The emoji's picture.
pub fn emoji_url(id: u64, animated: bool, size: u16) -> String {
    let extension = if animated { "gif" } else { "webp" };
    format!("{CDN}/emojis/{id}.{extension}?size={size}")
}

/// Splits text into plain parts and http(s) links, leaving mentions as typed.
pub fn links(text: &str) -> Vec<Segment<'_>> {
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
            author: Author { id: Id::new(author), name: "someone".into(), avatar_url: String::new(), bot: false, verified: false, flair: Default::default() },
            body: Body::Text("hi".into()),
            timestamp,
            edited: false,
            is_reply: false,
            reply: None,
            attachments: Vec::new(),
            embeds: Vec::new(),
            stickers: Vec::new(),
            reactions: Vec::new(),
            mention_everyone: false,
            mention_roles: Vec::new(),
            mentions: Vec::new(),
            thread: None,
            pinned: false,
            components: Vec::new(),
            webhook: false,
            system: Vec::new(),
            forward: None,
            command: None,
            flags: 0,
            poll: None,
        }
    }

    #[test]
    fn says_how_long_ago() {
        let minute = 60_000_000;
        assert_eq!(format_ago(0, 30_000_000), "just now");
        assert_eq!(format_ago(0, 12 * minute), "12m ago");
        assert_eq!(format_ago(0, 185 * minute), "3h ago");
        assert_eq!(format_ago(0, 3 * 1440 * minute), "3d ago");
        assert_eq!(format_ago(0, 15 * 1440 * minute), "2w ago");
        assert_eq!(format_ago(5 * minute, 0), "just now");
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
        joined.body = Body::System("joined the party.".into());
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
    fn finds_masked_links() {
        assert_eq!(
            segments("see [the docs](https://docs.rs/x) or [nope](ftp://x) [a](<https://a.dev>)"),
            [
                Segment::Text("see "),
                Segment::MaskedLink { label: "the docs", url: "https://docs.rs/x" },
                Segment::Text(" or [nope](ftp://x) "),
                Segment::MaskedLink { label: "a", url: "https://a.dev" },
            ]
        );
    }

    #[test]
    fn finds_mentions_and_tokens() {
        use Segment::*;
        assert_eq!(
            segments("hi <@1> and <@!2>, <@&3> in <#4> @everyone"),
            [
                Text("hi "),
                User(Id::new(1)),
                Text(" and "),
                User(Id::new(2)),
                Text(", "),
                Role(Id::new(3)),
                Text(" in "),
                Channel(Id::new(4)),
                Text(" "),
                Everyone("@everyone"),
            ]
        );
        assert_eq!(
            segments("<:blob:5><a:party_parrot:6> <t:1700000000:R> </ping:7>"),
            [
                Emoji { name: "blob", id: 5, animated: false },
                Emoji { name: "party_parrot", id: 6, animated: true },
                Text(" "),
                Timestamp { seconds: 1_700_000_000, style: 'R' },
                Text(" "),
                Command("ping"),
            ]
        );
        // Not tokens: no ID, a zero ID, a bad style, an email-like @here.
        assert_eq!(segments("<@abc> <#0> <t:1:x> me@here"), [Text("<@abc> <#0> <t:1:x> me@here")]);
        assert_eq!(segments("<https://a.dev> <@1>"), [Link("https://a.dev"), Text(" "), User(Id::new(1))]);
    }

    #[test]
    fn formats_timestamp_mentions() {
        let tz = utc();
        let now = at("2026-12-14T12:00:00Z");
        let seconds = at("2026-12-14T09:30:00Z") / 1_000_000;
        assert_eq!(format_mention_timestamp(seconds, 't', now, &tz), "9:30 AM");
        assert_eq!(format_mention_timestamp(seconds, 'D', now, &tz), "December 14, 2026");
        assert_eq!(format_mention_timestamp(seconds, 'F', now, &tz), "Monday, December 14, 2026 at 9:30 AM");
        assert_eq!(format_mention_timestamp(seconds, 'R', now, &tz), "2 hours ago");
        assert_eq!(format_mention_timestamp(seconds + 3 * 86_400, 'R', now, &tz), "in 2 days");
    }

    #[test]
    fn counts_reactions() {
        let joy = ReactionEmoji::Unicode("😂".into());
        let mut reactions = Vec::new();
        react(&mut reactions, &joy, true, false);
        react(&mut reactions, &joy, true, true);
        // The gateway telling of the bot's own reaction again.
        react(&mut reactions, &joy, true, true);
        assert_eq!(reactions, vec![Reaction { emoji: joy.clone(), count: 2, me: true }]);
        react(&mut reactions, &joy, false, true);
        react(&mut reactions, &joy, false, false);
        assert!(reactions.is_empty());
        assert_eq!(
            ReactionEmoji::parse("<a:E_Rogue_Sword:945816883838451723>"),
            Some(ReactionEmoji::Custom { id: 945816883838451723, name: "E_Rogue_Sword".into(), animated: true })
        );
        assert_eq!(ReactionEmoji::parse("<:x:1>").unwrap().path(), "x:1");
        assert_eq!(joy.label(), ":joy:");
    }

    #[test]
    fn default_avatars_follow_the_user_id() {
        let url = avatar_url(Id::new(80351110224678912), None, 80);
        assert_eq!(url, format!("{CDN}/embed/avatars/{}.png", (80351110224678912u64 >> 22) % 6));
    }
}
