//! A logged-in bot. Networking runs on a background tokio runtime, so the UI
//! only ever sees [`SessionEvent`]s arriving on a channel.

use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, LazyLock, Mutex},
};

use tokio::{runtime::Runtime, sync::mpsc, task::JoinHandle};
use twilight_cache_inmemory::InMemoryCache;
use futures_util::StreamExt as _;
use twilight_gateway::{ConfigBuilder, Event, EventTypeFlags, Intents, Message as GatewayMessage, MessageSender, Shard, ShardId};
use twilight_http::{
    Client,
    error::ErrorType,
    request::{AuditLogReason as _, Method, RequestBuilder, channel::reaction::RequestReactionType},
    response::marker::EmptyBody,
};

use crate::devtools::{ApiSource, recorder};
use crate::polls::PollDraft;
use crate::presence::BotPresence;
use twilight_model::util::Timestamp;
use crate::messages::ReactionEmoji;
use twilight_model::{
    http::attachment::Attachment,
    channel::{
        Channel, ChannelType, Message,
        message::{AllowedMentions, MentionType, PinsListing},
        thread::ThreadsListing,
    },
    guild::Member,
    gateway::{
        CloseCode,
        payload::{incoming::PresenceUpdate, outgoing::RequestGuildMembers},
    },
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker, RoleMarker, StickerMarker, TagMarker, UserMarker},
    },
    oauth::ApplicationFlags,
    user::{CurrentUser, User},
    util::ImageHash,
};

/// What every bot can ask for.
/// Server emoji and sticker changes come with `GUILD_EMOJIS_AND_STICKERS`,
/// and reactions as they happen with `GUILD_MESSAGE_REACTIONS`.
const BASE_INTENTS: Intents = Intents::GUILDS
    .union(Intents::GUILD_MESSAGES)
    .union(Intents::GUILD_EMOJIS_AND_STICKERS)
    .union(Intents::GUILD_MESSAGE_REACTIONS)
    .union(Intents::GUILD_MESSAGE_TYPING)
    .union(Intents::DIRECT_MESSAGES)
    .union(Intents::DIRECT_MESSAGE_REACTIONS)
    .union(Intents::DIRECT_MESSAGE_TYPING)
    .union(Intents::GUILD_MESSAGE_POLLS)
    .union(Intents::DIRECT_MESSAGE_POLLS)
    .union(Intents::GUILD_VOICE_STATES)
    .union(Intents::GUILD_SCHEDULED_EVENTS);

/// The intents Discord only gives a bot once they're turned on for it in the
/// Developer Portal. BotCord asks for those it has and works without the rest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PrivilegedIntents {
    /// Server Members: the full member list and member updates.
    pub members: bool,
    /// Message Content: the text of messages that don't mention the bot.
    pub message_content: bool,
    /// Presence: who is online.
    pub presences: bool,
}

impl PrivilegedIntents {
    pub const ALL: Self = Self { members: true, message_content: true, presences: true };
    pub const NONE: Self = Self { members: false, message_content: false, presences: false };

    /// Reads them from the bot's application flags. The "limited" flags are
    /// what bots in under 100 servers get, and count the same.
    pub fn from_flags(flags: ApplicationFlags) -> Self {
        Self {
            members: flags
                .intersects(ApplicationFlags::GATEWAY_GUILD_MEMBERS | ApplicationFlags::GATEWAY_GUILD_MEMBERS_LIMITED),
            message_content: flags.intersects(
                ApplicationFlags::GATEWAY_MESSAGE_CONTENT | ApplicationFlags::GATEWAY_MESSAGE_CONTENT_LIMITED,
            ),
            presences: flags
                .intersects(ApplicationFlags::GATEWAY_PRESENCE | ApplicationFlags::GATEWAY_PRESENCE_LIMITED),
        }
    }

    pub fn intents(self) -> Intents {
        let mut intents = BASE_INTENTS;
        if self.members {
            intents |= Intents::GUILD_MEMBERS;
        }
        if self.message_content {
            intents |= Intents::MESSAGE_CONTENT;
        }
        if self.presences {
            intents |= Intents::GUILD_PRESENCES;
        }
        intents
    }
}

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    // rustls needs a crypto provider picked before the first TLS connection.
    // ring builds everywhere without extra tools; it is deprecated only for
    // lacking post-quantum key exchange.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("botcord-net")
        .enable_all()
        .build()
        .expect("failed to start the network runtime")
});

/// The runtime all of BotCord's networking runs on.
pub fn runtime() -> &'static Runtime {
    &RUNTIME
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotUser {
    pub id: u64,
    pub name: String,
    pub username: String,
    pub avatar: Option<String>,
    pub verified: bool,
}

impl BotUser {
    pub fn avatar_url(&self, size: u16) -> String {
        let hash = self.avatar.as_deref().and_then(|hash| ImageHash::parse(hash.as_bytes()).ok());
        crate::messages::avatar_url(Id::new(self.id), hash, size)
    }
}

impl From<&CurrentUser> for BotUser {
    fn from(user: &CurrentUser) -> Self {
        Self {
            id: user.id.get(),
            name: user.global_name.clone().unwrap_or_else(|| user.name.clone()),
            username: crate::members::username(&user.name, user.discriminator),
            avatar: user.avatar.map(|hash| hash.to_string()),
            verified: user.public_flags.is_some_and(|flags| flags.contains(twilight_model::user::UserFlags::VERIFIED_BOT)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoginError {
    #[error("That token isn't valid. Copy it again from the Bot page in the Discord Developer Portal.")]
    InvalidToken,
    #[error(
        "The bot is missing privileged intents. Turn on Server Members Intent and Message Content Intent on the Bot page in the Discord Developer Portal."
    )]
    MissingIntents,
    #[error("Couldn't reach Discord: {0}")]
    Network(String),
    #[error("Discord closed the connection ({code}): {reason}")]
    Closed { code: u16, reason: String },
}

/// Everything the UI reads about Discord: servers, channels, roles, members
/// and recent messages. The session updates it before sending each event on.
pub type Cache = InMemoryCache;

/// How many messages to keep per channel.
const MESSAGES_PER_CHANNEL: usize = 200;

/// Applies a gateway event to the cache. Use this rather than
/// `cache.update`, which leaves out the presences that come with members.
pub fn update_cache(cache: &Cache, event: &Event) {
    cache.update(event);
    if let Event::MemberChunk(chunk) = event {
        for presence in &chunk.presences {
            cache.update(&PresenceUpdate(presence.clone()));
        }
    }
}

pub fn new_cache() -> Arc<Cache> {
    Arc::new(
        InMemoryCache::builder()
            .message_cache_size(MESSAGES_PER_CHANNEL)
            .build(),
    )
}

#[derive(Debug)]
pub enum SessionEvent {
    /// A gateway event, already applied to the session's cache.
    Gateway(Box<Event>),
    /// Which privileged intents the connection has. Sent before it starts,
    /// and again if Discord turned them down and it reconnects without.
    Intents(PrivilegedIntents),
    /// The connection ended for good; the user has to log in again.
    Failed(LoginError),
    /// A gateway event twilight has no model for, as Discord sent it: its
    /// name and data. Only those in [`RAW_EVENTS`].
    Raw { kind: String, data: serde_json::Value },
}

/// The events passed on as [`SessionEvent::Raw`].
pub const RAW_EVENTS: [&str; 5] = [
    "GUILD_SOUNDBOARD_SOUND_CREATE",
    "GUILD_SOUNDBOARD_SOUND_UPDATE",
    "GUILD_SOUNDBOARD_SOUND_DELETE",
    "GUILD_SOUNDBOARD_SOUNDS_UPDATE",
    "VOICE_CHANNEL_EFFECT_SEND",
];

/// A [`SessionEvent::Raw`] from a gateway message, if it's one.
pub fn raw_event(json: &str) -> Option<SessionEvent> {
    if !RAW_EVENTS.iter().any(|name| json.contains(name)) {
        return None;
    }
    let mut value: serde_json::Value = serde_json::from_str(json).ok()?;
    let kind = value.get("t")?.as_str()?.to_owned();
    RAW_EVENTS.contains(&kind.as_str()).then(|| SessionEvent::Raw { kind, data: value["d"].take() })
}

/// Accepts a token pasted with or without the `Bot ` prefix.
pub fn clean_token(token: &str) -> String {
    let token = token.trim();
    token.strip_prefix("Bot ").unwrap_or(token).trim().to_owned()
}

/// Checks a token against `/users/@me` and returns the bot it belongs to.
pub fn check_token(token: String) -> JoinHandle<Result<BotUser, LoginError>> {
    runtime().spawn(async move {
        let response = Client::new(token).current_user().await.map_err(|error| match error.kind() {
            ErrorType::Unauthorized => LoginError::InvalidToken,
            ErrorType::Response { status, .. } if status.get() == 401 => LoginError::InvalidToken,
            _ => LoginError::Network(error_chain(&error)),
        })?;
        let user = response
            .model()
            .await
            .map_err(|error| LoginError::Network(error_chain(&error)))?;
        Ok(BotUser::from(&user))
    })
}

/// An error and its causes, like "request failed: connection refused".
pub(crate) fn error_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// Where the UI receives a session's events.
pub type EventReceiver = mpsc::UnboundedReceiver<SessionEvent>;

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ApiError {
    #[error("The bot doesn't have permission to do that here.")]
    Forbidden,
    /// Discord turned the request down, with its reason.
    #[error("{0}")]
    Rejected(String),
    #[error("Couldn't reach Discord: {0}")]
    Network(String),
}

/// A file sent with a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upload {
    pub name: String,
    pub bytes: Arc<[u8]>,
    /// Hidden until clicked, which Discord marks with `SPOILER_` in front of
    /// the name.
    pub spoiler: bool,
}

impl Upload {
    /// The name Discord gets.
    pub fn sent_name(&self) -> String {
        if self.spoiler && !self.name.starts_with("SPOILER_") { format!("SPOILER_{}", self.name) } else { self.name.clone() }
    }
}

/// The biggest file a bot can send in a server with this many boosts'
/// worth of perks, or in a DM with `None`.
pub fn upload_limit(premium_tier: Option<twilight_model::guild::PremiumTier>) -> u64 {
    use twilight_model::guild::PremiumTier;
    const MB: u64 = 1024 * 1024;
    match premium_tier {
        Some(PremiumTier::Tier2) => 50 * MB,
        Some(PremiumTier::Tier3) => 100 * MB,
        _ => 10 * MB,
    }
}

/// How many files one message can have.
pub const MAX_UPLOADS: usize = 10;

/// What a message answers, and whether its author gets pinged.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplyTo {
    pub message: Id<MessageMarker>,
    pub ping: bool,
}

impl ReplyTo {
    /// Everything can be mentioned as usual; only the ping of the person
    /// replied to is up to the toggle.
    pub fn allowed_mentions(self) -> AllowedMentions {
        AllowedMentions {
            parse: vec![MentionType::Everyone, MentionType::Roles, MentionType::Users],
            replied_user: self.ping,
            ..Default::default()
        }
    }
}

pub type ApiFuture<T> = Pin<Box<dyn Future<Output = Result<T, ApiError>> + Send>>;

/// Discord's REST API, as far as BotCord uses it. Run the futures on
/// [`runtime`].
pub trait Api: Send + Sync + 'static {
    /// Up to `limit` messages (at most 100) before `before`, or the latest
    /// ones, newest first.
    fn channel_messages(
        &self,
        channel: Id<ChannelMarker>,
        before: Option<Id<MessageMarker>>,
        limit: u16,
    ) -> ApiFuture<Vec<Message>>;

    /// Posts a message, tagged with `nonce` so it can be told apart, with up
    /// to three of the server's stickers.
    fn create_message(
        &self,
        channel: Id<ChannelMarker>,
        content: String,
        nonce: u64,
        reply: Option<ReplyTo>,
        uploads: Vec<Upload>,
        stickers: Vec<Id<StickerMarker>>,
    ) -> ApiFuture<Message>;

    /// Changes what one of the bot's messages says.
    fn edit_message(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, content: String) -> ApiFuture<Message>;

    /// Deletes a message: the bot's own, or anyone's with Manage Messages.
    fn delete_message(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>) -> ApiFuture<()>;

    /// Reacts to a message as the bot, or takes the bot's reaction back.
    fn react(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, emoji: ReactionEmoji, add: bool) -> ApiFuture<()>;

    /// Shows the bot as typing in a channel for the next ten seconds.
    fn typing(&self, channel: Id<ChannelMarker>) -> ApiFuture<()>;

    /// Someone's account, with what the gateway leaves out: their banner
    /// and color.
    fn user(&self, user: Id<UserMarker>) -> ApiFuture<User>;

    /// Someone's membership of a server, or `None` if they aren't in it.
    fn member(&self, guild: Id<GuildMarker>, user: Id<UserMarker>) -> ApiFuture<Option<Member>>;

    /// Sends someone a direct message from the bot.
    fn send_dm(&self, user: Id<UserMarker>, content: String) -> ApiFuture<Message>;

    /// The DM channel between the bot and someone, made if it's new.
    fn open_dm(&self, user: Id<UserMarker>) -> ApiFuture<Channel>;

    /// One message, such as the first post of a forum thread.
    fn message(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>) -> ApiFuture<Message>;

    /// A channel's archived public threads, newest first. The gateway only
    /// sends active ones.
    fn archived_threads(&self, channel: Id<ChannelMarker>) -> ApiFuture<ThreadsListing>;

    /// Starts a public thread, on `message` if given.
    fn start_thread(&self, channel: Id<ChannelMarker>, message: Option<Id<MessageMarker>>, name: String) -> ApiFuture<Channel>;

    /// Posts in a forum: a thread named `name` whose first message says `content`.
    fn create_post(&self, forum: Id<ChannelMarker>, name: String, content: String, tags: Vec<Id<TagMarker>>) -> ApiFuture<Channel>;

    /// Joins a thread, or leaves it.
    fn join_thread(&self, thread: Id<ChannelMarker>, join: bool) -> ApiFuture<()>;

    /// A bot's application description, which Discord shows as its bio.
    /// `None` if it has none, or its application id isn't its user id
    /// (true of some old bots).
    fn bot_bio(&self, bot: Id<UserMarker>) -> ApiFuture<Option<String>> {
        let request = self.raw(RawMethod::Get, format!("applications/{bot}/rpc"), None);
        Box::pin(async move {
            let response = request.await?;
            if response.status != 200 {
                return Ok(None);
            }
            let info: serde_json::Value =
                serde_json::from_str(&response.body).map_err(|error| ApiError::Network(error.to_string()))?;
            Ok(info["description"].as_str().map(str::to_owned))
        })
    }

    /// Gives a member a role.
    fn add_role(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, role: Id<RoleMarker>) -> ApiFuture<()>;

    /// Takes a role away from a member.
    fn remove_role(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, role: Id<RoleMarker>) -> ApiFuture<()>;

    /// Removes someone from a server; they can join again.
    fn kick(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, reason: Option<String>) -> ApiFuture<()>;

    /// Bans someone, deleting their messages from the last `delete_seconds`.
    fn ban(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, delete_seconds: u32, reason: Option<String>) -> ApiFuture<()>;

    /// Times someone out until a Unix time in seconds, or ends their timeout.
    fn timeout(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, until: Option<i64>) -> ApiFuture<()>;

    /// Pins a message, or unpins it.
    fn pin(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, pin: bool) -> ApiFuture<()>;

    /// Up to 50 pinned messages, newest pin first, pinned before `before`
    /// (Unix seconds) if given.
    fn pins(&self, channel: Id<ChannelMarker>, before: Option<i64>) -> ApiFuture<PinsListing>;

    /// Sets someone's nickname in a server, or the bot's own when `user` is
    /// the bot. `None` goes back to their name.
    fn set_nickname(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, own: bool, nick: Option<String>) -> ApiFuture<()>;

    /// Deletes 2 to 100 messages at once, none older than two weeks.
    fn delete_messages(&self, channel: Id<ChannelMarker>, messages: Vec<Id<MessageMarker>>) -> ApiFuture<()>;

    /// Posts a poll.
    fn create_poll(&self, channel: Id<ChannelMarker>, poll: PollDraft) -> ApiFuture<Message>;

    /// Ends a poll the bot posted, before its time.
    fn end_poll(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>) -> ApiFuture<Message>;

    /// Up to 100 people who reacted with `emoji`, after `after` in id order.
    fn reaction_users(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, emoji: ReactionEmoji, after: Option<Id<UserMarker>>) -> ApiFuture<Vec<User>>;

    /// The first 100 people who picked an answer.
    fn poll_voters(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, answer: u8) -> ApiFuture<Vec<User>>;

    /// Uploads a sticker to a server: a PNG, APNG or GIF up to 512 KB.
    /// Sent as a form, so it can't go through [`Api::request`].
    fn create_sticker(&self, guild: Id<GuildMarker>, name: String, description: String, tags: String, file: Vec<u8>) -> ApiFuture<()> {
        let _ = (guild, name, description, tags, file);
        Box::pin(async { Err(ApiError::Rejected("This session can't upload stickers.".into())) })
    }

    /// A request the app makes itself, for server settings: the JSON body
    /// goes as is, and `reason` shows in the audit log. An error status is
    /// an answer here too; [`crate::server_settings`] reads it.
    fn request(&self, method: RawMethod, path: String, body: Option<String>, reason: Option<String>) -> ApiFuture<RawResponse> {
        let _ = reason;
        self.raw(method, path, body)
    }

    /// Any request, for the DevTools console. The token is added without
    /// ever being shown; an error status is an answer, not an [`ApiError`].
    fn raw(&self, method: RawMethod, path: String, body: Option<String>) -> ApiFuture<RawResponse> {
        let _ = (method, path, body);
        Box::pin(async { Err(ApiError::Rejected("This session can't send requests of its own.".into())) })
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RawMethod {
    Get,
    Post,
    Put,
    Patch,
    Delete,
}

impl RawMethod {
    pub fn parse(text: &str) -> Option<Self> {
        Some(match text.to_ascii_uppercase().as_str() {
            "GET" => Self::Get,
            "POST" => Self::Post,
            "PUT" => Self::Put,
            "PATCH" => Self::Patch,
            "DELETE" => Self::Delete,
            _ => return None,
        })
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Put => "PUT",
            Self::Patch => "PATCH",
            Self::Delete => "DELETE",
        }
    }

    fn twilight(self) -> Method {
        match self {
            Self::Get => Method::Get,
            Self::Post => Method::Post,
            Self::Put => Method::Put,
            Self::Patch => Method::Patch,
            Self::Delete => Method::Delete,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RawResponse {
    pub status: u16,
    pub body: String,
}

/// A path as typed, like `/users/@me` or a full API URL, the way
/// twilight wants it: `users/@me`.
pub fn api_path(path: &str) -> String {
    let path = path.trim();
    let path = path
        .strip_prefix("https://discord.com")
        .or_else(|| path.strip_prefix("https://discordapp.com"))
        .unwrap_or(path);
    let path = path.trim_start_matches('/');
    let path = match path.strip_prefix("api/") {
        Some(rest) => rest.strip_prefix('v').and_then(|rest| rest.split_once('/')).map_or(rest, |(_, rest)| rest),
        None => path,
    };
    path.to_owned()
}



struct HttpApi(Arc<Client>);

impl Api for HttpApi {
    fn channel_messages(
        &self,
        channel: Id<ChannelMarker>,
        before: Option<Id<MessageMarker>>,
        limit: u16,
    ) -> ApiFuture<Vec<Message>> {
        let client = self.0.clone();
        Box::pin(async move {
            let request = client.channel_messages(channel).limit(limit);
            let response = match before {
                Some(before) => request.before(before).await,
                None => request.await,
            }
            .map_err(api_error)?;
            response.models().await.map_err(|error| ApiError::Network(error_chain(&error)))
        })
    }

    fn create_message(
        &self,
        channel: Id<ChannelMarker>,
        content: String,
        nonce: u64,
        reply: Option<ReplyTo>,
        uploads: Vec<Upload>,
        stickers: Vec<Id<StickerMarker>>,
    ) -> ApiFuture<Message> {
        let client = self.0.clone();
        if !uploads.is_empty()
            && let Some(token) = client.token().map(str::to_owned)
        {
            // Sent by hand so the bytes can be counted for the progress bar.
            let payload = message_payload(&content, nonce, reply, &uploads, &stickers).to_string();
            return Box::pin(async move {
                let body = crate::upload::post(&token, channel.get(), nonce, payload, &uploads).await?;
                serde_json::from_slice(&body).map_err(|error| ApiError::Network(error.to_string()))
            });
        }
        Box::pin(async move {
            let mentions = reply.map(ReplyTo::allowed_mentions);
            let files: Vec<Attachment> = uploads
                .iter()
                .enumerate()
                .map(|(ix, upload)| Attachment::from_bytes(upload.sent_name(), upload.bytes.to_vec(), ix as u64))
                .collect();
            let silent = crate::message_actions::silent(&content).map(str::to_owned);
            let content = silent.clone().unwrap_or(content);
            let mut request = client.create_message(channel).nonce(nonce);
            if silent.is_some() {
                request = request.flags(twilight_model::channel::message::MessageFlags::SUPPRESS_NOTIFICATIONS);
            }
            if !content.is_empty() {
                request = request.content(&content);
            }
            if !files.is_empty() {
                request = request.attachments(&files);
            }
            if !stickers.is_empty() {
                request = request.sticker_ids(&stickers);
            }
            if let Some(reply) = reply {
                // A reply to a message deleted meanwhile is sent as a plain one.
                request = request.reply(reply.message).fail_if_not_exists(false).allowed_mentions(mentions.as_ref());
            }
            let response = request.await.map_err(api_error)?;
            response.model().await.map_err(|error| ApiError::Network(error_chain(&error)))
        })
    }

    fn edit_message(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, content: String) -> ApiFuture<Message> {
        let client = self.0.clone();
        Box::pin(async move {
            let response = client.update_message(channel, message).content(Some(&content)).await.map_err(api_error)?;
            response.model().await.map_err(model_error)
        })
    }

    fn delete_message(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>) -> ApiFuture<()> {
        let client = self.0.clone();
        Box::pin(async move {
            client.delete_message(channel, message).await.map_err(api_error)?;
            Ok(())
        })
    }

    fn react(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, emoji: ReactionEmoji, add: bool) -> ApiFuture<()> {
        let client = self.0.clone();
        Box::pin(async move {
            let request = match &emoji {
                ReactionEmoji::Unicode(name) => RequestReactionType::Unicode { name },
                ReactionEmoji::Custom { id, name, .. } => {
                    RequestReactionType::Custom { id: Id::new((*id).max(1)), name: (!name.is_empty()).then_some(name.as_str()) }
                }
            };
            if add {
                client.create_reaction(channel, message, &request).await.map_err(api_error)?;
            } else {
                client.delete_current_user_reaction(channel, message, &request).await.map_err(api_error)?;
            }
            Ok(())
        })
    }

    fn typing(&self, channel: Id<ChannelMarker>) -> ApiFuture<()> {
        let client = self.0.clone();
        Box::pin(async move {
            client.create_typing_trigger(channel).await.map_err(api_error)?;
            Ok(())
        })
    }

    fn user(&self, user: Id<UserMarker>) -> ApiFuture<User> {
        let client = self.0.clone();
        Box::pin(async move { client.user(user).await.map_err(api_error)?.model().await.map_err(model_error) })
    }

    fn member(&self, guild: Id<GuildMarker>, user: Id<UserMarker>) -> ApiFuture<Option<Member>> {
        let client = self.0.clone();
        Box::pin(async move {
            match client.guild_member(guild, user).await {
                Ok(response) => response.model().await.map(Some).map_err(model_error),
                Err(error) if matches!(error.kind(), ErrorType::Response { status, .. } if status.get() == 404) => {
                    Ok(None)
                }
                Err(error) => Err(api_error(error)),
            }
        })
    }

    fn open_dm(&self, user: Id<UserMarker>) -> ApiFuture<Channel> {
        let client = self.0.clone();
        Box::pin(async move { client.create_private_channel(user).await.map_err(api_error)?.model().await.map_err(model_error) })
    }

    fn message(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>) -> ApiFuture<Message> {
        let client = self.0.clone();
        Box::pin(async move { client.message(channel, message).await.map_err(api_error)?.model().await.map_err(model_error) })
    }

    fn archived_threads(&self, channel: Id<ChannelMarker>) -> ApiFuture<ThreadsListing> {
        let client = self.0.clone();
        Box::pin(async move { client.public_archived_threads(channel).await.map_err(api_error)?.model().await.map_err(model_error) })
    }

    fn start_thread(&self, channel: Id<ChannelMarker>, message: Option<Id<MessageMarker>>, name: String) -> ApiFuture<Channel> {
        let client = self.0.clone();
        Box::pin(async move {
            let response = match message {
                Some(message) => client.create_thread_from_message(channel, message, &name).await,
                None => client.create_thread(channel, &name, ChannelType::PublicThread).await,
            };
            response.map_err(api_error)?.model().await.map_err(model_error)
        })
    }

    fn create_post(&self, forum: Id<ChannelMarker>, name: String, content: String, tags: Vec<Id<TagMarker>>) -> ApiFuture<Channel> {
        let client = self.0.clone();
        Box::pin(async move {
            let post = client.create_forum_thread(forum, &name).applied_tags(&tags).message().content(&content).await;
            Ok(post.map_err(api_error)?.model().await.map_err(model_error)?.channel)
        })
    }

    fn join_thread(&self, thread: Id<ChannelMarker>, join: bool) -> ApiFuture<()> {
        let client = self.0.clone();
        Box::pin(async move {
            if join {
                client.join_thread(thread).await.map_err(api_error)?;
            } else {
                client.leave_thread(thread).await.map_err(api_error)?;
            }
            Ok(())
        })
    }

    fn send_dm(&self, user: Id<UserMarker>, content: String) -> ApiFuture<Message> {
        let client = self.0.clone();
        Box::pin(async move {
            let channel =
                client.create_private_channel(user).await.map_err(api_error)?.model().await.map_err(model_error)?;
            let response = client.create_message(channel.id).content(&content).await.map_err(api_error)?;
            response.model().await.map_err(model_error)
        })
    }

    fn add_role(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, role: Id<RoleMarker>) -> ApiFuture<()> {
        let client = self.0.clone();
        Box::pin(async move {
            client.add_guild_member_role(guild, user, role).await.map_err(api_error)?;
            Ok(())
        })
    }

    fn kick(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, reason: Option<String>) -> ApiFuture<()> {
        let client = self.0.clone();
        Box::pin(async move {
            let request = client.remove_guild_member(guild, user);
            match reason.as_deref().filter(|reason| !reason.is_empty()) {
                Some(reason) => request.reason(reason).await,
                None => request.await,
            }
            .map_err(api_error)?;
            Ok(())
        })
    }

    fn ban(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, delete_seconds: u32, reason: Option<String>) -> ApiFuture<()> {
        let client = self.0.clone();
        Box::pin(async move {
            let request = client.create_ban(guild, user).delete_message_seconds(delete_seconds);
            match reason.as_deref().filter(|reason| !reason.is_empty()) {
                Some(reason) => request.reason(reason).await,
                None => request.await,
            }
            .map_err(api_error)?;
            Ok(())
        })
    }

    fn timeout(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, until: Option<i64>) -> ApiFuture<()> {
        let client = self.0.clone();
        Box::pin(async move {
            let until = match until {
                Some(seconds) => Some(Timestamp::from_secs(seconds).map_err(|error| ApiError::Rejected(error.to_string()))?),
                None => None,
            };
            client.update_guild_member(guild, user).communication_disabled_until(until).await.map_err(api_error)?;
            Ok(())
        })
    }

    fn pin(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, pin: bool) -> ApiFuture<()> {
        let client = self.0.clone();
        Box::pin(async move {
            if pin {
                client.create_pin(channel, message).await.map_err(api_error)?;
            } else {
                client.delete_pin(channel, message).await.map_err(api_error)?;
            }
            Ok(())
        })
    }

    fn pins(&self, channel: Id<ChannelMarker>, before: Option<i64>) -> ApiFuture<PinsListing> {
        let client = self.0.clone();
        Box::pin(async move {
            let mut request = client.pins(channel).limit(50);
            if let Some(before) = before {
                request = request.before(Timestamp::from_secs(before).map_err(|error| ApiError::Rejected(error.to_string()))?);
            }
            request.await.map_err(api_error)?.model().await.map_err(model_error)
        })
    }

    fn set_nickname(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, own: bool, nick: Option<String>) -> ApiFuture<()> {
        let client = self.0.clone();
        Box::pin(async move {
            if own {
                client.update_current_member(guild).nick(nick.as_deref()).await.map_err(api_error)?;
            } else {
                client.update_guild_member(guild, user).nick(nick.as_deref()).await.map_err(api_error)?;
            }
            Ok(())
        })
    }

    fn delete_messages(&self, channel: Id<ChannelMarker>, messages: Vec<Id<MessageMarker>>) -> ApiFuture<()> {
        let client = self.0.clone();
        Box::pin(async move {
            client.delete_messages(channel, &messages).await.map_err(api_error)?;
            Ok(())
        })
    }

    fn create_poll(&self, channel: Id<ChannelMarker>, poll: PollDraft) -> ApiFuture<Message> {
        let client = self.0.clone();
        Box::pin(async move {
            let request = RequestBuilder::raw(twilight_http::request::Method::Post, format!("channels/{channel}/messages"))
                .body(poll.body().into_bytes())
                .build()
                .map_err(|error| ApiError::Rejected(error_chain(&error)))?;
            client.request::<Message>(request).await.map_err(api_error)?.model().await.map_err(model_error)
        })
    }

    fn end_poll(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>) -> ApiFuture<Message> {
        let client = self.0.clone();
        Box::pin(async move { client.end_poll(channel, message).await.map_err(api_error)?.model().await.map_err(model_error) })
    }

    fn reaction_users(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, emoji: ReactionEmoji, after: Option<Id<UserMarker>>) -> ApiFuture<Vec<User>> {
        let client = self.0.clone();
        Box::pin(async move {
            let request = match &emoji {
                ReactionEmoji::Unicode(name) => RequestReactionType::Unicode { name },
                ReactionEmoji::Custom { id, name, .. } => {
                    RequestReactionType::Custom { id: Id::new((*id).max(1)), name: (!name.is_empty()).then_some(name.as_str()) }
                }
            };
            let mut list = client.reactions(channel, message, &request).limit(100);
            if let Some(after) = after {
                list = list.after(after);
            }
            list.await.map_err(api_error)?.models().await.map_err(model_error)
        })
    }

    fn poll_voters(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, answer: u8) -> ApiFuture<Vec<User>> {
        let client = self.0.clone();
        Box::pin(async move {
            let response = client.get_answer_voters(channel, message, answer).limit(100).await.map_err(api_error)?;
            Ok(response.model().await.map_err(model_error)?.users)
        })
    }

    fn remove_role(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, role: Id<RoleMarker>) -> ApiFuture<()> {
        let client = self.0.clone();
        Box::pin(async move {
            client.remove_guild_member_role(guild, user, role).await.map_err(api_error)?;
            Ok(())
        })
    }

    fn raw(&self, method: RawMethod, path: String, body: Option<String>) -> ApiFuture<RawResponse> {
        self.request(method, path, body, None)
    }

    fn create_sticker(&self, guild: Id<GuildMarker>, name: String, description: String, tags: String, file: Vec<u8>) -> ApiFuture<()> {
        let client = self.0.clone();
        Box::pin(async move {
            client.create_guild_sticker(guild, &name, &description, &tags, &file).await.map_err(api_error)?;
            Ok(())
        })
    }

    fn request(&self, method: RawMethod, path: String, body: Option<String>, reason: Option<String>) -> ApiFuture<RawResponse> {
        let client = self.0.clone();
        Box::pin(async move {
            let mut request = RequestBuilder::raw(method.twilight(), api_path(&path));
            if let Some(body) = body {
                // Twilight marks a body as JSON itself.
                request = request.body(body.into_bytes());
            }
            if let Some(reason) = reason.filter(|reason| !reason.trim().is_empty())
                && let Ok(value) = http::HeaderValue::from_str(&audit_reason(&reason))
            {
                request = request.headers(std::iter::once((http::HeaderName::from_static("x-audit-log-reason"), value)));
            }
            let request = request.build().map_err(|error| ApiError::Rejected(error_chain(&error)))?;
            match client.request::<EmptyBody>(request).await {
                Ok(response) => {
                    let status = response.status().get();
                    let body = response.bytes().await.map_err(model_error)?;
                    Ok(RawResponse { status, body: String::from_utf8_lossy(&body).into_owned() })
                }
                Err(error) => match error.kind() {
                    ErrorType::Response { body, status, .. } => {
                        Ok(RawResponse { status: status.get(), body: String::from_utf8_lossy(body).into_owned() })
                    }
                    _ => Err(ApiError::Network(error_chain(&error))),
                },
            }
        })
    }
}

/// A new message as Discord's JSON, with its files listed but not in it.
fn message_payload(content: &str, nonce: u64, reply: Option<ReplyTo>, uploads: &[Upload], stickers: &[Id<StickerMarker>]) -> serde_json::Value {
    let silent = crate::message_actions::silent(content);
    let mut body = serde_json::json!({ "content": silent.unwrap_or(content), "nonce": nonce.to_string() });
    if silent.is_some() {
        body["flags"] = crate::message_actions::SUPPRESS_NOTIFICATIONS.into();
    }
    if let Some(reply) = reply {
        body["message_reference"] = serde_json::json!({ "message_id": reply.message.to_string(), "fail_if_not_exists": false });
        body["allowed_mentions"] = serde_json::to_value(reply.allowed_mentions()).unwrap_or_default();
    }
    if !uploads.is_empty() {
        body["attachments"] = uploads
            .iter()
            .enumerate()
            .map(|(ix, upload)| serde_json::json!({ "id": ix, "filename": upload.sent_name() }))
            .collect();
    }
    if !stickers.is_empty() {
        body["sticker_ids"] = stickers.iter().map(ToString::to_string).collect();
    }
    body
}

/// Records every call it passes on, for DevTools.
struct RecordingApi(Arc<dyn Api>);

impl RecordingApi {
    fn wrap(api: Arc<dyn Api>) -> Arc<dyn Api> {
        Arc::new(Self(api))
    }
}

fn record<T: Send + 'static>(
    source: ApiSource,
    method: &str,
    path: String,
    body: Option<&str>,
    call: ApiFuture<T>,
    describe: fn(&T) -> (Option<u16>, Option<String>),
) -> ApiFuture<T> {
    let id = recorder().api_started(source, method, &path, body);
    if id.is_none() {
        return call;
    }
    Box::pin(async move {
        let started = std::time::Instant::now();
        let result = call.await;
        let elapsed = started.elapsed();
        match &result {
            Ok(value) => {
                let (status, body) = describe(value);
                recorder().api_finished(id, elapsed, status, body.as_deref(), None);
            }
            Err(error) => {
                let status = matches!(error, ApiError::Forbidden).then_some(403);
                recorder().api_finished(id, elapsed, status, None, Some(&error.to_string()));
            }
        }
        result
    })
}

fn json_answer<T: serde::Serialize>(value: &T) -> (Option<u16>, Option<String>) {
    (Some(200), serde_json::to_string_pretty(value).ok())
}

impl Api for RecordingApi {
    fn channel_messages(
        &self,
        channel: Id<ChannelMarker>,
        before: Option<Id<MessageMarker>>,
        limit: u16,
    ) -> ApiFuture<Vec<Message>> {
        let mut path = format!("channels/{channel}/messages?limit={limit}");
        if let Some(before) = before {
            path.push_str(&format!("&before={before}"));
        }
        record(ApiSource::App, "GET", path, None, self.0.channel_messages(channel, before, limit), json_answer)
    }

    fn create_message(
        &self,
        channel: Id<ChannelMarker>,
        content: String,
        nonce: u64,
        reply: Option<ReplyTo>,
        uploads: Vec<Upload>,
        stickers: Vec<Id<StickerMarker>>,
    ) -> ApiFuture<Message> {
        let mut body = message_payload(&content, nonce, reply, &uploads, &stickers);
        // The files themselves go alongside, not in the JSON.
        if let Some(attachments) = body.get_mut("attachments").and_then(serde_json::Value::as_array_mut) {
            for (attachment, upload) in attachments.iter_mut().zip(&uploads) {
                attachment["size"] = upload.bytes.len().into();
            }
        }
        let call = self.0.create_message(channel, content, nonce, reply, uploads, stickers);
        record(ApiSource::App, "POST", format!("channels/{channel}/messages"), Some(&body.to_string()), call, json_answer)
    }

    fn edit_message(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, content: String) -> ApiFuture<Message> {
        let body = serde_json::json!({ "content": content }).to_string();
        let call = self.0.edit_message(channel, message, content);
        record(ApiSource::App, "PATCH", format!("channels/{channel}/messages/{message}"), Some(&body), call, json_answer)
    }

    fn delete_message(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>) -> ApiFuture<()> {
        let call = self.0.delete_message(channel, message);
        record(ApiSource::App, "DELETE", format!("channels/{channel}/messages/{message}"), None, call, |()| (Some(204), None))
    }

    fn react(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, emoji: ReactionEmoji, add: bool) -> ApiFuture<()> {
        let path = format!("channels/{channel}/messages/{message}/reactions/{}/@me", emoji.path());
        let call = self.0.react(channel, message, emoji, add);
        record(ApiSource::App, if add { "PUT" } else { "DELETE" }, path, None, call, |()| (Some(204), None))
    }

    fn typing(&self, channel: Id<ChannelMarker>) -> ApiFuture<()> {
        let call = self.0.typing(channel);
        record(ApiSource::App, "POST", format!("channels/{channel}/typing"), None, call, |()| (Some(204), None))
    }

    fn user(&self, user: Id<UserMarker>) -> ApiFuture<User> {
        record(ApiSource::App, "GET", format!("users/{user}"), None, self.0.user(user), json_answer)
    }

    fn member(&self, guild: Id<GuildMarker>, user: Id<UserMarker>) -> ApiFuture<Option<Member>> {
        let call = self.0.member(guild, user);
        record(ApiSource::App, "GET", format!("guilds/{guild}/members/{user}"), None, call, |member| match member {
            Some(member) => json_answer(member),
            None => (Some(404), None),
        })
    }

    fn open_dm(&self, user: Id<UserMarker>) -> ApiFuture<Channel> {
        let body = serde_json::json!({ "recipient_id": user.to_string() }).to_string();
        let call = self.0.open_dm(user);
        record(ApiSource::App, "POST", "users/@me/channels".into(), Some(&body), call, json_answer)
    }

    fn message(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>) -> ApiFuture<Message> {
        record(ApiSource::App, "GET", format!("channels/{channel}/messages/{message}"), None, self.0.message(channel, message), json_answer)
    }

    fn archived_threads(&self, channel: Id<ChannelMarker>) -> ApiFuture<ThreadsListing> {
        let path = format!("channels/{channel}/threads/archived/public");
        record(ApiSource::App, "GET", path, None, self.0.archived_threads(channel), json_answer)
    }

    fn start_thread(&self, channel: Id<ChannelMarker>, message: Option<Id<MessageMarker>>, name: String) -> ApiFuture<Channel> {
        let path = match message {
            Some(message) => format!("channels/{channel}/messages/{message}/threads"),
            None => format!("channels/{channel}/threads"),
        };
        let body = serde_json::json!({ "name": name }).to_string();
        record(ApiSource::App, "POST", path, Some(&body), self.0.start_thread(channel, message, name), json_answer)
    }

    fn create_post(&self, forum: Id<ChannelMarker>, name: String, content: String, tags: Vec<Id<TagMarker>>) -> ApiFuture<Channel> {
        let body = serde_json::json!({ "name": name, "applied_tags": tags, "message": { "content": content } }).to_string();
        let call = self.0.create_post(forum, name, content, tags);
        record(ApiSource::App, "POST", format!("channels/{forum}/threads"), Some(&body), call, json_answer)
    }

    fn join_thread(&self, thread: Id<ChannelMarker>, join: bool) -> ApiFuture<()> {
        let method = if join { "PUT" } else { "DELETE" };
        record(ApiSource::App, method, format!("channels/{thread}/thread-members/@me"), None, self.0.join_thread(thread, join), |()| (Some(204), None))
    }

    fn send_dm(&self, user: Id<UserMarker>, content: String) -> ApiFuture<Message> {
        let body = serde_json::json!({ "recipient_id": user.to_string(), "content": content }).to_string();
        let call = self.0.send_dm(user, content);
        // Two requests really: opening the DM channel, then posting in it.
        record(ApiSource::App, "POST", "users/@me/channels → channels/{dm}/messages".into(), Some(&body), call, json_answer)
    }

    fn add_role(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, role: Id<RoleMarker>) -> ApiFuture<()> {
        let call = self.0.add_role(guild, user, role);
        record(ApiSource::App, "PUT", format!("guilds/{guild}/members/{user}/roles/{role}"), None, call, |()| (Some(204), None))
    }

    fn remove_role(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, role: Id<RoleMarker>) -> ApiFuture<()> {
        let call = self.0.remove_role(guild, user, role);
        record(ApiSource::App, "DELETE", format!("guilds/{guild}/members/{user}/roles/{role}"), None, call, |()| (Some(204), None))
    }

    fn kick(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, reason: Option<String>) -> ApiFuture<()> {
        let call = self.0.kick(guild, user, reason);
        record(ApiSource::App, "DELETE", format!("guilds/{guild}/members/{user}"), None, call, |()| (Some(204), None))
    }

    fn ban(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, delete_seconds: u32, reason: Option<String>) -> ApiFuture<()> {
        let body = serde_json::json!({ "delete_message_seconds": delete_seconds }).to_string();
        let call = self.0.ban(guild, user, delete_seconds, reason);
        record(ApiSource::App, "PUT", format!("guilds/{guild}/bans/{user}"), Some(&body), call, |()| (Some(204), None))
    }

    fn timeout(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, until: Option<i64>) -> ApiFuture<()> {
        let body = serde_json::json!({ "communication_disabled_until": until }).to_string();
        let call = self.0.timeout(guild, user, until);
        record(ApiSource::App, "PATCH", format!("guilds/{guild}/members/{user}"), Some(&body), call, |()| (Some(200), None))
    }

    fn pin(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, pin: bool) -> ApiFuture<()> {
        let call = self.0.pin(channel, message, pin);
        record(ApiSource::App, if pin { "PUT" } else { "DELETE" }, format!("channels/{channel}/pins/{message}"), None, call, |()| (Some(204), None))
    }

    fn pins(&self, channel: Id<ChannelMarker>, before: Option<i64>) -> ApiFuture<PinsListing> {
        let call = self.0.pins(channel, before);
        let query = before.map(|before| format!("&before={before}")).unwrap_or_default();
        record(ApiSource::App, "GET", format!("channels/{channel}/messages/pins?limit=50{query}"), None, call, json_answer)
    }

    fn set_nickname(&self, guild: Id<GuildMarker>, user: Id<UserMarker>, own: bool, nick: Option<String>) -> ApiFuture<()> {
        let body = serde_json::json!({ "nick": nick }).to_string();
        let path = if own { format!("guilds/{guild}/members/@me") } else { format!("guilds/{guild}/members/{user}") };
        let call = self.0.set_nickname(guild, user, own, nick);
        record(ApiSource::App, "PATCH", path, Some(&body), call, |()| (Some(200), None))
    }

    fn delete_messages(&self, channel: Id<ChannelMarker>, messages: Vec<Id<MessageMarker>>) -> ApiFuture<()> {
        let body = serde_json::json!({ "messages": messages }).to_string();
        let call = self.0.delete_messages(channel, messages);
        record(ApiSource::App, "POST", format!("channels/{channel}/messages/bulk-delete"), Some(&body), call, |()| (Some(204), None))
    }

    fn create_sticker(&self, guild: Id<GuildMarker>, name: String, description: String, tags: String, file: Vec<u8>) -> ApiFuture<()> {
        let body = serde_json::json!({"name": name, "description": description, "tags": tags, "file": format!("<{} bytes>", file.len())}).to_string();
        let call = self.0.create_sticker(guild, name, description, tags, file);
        record(ApiSource::App, "POST", format!("guilds/{guild}/stickers"), Some(&body), call, |()| (Some(201), None))
    }

    fn create_poll(&self, channel: Id<ChannelMarker>, poll: PollDraft) -> ApiFuture<Message> {
        let body = poll.body();
        let call = self.0.create_poll(channel, poll);
        record(ApiSource::App, "POST", format!("channels/{channel}/messages"), Some(&body), call, json_answer)
    }

    fn end_poll(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>) -> ApiFuture<Message> {
        let call = self.0.end_poll(channel, message);
        record(ApiSource::App, "POST", format!("channels/{channel}/polls/{message}/expire"), None, call, json_answer)
    }

    fn reaction_users(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, emoji: ReactionEmoji, after: Option<Id<UserMarker>>) -> ApiFuture<Vec<User>> {
        let path = format!("channels/{channel}/messages/{message}/reactions/{}?limit=100{}", emoji.path(), after.map(|after| format!("&after={after}")).unwrap_or_default());
        let call = self.0.reaction_users(channel, message, emoji, after);
        record(ApiSource::App, "GET", path, None, call, json_answer)
    }

    fn poll_voters(&self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, answer: u8) -> ApiFuture<Vec<User>> {
        let call = self.0.poll_voters(channel, message, answer);
        record(ApiSource::App, "GET", format!("channels/{channel}/polls/{message}/answers/{answer}?limit=100"), None, call, json_answer)
    }

    fn bot_bio(&self, bot: Id<UserMarker>) -> ApiFuture<Option<String>> {
        let call = self.0.bot_bio(bot);
        record(ApiSource::App, "GET", format!("applications/{bot}/rpc"), None, call, |bio| {
            (Some(200), Some(serde_json::json!({ "description": bio }).to_string()))
        })
    }

    fn request(&self, method: RawMethod, path: String, body: Option<String>, reason: Option<String>) -> ApiFuture<RawResponse> {
        let call = self.0.request(method, path.clone(), body.clone(), reason);
        record(ApiSource::App, method.name(), api_path(&path), body.as_deref(), call, |response| {
            (Some(response.status), Some(response.body.clone()))
        })
    }

    fn raw(&self, method: RawMethod, path: String, body: Option<String>) -> ApiFuture<RawResponse> {
        let call = self.0.raw(method, path.clone(), body.clone());
        record(ApiSource::Console, method.name(), api_path(&path), body.as_deref(), call, |response| {
            (Some(response.status), Some(response.body.clone()))
        })
    }
}

/// Discord wants the audit log reason percent-encoded, as it may hold any
/// text and headers can't.
fn audit_reason(reason: &str) -> String {
    let mut out = String::new();
    for byte in reason.trim().bytes().take(512) {
        if byte.is_ascii_alphanumeric() || b"-_.~ ".contains(&byte) {
            out.push(if byte == b' ' { ' ' } else { byte as char });
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn model_error(error: twilight_http::response::DeserializeBodyError) -> ApiError {
    ApiError::Network(error_chain(&error))
}

fn api_error(error: twilight_http::Error) -> ApiError {
    match error.kind() {
        ErrorType::Response { status, .. } if status.get() == 403 => ApiError::Forbidden,
        ErrorType::Response { error: twilight_http::api_error::ApiError::General(error), .. } => {
            ApiError::Rejected(error.message.clone())
        }
        _ => ApiError::Network(error_chain(&error)),
    }
}

/// Asks for every member of a server; they arrive as member chunks.
pub type MemberRequests = Arc<dyn Fn(Id<GuildMarker>) + Send + Sync>;

/// Joins, moves between or leaves a server's voice channels: the server, the
/// channel or none to leave, then muted and deafened.
pub type VoiceRequests = Arc<dyn Fn(Id<GuildMarker>, Option<Id<ChannelMarker>>, bool, bool) + Send + Sync>;

/// The live gateway connection, for sending it commands.
struct GatewayLink {
    sender: Option<MessageSender>,
    intents: Intents,
}

impl GatewayLink {
    const CLOSED: Self = Self { sender: None, intents: Intents::empty() };
}

/// A running connection. Dropping it disconnects.
pub struct Session {
    cache: Arc<Cache>,
    api: Arc<dyn Api>,
    task: JoinHandle<()>,
    request_members: MemberRequests,
    update_voice: VoiceRequests,
    /// The gateway connection, when talking to Discord.
    link: Option<Arc<Mutex<GatewayLink>>>,
    /// The bot's status and activity, also sent again on reconnects.
    presence: Arc<Mutex<BotPresence>>,
}

impl Session {
    /// Connects to the Discord gateway.
    pub fn connect(token: String, presence: BotPresence) -> (Self, EventReceiver) {
        let cache = new_cache();
        let (events, receiver) = mpsc::unbounded_channel();
        // The client starts its rate limiter as a tokio task, so it has to be
        // made inside the runtime.
        let client = {
            let _runtime = runtime().enter();
            Client::new(token.clone())
        };
        recorder().add_secret(&token);
        let client = Arc::new(client);
        let api = RecordingApi::wrap(Arc::new(HttpApi(client.clone())));
        let link = Arc::new(Mutex::new(GatewayLink::CLOSED));
        let request_members: MemberRequests = {
            let link = link.clone();
            Arc::new(move |guild| {
                let link = link.lock().unwrap();
                // Without Server Members, Discord would close the connection.
                if let Some(sender) = &link.sender
                    && link.intents.contains(Intents::GUILD_MEMBERS)
                {
                    let presences = link.intents.contains(Intents::GUILD_PRESENCES);
                    let request = RequestGuildMembers::builder(guild).presences(presences).query("", None);
                    match sender.command(&request) {
                        Ok(()) => {
                            if recorder().is_enabled()
                                && let Ok(json) = serde_json::to_string(&request)
                            {
                                recorder().sent(&json);
                            }
                        }
                        Err(error) => tracing::warn!(%error, "could not ask for members"),
                    }
                }
            })
        };
        let update_voice: VoiceRequests = {
            let link = link.clone();
            Arc::new(move |guild, channel, mute, deaf| {
                let link = link.lock().unwrap();
                let Some(sender) = &link.sender else { return };
                let update = twilight_model::gateway::payload::outgoing::UpdateVoiceState::new(guild, channel, deaf, mute);
                match sender.command(&update) {
                    Ok(()) => {
                        if recorder().is_enabled()
                            && let Ok(json) = serde_json::to_string(&update)
                        {
                            recorder().sent(&json);
                        }
                    }
                    Err(error) => tracing::warn!(%error, "could not change the bot's voice state"),
                }
            })
        };
        let presence = Arc::new(Mutex::new(presence));
        let task = runtime().spawn(run_gateway(token, client, cache.clone(), events, link.clone(), presence.clone()));
        (Self { cache, api, task, request_members, update_voice, link: Some(link), presence }, receiver)
    }

    /// A session fed by something other than Discord, for example a
    /// recorded set of events. `task` sends the events and must apply each
    /// to `cache` first; `api` answers requests.
    pub fn from_parts(cache: Arc<Cache>, api: Arc<dyn Api>, task: JoinHandle<()>) -> Self {
        Self {
            cache,
            api: RecordingApi::wrap(api),
            task,
            request_members: Arc::new(|_| {}),
            update_voice: Arc::new(|_, _, _, _| {}),
            link: None,
            presence: Arc::new(Mutex::new(BotPresence::default())),
        }
    }

    /// Answers [`Session::request_members`] some other way.
    pub fn with_member_requests(mut self, request_members: MemberRequests) -> Self {
        self.request_members = request_members;
        self
    }

    /// Answers [`Session::update_voice_state`] some other way.
    pub fn with_voice_requests(mut self, update_voice: VoiceRequests) -> Self {
        self.update_voice = update_voice;
        self
    }

    /// Joins `channel`, or leaves the server's voice channels with none.
    /// Discord answers with events that [`crate::voice::Handshake`] takes in.
    pub fn update_voice_state(&self, guild: Id<GuildMarker>, channel: Option<Id<ChannelMarker>>, mute: bool, deaf: bool) {
        (self.update_voice)(guild, channel, mute, deaf);
    }

    /// Asks Discord for all of a server's members, if the bot has the Server
    /// Members intent. Servers only come with a few, so call this when one
    /// is opened rather than for all of them up front.
    pub fn request_members(&self, guild: Id<GuildMarker>) {
        (self.request_members)(guild);
    }

    pub fn api(&self) -> &Arc<dyn Api> {
        &self.api
    }

    /// Changes the bot's status and activity. Discord doesn't echo a bot's
    /// own presence reliably, so the cache is updated here for every server;
    /// returns those servers.
    pub fn set_presence(&self, presence: BotPresence) -> Vec<Id<GuildMarker>> {
        *self.presence.lock().unwrap() = presence.clone();
        if let Some(link) = &self.link
            && let Some(sender) = &link.lock().unwrap().sender
        {
            let command = presence.command();
            match sender.command(&command) {
                Ok(()) => {
                    if recorder().is_enabled()
                        && let Ok(json) = serde_json::to_string(&command)
                    {
                        recorder().sent(&json);
                    }
                }
                Err(error) => tracing::warn!(%error, "could not change the bot's presence"),
            }
        }
        let Some(me) = self.cache.current_user().map(|user| user.id) else { return Vec::new() };
        let guilds: Vec<Id<GuildMarker>> = self.cache.iter().guilds().map(|guild| guild.id()).collect();
        let status = presence.status.seen_as();
        for &guild in &guilds {
            let update = twilight_model::gateway::presence::Presence {
                activities: if status == twilight_model::gateway::presence::Status::Offline { Vec::new() } else { presence.activities() },
                client_status: twilight_model::gateway::presence::ClientStatus { desktop: Some(status), mobile: None, web: None, vr: None },
                guild_id: guild,
                status,
                user: twilight_model::gateway::presence::UserOrId::UserId { id: me },
            };
            self.cache.update(&PresenceUpdate(update));
        }
        guilds
    }

    /// The bot's status and activity as last set.
    pub fn presence(&self) -> BotPresence {
        self.presence.lock().unwrap().clone()
    }

    pub fn cache(&self) -> &Arc<Cache> {
        &self.cache
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn run_gateway(
    token: String,
    client: Arc<Client>,
    cache: Arc<Cache>,
    events: mpsc::UnboundedSender<SessionEvent>,
    link: Arc<Mutex<GatewayLink>>,
    presence: Arc<Mutex<BotPresence>>,
) {
    let mut privileged = match privileged_intents(&client).await {
        Ok(privileged) => privileged,
        Err(error) => {
            let _ = events.send(SessionEvent::Failed(error));
            return;
        }
    };

    loop {
        if events.send(SessionEvent::Intents(privileged)).is_err() {
            return;
        }
        let payload = presence.lock().unwrap().payload();
        match run_shard(token.clone(), privileged.intents(), payload, &cache, &events, &link).await {
            // The flags said yes but Discord said no, perhaps because an
            // intent was turned off a moment ago: carry on without any.
            Some(LoginError::MissingIntents) if privileged != PrivilegedIntents::NONE => {
                tracing::warn!("Discord refused the privileged intents; reconnecting without them");
                privileged = PrivilegedIntents::NONE;
            }
            Some(error) => {
                let _ = events.send(SessionEvent::Failed(error));
                return;
            }
            None => return,
        }
    }
}

/// Which privileged intents the bot has turned on.
async fn privileged_intents(client: &Client) -> Result<PrivilegedIntents, LoginError> {
    let response = client.current_user_application().await.map_err(|error| match error.kind() {
        ErrorType::Unauthorized => LoginError::InvalidToken,
        ErrorType::Response { status, .. } if status.get() == 401 => LoginError::InvalidToken,
        _ => LoginError::Network(error_chain(&error)),
    })?;
    let application = response.model().await.map_err(|error| LoginError::Network(error_chain(&error)))?;
    Ok(PrivilegedIntents::from_flags(application.flags.unwrap_or_else(ApplicationFlags::empty)))
}

/// Runs one gateway connection until it ends: with the error it closed
/// with, or `None` once nobody listens to its events any more.
async fn run_shard(
    token: String,
    intents: Intents,
    presence: twilight_model::gateway::payload::outgoing::update_presence::UpdatePresencePayload,
    cache: &Cache,
    events: &mpsc::UnboundedSender<SessionEvent>,
    link: &Mutex<GatewayLink>,
) -> Option<LoginError> {
    let config = ConfigBuilder::new(token, intents).presence(presence).build();
    let mut shard = Shard::with_config(ShardId::ONE, config);
    *link.lock().unwrap() = GatewayLink { sender: Some(shard.sender()), intents };
    let result = next_events(&mut shard, cache, events).await;
    *link.lock().unwrap() = GatewayLink::CLOSED;
    result
}

/// `twilight_gateway::parse`, plus the events it skips because twilight
/// 0.18 has no name for them (sticker updates).
/// The token in a raw `VOICE_SERVER_UPDATE`.
fn voice_token(json: &str) -> Option<String> {
    let value: serde_json::Value = serde_json::from_str(json).ok()?;
    Some(value["d"]["token"].as_str()?.to_owned())
}

pub fn parse_event(json: String) -> Result<Option<Event>, twilight_gateway::error::ReceiveMessageError> {
    crate::names::scan(&json);
    let stickers = json.contains("\"GUILD_STICKERS_UPDATE\"").then(|| json.clone());
    match twilight_gateway::parse(json, EventTypeFlags::all())? {
        Some(event) => Ok(Some(event.into())),
        None => Ok(stickers.and_then(|json| {
            let value: serde_json::Value = serde_json::from_str(&json).ok()?;
            (value.get("t")?.as_str()? == "GUILD_STICKERS_UPDATE").then_some(())?;
            let update = serde_json::from_value(value.get("d")?.clone()).ok()?;
            Some(Event::GuildStickersUpdate(update))
        })),
    }
}

async fn next_events(
    shard: &mut Shard,
    cache: &Cache,
    events: &mpsc::UnboundedSender<SessionEvent>,
) -> Option<LoginError> {
    // What `next_event` does, but with the raw JSON in hand for DevTools.
    while let Some(item) = shard.next().await {
        let event = match item {
            Ok(GatewayMessage::Close(frame)) => {
                recorder().disconnected();
                Event::GatewayClose(frame)
            }
            Ok(GatewayMessage::Text(json)) => {
                // A voice server's token lets anyone join the bot's call.
                if json.contains("\"VOICE_SERVER_UPDATE\"")
                    && let Some(token) = voice_token(&json)
                {
                    recorder().add_secret(&token);
                }
                if recorder().is_enabled() {
                    recorder().received(&json, shard.latency().recent().first().copied());
                }
                if let Some(raw) = raw_event(&json) {
                    if events.send(raw).is_err() {
                        return None;
                    }
                    continue;
                }
                match parse_event(json) {
                    Ok(Some(event)) => event,
                    Ok(None) => continue,
                    Err(error) => {
                        tracing::warn!(%error, "could not read a gateway event");
                        continue;
                    }
                }
            }
            Err(error) => {
                tracing::warn!(%error, "gateway error");
                continue;
            }
        };

        if let Event::GatewayClose(Some(frame)) = &event
            && let Some(error) = fatal_close(frame.code, &frame.reason)
        {
            return Some(error);
        }

        update_cache(cache, &event);
        if events.send(SessionEvent::Gateway(Box::new(event))).is_err() {
            return None;
        }
    }
    None
}

/// The error for a close code Discord won't let us reconnect after.
fn fatal_close(code: u16, reason: &str) -> Option<LoginError> {
    let close_code = CloseCode::try_from(code).ok()?;
    if close_code.can_reconnect() {
        return None;
    }
    Some(match close_code {
        CloseCode::AuthenticationFailed => LoginError::InvalidToken,
        CloseCode::InvalidIntents | CloseCode::DisallowedIntents => LoginError::MissingIntents,
        _ => LoginError::Closed { code, reason: reason.to_owned() },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn passes_on_soundboard_events() {
        let json = r#"{"op":0,"s":1,"t":"GUILD_SOUNDBOARD_SOUND_DELETE","d":{"guild_id":"1","sound_id":"2"}}"#;
        let Some(SessionEvent::Raw { kind, data }) = raw_event(json) else { panic!("not passed on") };
        assert_eq!((kind.as_str(), data["sound_id"].as_str()), ("GUILD_SOUNDBOARD_SOUND_DELETE", Some("2")));
        assert!(raw_event(r#"{"op":0,"t":"MESSAGE_CREATE","d":{"content":"GUILD_SOUNDBOARD_SOUND_DELETE"}}"#).is_none());
    }

    #[test]
    fn reads_sticker_updates() {
        let json = r#"{"op":0,"s":1,"t":"GUILD_STICKERS_UPDATE","d":{"guild_id":"1","stickers":[{"id":"2","name":"wave","description":"","tags":"wave","type":2,"format_type":1,"available":true,"guild_id":"1"}]}}"#;
        let Ok(Some(Event::GuildStickersUpdate(update))) = parse_event(json.to_owned()) else { panic!("not parsed") };
        assert_eq!(update.stickers[0].name, "wave");
    }

    #[test]
    fn names_and_limits_uploads() {
        let upload = |name: &str, spoiler| Upload { name: name.to_owned(), bytes: Arc::from(&b"x"[..]), spoiler };
        assert_eq!(upload("cat.png", false).sent_name(), "cat.png");
        assert_eq!(upload("cat.png", true).sent_name(), "SPOILER_cat.png");
        assert_eq!(upload("SPOILER_cat.png", true).sent_name(), "SPOILER_cat.png");
        use twilight_model::guild::PremiumTier;
        assert_eq!(upload_limit(None), 10 * 1024 * 1024);
        assert_eq!(upload_limit(Some(PremiumTier::Tier1)), 10 * 1024 * 1024);
        assert_eq!(upload_limit(Some(PremiumTier::Tier3)), 100 * 1024 * 1024);
    }

    #[test]
    fn cleans_bot_prefix_and_whitespace() {
        assert_eq!(clean_token("  Bot abc.def  "), "abc.def");
        assert_eq!(clean_token("abc.def\n"), "abc.def");
    }

    #[test]
    fn reads_privileged_intents_from_flags() {
        let flags = ApplicationFlags::GATEWAY_GUILD_MEMBERS_LIMITED | ApplicationFlags::GATEWAY_PRESENCE;
        let privileged = PrivilegedIntents::from_flags(flags);
        assert_eq!(privileged, PrivilegedIntents { members: true, message_content: false, presences: true });
        assert!(privileged.intents().contains(Intents::GUILD_MEMBERS | Intents::GUILD_PRESENCES));
        assert!(!privileged.intents().contains(Intents::MESSAGE_CONTENT));
        assert_eq!(PrivilegedIntents::NONE.intents(), BASE_INTENTS);
    }

    #[test]
    fn reads_api_paths_however_they_are_typed() {
        assert_eq!(api_path("/users/@me"), "users/@me");
        assert_eq!(api_path("users/@me"), "users/@me");
        assert_eq!(api_path("https://discord.com/api/v10/channels/1/messages?limit=5"), "channels/1/messages?limit=5");
        assert_eq!(api_path("/api/guilds/2"), "guilds/2");
        assert_eq!(RawMethod::parse("patch"), Some(RawMethod::Patch));
        assert_eq!(RawMethod::parse("FETCH"), None);
    }

    #[test]
    fn replies_ping_only_when_asked() {
        let quiet = ReplyTo { message: Id::new(1), ping: false }.allowed_mentions();
        assert!(!quiet.replied_user);
        // Everything else in the message can still mention people.
        assert_eq!(quiet.parse.len(), 3);
        assert!(ReplyTo { message: Id::new(1), ping: true }.allowed_mentions().replied_user);
    }

    #[test]
    fn encodes_audit_log_reasons() {
        assert_eq!(super::audit_reason(" spam in #general "), "spam in %23general");
        assert_eq!(super::audit_reason("çay"), "%C3%A7ay");
    }

    #[test]
    fn maps_fatal_close_codes() {
        assert_eq!(fatal_close(4004, ""), Some(LoginError::InvalidToken));
        assert_eq!(fatal_close(4014, ""), Some(LoginError::MissingIntents));
        assert_eq!(fatal_close(4000, ""), None);
        assert_eq!(fatal_close(1000, ""), None);
    }
}

#[cfg(test)]
mod network_tests {
    use super::*;

    /// Connecting from outside the runtime, as the UI thread does, mustn't panic.
    #[test]
    fn connects_from_outside_the_runtime() {
        let (session, _events) = Session::connect("not.a.real-token".into(), BotPresence::default());
        drop(session);
    }

    /// Talks to the real Discord API, so it only runs with `--ignored`.
    #[test]
    #[ignore]
    fn rejects_a_fake_token() {
        let result = runtime().block_on(check_token("not.a.real-token".into())).unwrap();
        assert_eq!(result, Err(LoginError::InvalidToken));
    }
}
