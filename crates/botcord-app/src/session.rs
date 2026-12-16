//! The app's view of the connection: which screen to show, the running
//! session, and what the person has selected.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
    sync::Arc,
    time::{Duration, Instant},
};

use botcord_core::{
    accounts::{self, Accounts, SavedAccount},
    dms::{self, DmChannel, Dms},
    guilds::{self, SidebarChannel},
    messages::{Author, ChatMessage},
    mutes::{self, Mutes},
    notices,
    places::{self, Place, Places},
    presence::BotPresence,
    threads::{self, Thread},
    session::{self, Api, BotUser, Cache, EventReceiver, LoginError, PrivilegedIntents, Session, SessionEvent},
    typing::TYPING_FOR,
    unread::{self, Unreads},
    voice::{Handshake, HandshakeStep, VoiceServer},
};
use gpui_kit::*;

use crate::{
    messages::{MessageStore, Outgoing},
    notifications,
    settings::AppSettings,
};
use twilight_model::{
    channel::{Channel, ChannelType},
    gateway::event::Event,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker, TagMarker, UserMarker},
    },
};

/// Makes a session from something other than a bot token, such as
/// recorded events. Used instead of the login screen when set.
pub type SessionSource = Arc<dyn Fn() -> (Session, EventReceiver) + Send + Sync>;

pub enum Status {
    LoggedOut { error: Option<SharedString> },
    Connecting,
    Ready(BotUser),
}

/// The session, for things anywhere in the app that act on it, like links.
pub struct AppSession(pub Entity<SessionModel>);

impl Global for AppSession {}

/// Someone joined, left, changed or went on- or offline in a server.
pub struct MembersChanged(pub Id<GuildMarker>);

/// The voice channel the bot is in, or is joining. Like Discord, one at a
/// time.
pub struct Call {
    pub guild: Id<GuildMarker>,
    pub channel: Id<ChannelMarker>,
    /// Discord gave the voice server to connect to.
    pub ready: bool,
    handshake: Handshake,
}

/// For the audio side, which connects and hangs up.
pub enum CallEvent {
    /// Connect to this voice server, or reconnect if already connected.
    Connect(VoiceServer),
    /// Hang up.
    Ended,
}

pub struct SessionModel {
    pub status: Status,
    session: Option<Session>,
    events: Option<Task<()>>,
    /// Servers in the order Discord listed them, then any joined later.
    pub guild_order: Vec<Id<GuildMarker>>,
    pub selected_guild: Option<Id<GuildMarker>>,
    /// Showing DMs instead of the selected server.
    pub home: bool,
    /// The DM open on the home screen.
    pub selected_dm: Option<Id<ChannelMarker>>,
    /// The bot's DMs that BotCord knows of.
    pub dms: Dms,
    /// The last channel opened in each server.
    pub selected_channels: HashMap<Id<GuildMarker>, Id<ChannelMarker>>,
    /// Channels and threads opened lately, newest first, for the quick
    /// switcher.
    pub recent: Vec<Id<ChannelMarker>>,
    pub collapsed_categories: HashSet<Id<ChannelMarker>>,
    /// Messages of the channels opened in this session.
    pub messages: Entity<MessageStore>,
    /// The privileged intents the bot has; it works without them, with less.
    pub intents: PrivilegedIntents,
    /// Servers whose full member list was asked for on this connection.
    requested_members: HashSet<Id<GuildMarker>>,
    pub call: Option<Call>,
    /// Muted and deafened from the user panel, kept between calls.
    pub self_mute: bool,
    pub self_deaf: bool,
    /// Which channels have something new, kept per bot.
    pub unread: Unreads,
    /// Messages that mentioned the bot.
    pub inbox: botcord_core::inbox::Inbox,
    /// Servers and channels that don't notify, kept per bot.
    pub mutes: Mutes,
    /// A message to scroll to and highlight once its channel shows.
    pub jump_to: Option<(Id<ChannelMarker>, Id<MessageMarker>)>,
    /// The open channel and the last message read in it before it opened,
    /// for the "NEW" line in the chat.
    pub new_since: Option<(Id<ChannelMarker>, u64)>,
    /// A channel marked unread while open: it stays unread until another
    /// opens.
    kept_unread: Option<Id<ChannelMarker>>,
    /// Writes `unread` and `dms` to disk a moment after they last changed.
    save_unread: Option<Task<()>>,
    /// Who's typing in each channel, in the order they started.
    pub typing: HashMap<Id<ChannelMarker>, Vec<Typist>>,
    /// Clears out typing that ran out.
    expire_typing: Option<Task<()>>,
    /// The thread or forum post open beside the chat.
    pub open_thread: Option<Id<ChannelMarker>>,
    /// A thread or post being started, shown beside the chat instead.
    pub new_thread: Option<NewThread>,
    /// Threads the bot is in.
    pub joined_threads: HashSet<Id<ChannelMarker>>,
    /// Archived threads of each channel, fetched when asked for. The cache
    /// only has active ones.
    pub archived: HashMap<Id<ChannelMarker>, Archived>,
    /// The bot's status and activity.
    pub presence: BotPresence,
    /// Bots saved on this computer, for the account switcher.
    pub accounts: Vec<SavedAccount>,
}

/// A thread about to be started, in a channel or forum.
#[derive(Clone)]
pub struct NewThread {
    pub parent: Id<ChannelMarker>,
    /// The message it's started on, if any.
    pub message: Option<Rc<ChatMessage>>,
    /// Whether it's a forum post, with a first message and tags.
    pub forum: bool,
    /// A name to start with, such as what was typed in a forum's search.
    pub title: String,
}

pub enum Archived {
    Loading,
    Loaded(Vec<Thread>),
    Failed(SharedString),
}

pub struct Typist {
    pub user: Id<UserMarker>,
    pub name: String,
    until: Instant,
}

impl EventEmitter<MembersChanged> for SessionModel {}
impl EventEmitter<CallEvent> for SessionModel {}

/// A gateway event twilight has no model for, like soundboard changes.
pub struct RawEvent {
    pub kind: String,
    pub data: serde_json::Value,
}

impl EventEmitter<RawEvent> for SessionModel {}

/// Someone became interested in a scheduled event, or stopped being: its
/// ID, and 1 or -1.
pub struct EventInterest {
    pub event: u64,
    pub change: i64,
}

impl EventEmitter<EventInterest> for SessionModel {}

impl SessionModel {
    /// Connects with `source` if given, else with the saved account if there
    /// is one, else starts logged out.
    pub fn new(source: Option<SessionSource>, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            status: Status::LoggedOut { error: None },
            session: None,
            events: None,
            guild_order: Vec::new(),
            selected_guild: None,
            home: false,
            selected_dm: None,
            dms: Dms::default(),
            selected_channels: HashMap::new(),
            recent: Vec::new(),
            collapsed_categories: HashSet::new(),
            messages: cx.new(|_| MessageStore::default()),
            intents: PrivilegedIntents::ALL,
            requested_members: HashSet::new(),
            call: None,
            self_mute: false,
            self_deaf: false,
            unread: Unreads::default(),
            inbox: botcord_core::inbox::Inbox::default(),
            mutes: Mutes::default(),
            jump_to: None,
            new_since: None,
            kept_unread: None,
            save_unread: None,
            typing: HashMap::new(),
            expire_typing: None,
            open_thread: None,
            new_thread: None,
            joined_threads: HashSet::new(),
            archived: HashMap::new(),
            presence: BotPresence::default(),
            accounts: Vec::new(),
        };

        if let Some(source) = source {
            let (session, events) = source();
            this.start(session, events, cx);
            return this;
        }

        let saved = Accounts::load().inspect_err(|error| tracing::warn!(%error, "could not load accounts")).unwrap_or_default();
        this.accounts = saved.saved.clone();
        if let Some(id) = saved.current {
            this.connect_saved(id, None, cx);
        }

        this
    }

    /// Logs in as a saved bot with its token from the keyring.
    fn connect_saved(&mut self, id: u64, error_if_missing: Option<SharedString>, cx: &mut Context<Self>) {
        self.status = Status::Connecting;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let token = session::runtime()
                .spawn_blocking(move || -> Result<String, accounts::AccountsError> {
                    let token = accounts::load_token(id)?;
                    let mut accounts = Accounts::load()?;
                    if accounts.current != Some(id) {
                        accounts.current = Some(id);
                        accounts.save()?;
                    }
                    Ok(token)
                })
                .await
                .map_err(|error| error.to_string())
                .and_then(|result| result.map_err(|error| error.to_string()));
            this.update(cx, |this, cx| match token {
                Ok(token) => this.connect(token, id, cx),
                Err(error) => {
                    tracing::warn!(%error, "could not read the saved token");
                    this.status = Status::LoggedOut { error: error_if_missing };
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    /// Switches to another saved bot.
    pub fn switch_account(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.viewer().is_some_and(|viewer| viewer.get() == id) || self.is_busy() {
            return;
        }
        let name = self.accounts.iter().find(|account| account.id == id).map_or_else(|| "that bot".to_owned(), |account| account.name.clone());
        self.stop(cx);
        self.connect_saved(id, Some(format!("Couldn't find the saved token for {name}. Log in with it again.").into()), cx);
    }

    /// Changes the bot's status and activity, and remembers them for it.
    pub fn set_presence(&mut self, presence: BotPresence, cx: &mut Context<Self>) {
        self.presence = presence.clone();
        if let Some(session) = &self.session {
            for guild in session.set_presence(presence.clone()) {
                cx.emit(MembersChanged(guild));
            }
        }
        if let Some(viewer) = self.viewer() {
            let id = viewer.get();
            if let Some(account) = self.accounts.iter_mut().find(|account| account.id == id) {
                account.presence = presence.clone();
            }
            session::runtime().spawn_blocking(move || {
                let saved = Accounts::load().and_then(|mut accounts| {
                    accounts.set_presence(id, presence);
                    accounts.save()
                });
                if let Err(error) = saved {
                    tracing::warn!(%error, "could not save the bot's presence");
                }
            });
        }
        cx.notify();
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.status, Status::Connecting)
    }

    /// Discord's REST API, while logged in.
    pub fn api(&self) -> Option<Arc<dyn Api>> {
        self.session.as_ref().map(|session| session.api().clone())
    }

    /// The bot's own user ID, once connected.
    pub fn viewer(&self) -> Option<Id<UserMarker>> {
        match &self.status {
            Status::Ready(user) => Some(Id::new(user.id)),
            _ => None,
        }
    }

    /// The cache of the running session, if any.
    pub fn cache(&self) -> Option<&Arc<Cache>> {
        self.session.as_ref().map(Session::cache)
    }

    pub fn log_in(&mut self, token: &str, cx: &mut Context<Self>) {
        let token = session::clean_token(token);
        if token.is_empty() || self.is_busy() {
            return;
        }
        self.status = Status::Connecting;
        cx.notify();
        let check = self.check_and_save(token.clone(), cx);
        cx.spawn(async move |this, cx| {
            let result = check.await;
            this.update(cx, |this, cx| match result {
                Ok(id) => this.connect(token, id, cx),
                Err(error) => this.fail(error, cx),
            })
            .ok();
        })
        .detach();
    }

    /// Logs in as another bot from the popup, staying on the current one
    /// until the token turns out to work.
    pub fn add_account(&mut self, token: &str, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let token = session::clean_token(token);
        if token.is_empty() {
            return Task::ready(Err("Paste the bot's token first.".into()));
        }
        let check = self.check_and_save(token.clone(), cx);
        cx.spawn(async move |this, cx| {
            let id = check.await.map_err(|error| error.to_string())?;
            this.update(cx, |this, cx| {
                if this.viewer().is_some_and(|viewer| viewer.get() == id) {
                    return;
                }
                this.stop(cx);
                this.status = Status::Connecting;
                this.connect(token, id, cx);
            })
            .map_err(|error| error.to_string())
        })
    }

    /// Checks a token with Discord and saves the bot it belongs to, with its
    /// token in the keyring. Gives the bot's ID.
    fn check_and_save(&mut self, token: String, cx: &mut Context<Self>) -> Task<Result<u64, LoginError>> {
        cx.spawn(async move |this, cx| {
            let user = match session::check_token(token.clone()).await {
                Ok(result) => result?,
                Err(error) => return Err(LoginError::Network(error.to_string())),
            };
            let id = user.id;
            let previous = this.read_with(cx, |this, _| this.accounts.iter().find(|account| account.id == id).map(|account| account.presence.clone())).ok().flatten();
            let saved = SavedAccount { id, name: user.name.clone(), avatar: user.avatar.clone(), verified: user.verified, presence: previous.unwrap_or_default() };
            let stored = session::runtime()
                .spawn_blocking(move || -> Result<Accounts, accounts::AccountsError> {
                    accounts::save_token(saved.id, &token)?;
                    let mut accounts = Accounts::load()?;
                    accounts.set_current(saved);
                    accounts.save()?;
                    Ok(accounts)
                })
                .await;
            let accounts = match stored {
                Ok(Ok(accounts)) => Some(accounts.saved),
                Ok(Err(error)) => {
                    tracing::warn!(%error, "logged in, but could not remember the account");
                    None
                }
                Err(error) => {
                    tracing::warn!(%error, "logged in, but could not remember the account");
                    None
                }
            };
            this.update(cx, |this, _| {
                if let Some(accounts) = accounts {
                    this.accounts = accounts;
                }
            })
            .ok();
            Ok(id)
        })
    }

    /// Forgets a saved bot and its token. Removing the one in use logs out
    /// of it.
    pub fn remove_account(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.viewer().is_some_and(|viewer| viewer.get() == id) {
            self.log_out(cx);
            return;
        }
        self.accounts.retain(|account| account.id != id);
        drop(forget_account(id));
        cx.notify();
    }

    pub fn log_out(&mut self, cx: &mut Context<Self>) {
        let id = match &self.status {
            Status::Ready(user) => Some(user.id),
            _ => None,
        };
        self.stop(cx);
        self.status = Status::LoggedOut { error: None };
        cx.notify();
        let Some(id) = id else { return };
        self.accounts.retain(|account| account.id != id);
        let forgotten = forget_account(id);
        // With another bot saved, carry on as that one instead of showing the
        // login screen, which is for when there are none.
        let Some(next) = self.accounts.first().map(|account| account.id) else { return };
        cx.spawn(async move |this, cx| {
            forgotten.await;
            this.update(cx, |this, cx| {
                if matches!(this.status, Status::LoggedOut { .. }) {
                    this.connect_saved(next, None, cx);
                }
            })
            .ok();
        })
        .detach();
    }

    pub fn select_guild(&mut self, guild: Id<GuildMarker>, cx: &mut Context<Self>) {
        if self.selected_guild != Some(guild) || self.home {
            self.close_thread(cx);
        }
        self.selected_guild = Some(guild);
        self.home = false;
        self.load_members(guild);
        self.read_open(cx);
        self.save_later(cx);
        cx.notify();
    }

    /// Asks for a server's whole member list the first time it's opened.
    /// Doing it for every server up front would hold every member of every
    /// server the bot is in.
    fn load_members(&mut self, guild: Id<GuildMarker>) {
        if self.intents.members
            && let Some(session) = &self.session
            && self.requested_members.insert(guild)
        {
            session.request_members(guild);
        }
    }

    /// The open channel: the last one picked in this server, or else its
    /// first text channel, like Discord.
    pub fn selected_channel(&self) -> Option<Id<ChannelMarker>> {
        if self.home {
            return self.selected_dm;
        }
        let guild = self.selected_guild?;
        let (Status::Ready(user), Some(cache)) = (&self.status, self.cache()) else {
            return self.selected_channels.get(&guild).copied();
        };
        // One saved last time may have been deleted since.
        if let Some(channel) = self.selected_channels.get(&guild)
            && cache.channel(*channel).is_some()
        {
            return Some(*channel);
        }
        guilds::sidebar(cache, guild, Id::new(user.id))
            .into_iter()
            .flat_map(|group| group.channels)
            .find(|channel| channel.can_open() && !channel.is_voice())
            .map(|channel| channel.id)
    }

    /// Shows DMs, with the last one opened.
    pub fn open_home(&mut self, cx: &mut Context<Self>) {
        self.close_thread(cx);
        self.home = true;
        if self.selected_dm.is_none() {
            self.selected_dm = self.dms.list().first().map(|dm| Id::new(dm.channel));
        }
        self.read_open(cx);
        self.save_later(cx);
        cx.notify();
    }

    pub fn open_dm(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        self.close_thread(cx);
        self.home = true;
        self.selected_dm = Some(channel);
        self.read_open(cx);
        self.save_later(cx);
        cx.notify();
    }

    /// Takes a DM off the list until they write again.
    pub fn close_dm(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        self.dms.close(channel.get());
        if self.selected_dm == Some(channel) {
            self.selected_dm = self.dms.list().first().map(|dm| Id::new(dm.channel));
            self.read_open(cx);
        }
        self.save_later(cx);
        cx.notify();
    }

    /// Whether a channel is one of the bot's DMs.
    pub fn is_dm(&self, channel: Id<ChannelMarker>) -> bool {
        self.dms.get(channel.get()).is_some()
    }

    /// Lists a DM opened elsewhere, such as from a profile, and opens it if `show`.
    pub fn remember_dm(&mut self, dm: DmChannel, show: bool, cx: &mut Context<Self>) {
        let channel = Id::new(dm.channel);
        self.dms.opened(dm);
        self.save_later(cx);
        if show {
            self.open_dm(channel, cx);
        } else {
            cx.notify();
        }
    }

    /// Opens a DM with someone, asking Discord for the channel if BotCord
    /// doesn't know it yet.
    pub fn start_dm(&mut self, user: Id<UserMarker>, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        if let Some(dm) = self.dms.with_user(user.get()) {
            self.open_dm(Id::new(dm.channel), cx);
            return Task::ready(Ok(()));
        }
        let Some(api) = self.api() else { return Task::ready(Err("Not connected.".into())) };
        let request = session::runtime().spawn(api.open_dm(user));
        cx.spawn(async move |this, cx| {
            let channel = match request.await {
                Ok(Ok(channel)) => channel,
                Ok(Err(error)) => return Err(error.to_string()),
                Err(error) => return Err(error.to_string()),
            };
            let recipient = channel.recipients.as_ref().and_then(|users| users.iter().find(|other| other.id == user)).cloned();
            this.update(cx, |this, cx| {
                let mut dm = match recipient {
                    Some(recipient) => DmChannel::new(channel.id.get(), &recipient),
                    None => {
                        let cached = this.cache().and_then(|cache| cache.user(user).map(|user| (botcord_core::members::username(&user.name, user.discriminator), user.global_name.clone(), user.avatar, user.bot, botcord_core::members::verified_bot(&user))));
                        let (username, global, avatar, bot, verified) = cached.unwrap_or_else(|| (user.to_string(), None, None, false, false));
                        DmChannel { channel: channel.id.get(), user: user.get(), name: global.unwrap_or_else(|| username.clone()), username, avatar: avatar.map(|hash| hash.to_string()), bot, verified, last_message: 0 }
                    }
                };
                dm.last_message = channel.last_message_id.map_or(0, |id| id.get());
                this.remember_dm(dm, true, cx);
            })
            .map_err(|error| error.to_string())
        })
    }

    /// DMs with something new, for the server bar, newest first.
    pub fn unread_dms(&self) -> Vec<(&DmChannel, u32)> {
        self.dms
            .list()
            .iter()
            .filter(|dm| self.unread.is_unread(dm.channel) && !self.mutes.channel(dm.channel))
            .map(|dm| (dm, self.unread.mentions(dm.channel)))
            .collect()
    }

    pub fn select_channel(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        if let Some(guild) = self.selected_guild {
            // A thread stays open beside its own channel.
            if self.selected_channel() != Some(channel) {
                self.close_thread(cx);
            }
            self.selected_channels.insert(guild, channel);
            self.visited(channel);
            self.read_open(cx);
            self.save_later(cx);
            cx.notify();
        }
    }

    fn visited(&mut self, channel: Id<ChannelMarker>) {
        self.recent.retain(|id| *id != channel);
        self.recent.insert(0, channel);
        self.recent.truncate(12);
    }

    /// Joins a voice channel and opens its chat, leaving any other call.
    pub fn join_voice(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        let (Some(guild), Some(me)) = (self.selected_guild, self.viewer()) else { return };
        self.select_channel(channel, cx);
        if self.call.as_ref().is_some_and(|call| call.channel == channel) {
            return;
        }
        let Some(session) = &self.session else { return };
        if let Some(call) = self.call.take()
            && call.guild != guild
        {
            session.update_voice_state(call.guild, None, false, false);
            cx.emit(CallEvent::Ended);
        }
        session.update_voice_state(guild, Some(channel), self.self_mute, self.self_deaf);
        // Moving within a server keeps the call; Discord sends a new server
        // only if it has to.
        match &mut self.call {
            Some(call) => {
                call.channel = channel;
                call.handshake.channel = channel;
            }
            None => self.call = Some(Call { guild, channel, ready: false, handshake: Handshake::new(guild, channel, me) }),
        }
        cx.notify();
    }

    /// Hangs up.
    pub fn leave_voice(&mut self, cx: &mut Context<Self>) {
        let Some(call) = self.call.take() else { return };
        if let Some(session) = &self.session {
            session.update_voice_state(call.guild, None, false, false);
        }
        cx.emit(CallEvent::Ended);
        cx.notify();
    }

    pub fn set_self_mute(&mut self, mute: bool, cx: &mut Context<Self>) {
        self.self_mute = mute;
        // Like Discord, unmuting undeafens too.
        if !mute {
            self.self_deaf = false;
        }
        self.send_voice_state();
        cx.notify();
    }

    pub fn set_self_deaf(&mut self, deaf: bool, cx: &mut Context<Self>) {
        self.self_deaf = deaf;
        self.self_mute = deaf || self.self_mute;
        self.send_voice_state();
        cx.notify();
    }

    fn send_voice_state(&self) {
        if let (Some(call), Some(session)) = (&self.call, &self.session) {
            session.update_voice_state(call.guild, Some(call.channel), self.self_mute, self.self_deaf);
        }
    }

    fn track_call(&mut self, event: &Event, cx: &mut Context<Self>) {
        let Some(call) = &mut self.call else { return };
        match call.handshake.update(event) {
            HandshakeStep::Nothing => {}
            HandshakeStep::Ready(server) => {
                call.ready = true;
                call.channel = server.channel;
                cx.emit(CallEvent::Connect(server));
            }
            HandshakeStep::Moved(channel) => call.channel = channel,
            HandshakeStep::Ended => {
                self.call = None;
                cx.emit(CallEvent::Ended);
            }
        }
    }

    /// Opens a thread or forum post beside its channel, switching to that
    /// channel if another is open.
    pub fn open_thread(&mut self, thread: Id<ChannelMarker>, cx: &mut Context<Self>) {
        let parent = self.thread(thread).and_then(|thread| thread.parent);
        if let (Some(parent), Some(guild)) = (parent, self.selected_guild)
            && !self.home
        {
            self.selected_channels.insert(guild, parent);
        }
        self.new_thread = None;
        self.open_thread = Some(thread);
        self.visited(thread);
        if self.unread.mark_read(thread.get()).is_some() {
            self.save_later(cx);
        }
        self.read_open(cx);
        cx.notify();
    }

    pub fn close_thread(&mut self, cx: &mut Context<Self>) {
        if self.open_thread.take().is_some() | self.new_thread.take().is_some() {
            cx.notify();
        }
    }

    /// Shows the form for a new thread or post beside `parent`.
    pub fn start_new_thread(&mut self, parent: Id<ChannelMarker>, message: Option<Rc<ChatMessage>>, title: String, cx: &mut Context<Self>) {
        let forum = self.cache().and_then(|cache| cache.channel(parent).map(|channel| threads::is_forum(channel.kind))).unwrap_or(false);
        self.open_thread = None;
        self.new_thread = Some(NewThread { parent, message, forum, title });
        cx.notify();
    }

    /// A thread, from the cache or from the archived ones fetched.
    pub fn thread(&self, id: Id<ChannelMarker>) -> Option<Thread> {
        self.cache().and_then(|cache| threads::thread(cache, id)).or_else(|| {
            self.archived.values().find_map(|archived| match archived {
                Archived::Loaded(list) => list.iter().find(|thread| thread.id == id).cloned(),
                _ => None,
            })
        })
    }

    /// A thread as a channel to chat in, archived ones too.
    pub fn thread_channel(&self, id: Id<ChannelMarker>) -> Option<SidebarChannel> {
        let viewer = self.viewer()?;
        if let Some(channel) = self.cache().and_then(|cache| guilds::channel(cache, id, viewer)) {
            return Some(channel);
        }
        let thread = self.thread(id)?;
        let kind = if thread.private { ChannelType::PrivateThread } else { ChannelType::PublicThread };
        Some(SidebarChannel { id, name: thread.name, kind, topic: None, position: 0, parent: thread.parent })
    }

    /// Asks Discord for a channel's archived threads, once per connection
    /// unless it failed.
    pub fn load_archived(&mut self, parent: Id<ChannelMarker>, cx: &mut Context<Self>) {
        if matches!(self.archived.get(&parent), Some(Archived::Loading | Archived::Loaded(_))) {
            return;
        }
        let Some(api) = self.api() else { return };
        self.archived.insert(parent, Archived::Loading);
        let request = session::runtime().spawn(api.archived_threads(parent));
        cx.spawn(async move |this, cx| {
            let result = match request.await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(error) => Err(error.to_string()),
            };
            this.update(cx, |this, cx| {
                // Not if logged out in the meantime.
                if !this.archived.contains_key(&parent) {
                    return;
                }
                let archived = match result {
                    Ok(listing) => {
                        let me = this.viewer();
                        for member in &listing.members {
                            if member.user_id.is_none() || member.user_id == me {
                                this.joined_threads.extend(member.id);
                            }
                        }
                        Archived::Loaded(listing.threads.iter().filter_map(Thread::from_channel).collect())
                    }
                    Err(error) => {
                        tracing::warn!(%error, %parent, "couldn't load archived threads");
                        Archived::Failed(error.into())
                    }
                };
                this.archived.insert(parent, archived);
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Starts the thread or post in `new_thread`, then opens it. A thread's
    /// first message is sent after it's made; a post's is part of it.
    pub fn create_thread(&mut self, name: String, content: String, tags: Vec<Id<TagMarker>>, cx: &mut Context<Self>) -> Task<Result<(), String>> {
        let (Some(new), Some(api)) = (self.new_thread.clone(), self.api()) else { return Task::ready(Err("Not connected.".into())) };
        let request = if new.forum {
            session::runtime().spawn(api.create_post(new.parent, name, content.clone(), tags))
        } else {
            session::runtime().spawn(api.start_thread(new.parent, new.message.as_ref().map(|message| message.id), name))
        };
        cx.spawn(async move |this, cx| {
            let thread: Channel = match request.await {
                Ok(Ok(thread)) => thread,
                Ok(Err(error)) => return Err(error.to_string()),
                Err(error) => return Err(error.to_string()),
            };
            this.update(cx, |this, cx| {
                // Whoever starts a thread is in it.
                this.joined_threads.insert(thread.id);
                if let Some(cache) = this.cache() {
                    // So it can open before the gateway says it exists.
                    cache.update(&twilight_model::gateway::payload::incoming::ThreadCreate(thread.clone()));
                }
                this.open_thread(thread.id, cx);
                if !new.forum && !content.trim().is_empty()
                    && let Status::Ready(user) = &this.status
                {
                    let author = Author { id: Id::new(user.id), name: user.name.clone(), avatar_url: user.avatar_url(64), bot: true, verified: user.verified, flair: Default::default() };
                    let outgoing = Outgoing { content, reply: None, uploads: Vec::new(), stickers: Vec::new() };
                    this.messages.update(cx, |messages, cx| {
                        messages.start_empty(thread.id);
                        messages.send(thread.id, author, outgoing, cx);
                    });
                }
            })
            .map_err(|error| error.to_string())
        })
    }

    /// Joins a thread or leaves it.
    pub fn join_thread(&mut self, thread: Id<ChannelMarker>, join: bool, cx: &mut Context<Self>) {
        let Some(api) = self.api() else { return };
        let request = session::runtime().spawn(api.join_thread(thread, join));
        cx.spawn(async move |this, cx| {
            let result = request.await.map_err(|error| error.to_string()).and_then(|result| result.map_err(|error| error.to_string()));
            this.update(cx, |this, cx| match result {
                Ok(()) => {
                    if join {
                        this.joined_threads.insert(thread);
                    } else {
                        this.joined_threads.remove(&thread);
                    }
                    cx.notify();
                }
                Err(error) => tracing::warn!(%error, %thread, "couldn't join or leave a thread"),
            })
            .ok();
        })
        .detach();
    }

    /// Notes which threads the bot is in from a thread event.
    fn track_threads(&mut self, event: &Event, me: Option<Id<UserMarker>>, cx: &mut Context<Self>) {
        let is_me = |user: Option<Id<UserMarker>>| user.is_none() || user == me;
        match event {
            Event::GuildCreate(guild) => {
                if let twilight_model::gateway::payload::incoming::GuildCreate::Available(guild) = &**guild {
                    for thread in &guild.threads {
                        if thread.member.as_ref().is_some_and(|member| is_me(member.user_id)) {
                            self.joined_threads.insert(thread.id);
                        }
                        if let Some(latest) = thread.last_message_id {
                            self.unread.connected(thread.id.get(), latest.get());
                        }
                    }
                }
            }
            Event::ThreadCreate(thread) => {
                if thread.member.as_ref().is_some_and(|member| is_me(member.user_id)) || (thread.owner_id.is_some() && thread.owner_id == me) {
                    self.joined_threads.insert(thread.id);
                }
            }
            Event::ThreadMemberUpdate(update) => {
                if is_me(update.member.user_id) {
                    self.joined_threads.extend(update.member.id);
                }
            }
            Event::ThreadMembersUpdate(update) => {
                if update.added_members.iter().any(|member| is_me(member.user_id)) {
                    self.joined_threads.insert(update.id);
                }
                if me.is_some_and(|me| update.removed_member_ids.contains(&me)) {
                    self.joined_threads.remove(&update.id);
                }
            }
            Event::ThreadListSync(sync) => {
                for member in &sync.members {
                    if is_me(member.user_id) {
                        self.joined_threads.extend(member.id);
                    }
                }
            }
            Event::ThreadDelete(thread) => {
                self.joined_threads.remove(&thread.id);
                if self.open_thread == Some(thread.id) {
                    self.close_thread(cx);
                }
            }
            _ => {}
        }
    }

    /// Marks the open channel read. What was new in it keeps its "NEW" line
    /// until another channel opens.
    fn read_open(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.selected_channel() else { return };
        if self.kept_unread == Some(channel) {
            return;
        }
        self.kept_unread = None;
        if self.new_since.is_some_and(|(open, _)| open != channel) {
            self.new_since = None;
        }
        if let Some(before) = self.unread.mark_read(channel.get()) {
            self.new_since = Some((channel, before));
            self.save_later(cx);
        }
    }

    /// Writes what was read, the DM list and where the app is, after a
    /// moment's quiet.
    /// Saves the inbox after a change made elsewhere.
    pub fn save_inbox(&mut self, cx: &mut Context<Self>) {
        self.save_later(cx);
    }

    fn save_later(&mut self, cx: &mut Context<Self>) {
        self.save_unread = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let Ok((read, dms, places, inbox)) = this.update(cx, |this, _| (this.unread.snapshot(), this.dms.snapshot(), this.places(), this.inbox.snapshot())) else { return };
            let mutes = places.as_ref().map(|(bot, _)| (*bot, this.update(cx, |this, _| this.mutes.clone()).unwrap_or_default()));
            let saved = session::runtime()
                .spawn_blocking(move || {
                    unread::save(read)?;
                    dms::save(dms)?;
                    botcord_core::inbox::save(inbox)?;
                    if let Some(mutes) = mutes {
                        mutes::save(mutes)?;
                    }
                    match places {
                        Some(places) => places::save(places),
                        None => Ok(()),
                    }
                })
                .await;
            match saved {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::warn!(%error, "could not save read states and DMs"),
                Err(error) => tracing::warn!(%error, "could not save read states and DMs"),
            }
        }));
    }

    /// Where the app is, to come back to it next time.
    fn places(&self) -> Option<(u64, Places)> {
        let bot = self.viewer()?.get();
        let mut channels: Vec<_> = self.selected_channels.iter().map(|(guild, channel)| Place { guild: guild.get(), channel: channel.get() }).collect();
        channels.sort_by_key(|place| place.guild);
        Some((bot, Places { guild: self.selected_guild.map(Id::get), home: self.home, dm: self.selected_dm.map(Id::get), channels }))
    }

    /// Whether a server has channels with something new, and how many times
    /// the bot was mentioned in them.
    /// A muted server shows no pill, though its mentions still count.
    pub fn guild_unread(&self, guild: Id<GuildMarker>) -> (bool, u32) {
        let (Some(viewer), Some(cache)) = (self.viewer(), self.cache()) else { return (false, 0) };
        let muted = self.mutes.guild(guild.get());
        guilds::sidebar(cache, guild, viewer).into_iter().flat_map(|group| group.channels).fold((false, 0), |(unread, mentions), channel| {
            let (new, pings) = self.channel_unread(channel.id);
            (unread || (new && !muted), mentions + pings)
        })
    }

    /// Whether a channel, thread or DM has something new, and how many
    /// times it pinged the bot. A muted one shows only its mentions.
    pub fn channel_unread(&self, channel: Id<ChannelMarker>) -> (bool, u32) {
        let id = channel.get();
        (self.unread.is_unread(id) && !self.mutes.channel(id), self.unread.mentions(id))
    }

    /// Mentions waiting everywhere, for the window title.
    pub fn total_mentions(&self) -> u32 {
        self.unread.total_mentions()
    }

    /// Whether a message in `channel` stays quiet: it, its server or, for a
    /// thread, its channel is muted.
    pub fn is_muted(&self, guild: Option<Id<GuildMarker>>, channel: Id<ChannelMarker>) -> bool {
        let parent = self.cache().and_then(|cache| cache.channel(channel).and_then(|channel| channel.parent_id));
        guild.is_some_and(|guild| self.mutes.guild(guild.get()))
            || self.mutes.channel(channel.get())
            || parent.is_some_and(|parent| threads_parent_muted(&self.mutes, self.thread(channel).is_some(), parent))
    }

    pub fn set_guild_muted(&mut self, guild: Id<GuildMarker>, muted: bool, cx: &mut Context<Self>) {
        self.mutes.set_guild(guild.get(), muted);
        self.save_later(cx);
        cx.notify();
    }

    pub fn set_channel_muted(&mut self, channel: Id<ChannelMarker>, muted: bool, cx: &mut Context<Self>) {
        self.mutes.set_channel(channel.get(), muted);
        self.save_later(cx);
        cx.notify();
    }

    /// Marks a channel, thread or DM read.
    pub fn mark_read(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        if self.unread.mark_read(channel.get()).is_some() {
            self.save_later(cx);
            cx.notify();
        }
    }

    /// Makes `message` and everything after it unread, with the "NEW" line
    /// above it, as Discord's Mark Unread does.
    pub fn mark_unread(&mut self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, cx: &mut Context<Self>) {
        self.unread.mark_unread(channel.get(), message.get());
        if self.selected_channel() == Some(channel) {
            self.kept_unread = Some(channel);
            self.new_since = Some((channel, message.get().saturating_sub(1)));
        }
        self.save_later(cx);
        cx.notify();
    }

    /// Marks every channel and thread in a server read.
    pub fn mark_guild_read(&mut self, guild: Id<GuildMarker>, cx: &mut Context<Self>) {
        let (Some(viewer), Some(cache)) = (self.viewer(), self.cache().cloned()) else { return };
        let mut channels: Vec<_> = guilds::sidebar(&cache, guild, viewer).into_iter().flat_map(|group| group.channels).map(|channel| channel.id).collect();
        channels.extend(cache.guild_channels(guild).map(|ids| ids.iter().copied().collect::<Vec<_>>()).unwrap_or_default());
        let mut changed = false;
        for channel in channels {
            changed |= self.unread.mark_read(channel.get()).is_some();
        }
        if changed {
            self.save_later(cx);
            cx.notify();
        }
    }

    /// Opens a channel, thread or DM, wherever it is, and scrolls to
    /// `message` if given.
    pub fn go_to(&mut self, guild: Option<Id<GuildMarker>>, channel: Id<ChannelMarker>, message: Option<Id<MessageMarker>>, cx: &mut Context<Self>) {
        self.jump_to = message.map(|message| (channel, message));
        match guild {
            None => self.open_dm(channel, cx),
            Some(guild) => {
                if self.selected_guild != Some(guild) || self.home {
                    self.select_guild(guild, cx);
                }
                if self.thread(channel).is_some() {
                    self.open_thread(channel, cx);
                } else {
                    self.select_channel(channel, cx);
                }
            }
        }
        cx.notify();
    }

    /// Shows a desktop notification for a message that pings the bot, unless
    /// it's muted, notifications are off or it's open in front of them.
    fn notify(&self, message: &twilight_model::channel::Message, open: bool, cx: &mut Context<Self>) {
        let silent = message.flags.is_some_and(|flags| flags.bits() & botcord_core::message_actions::SUPPRESS_NOTIFICATIONS != 0);
        if silent || !AppSettings::notifications(cx) || self.is_muted(message.guild_id, message.channel_id) || (open && cx.active_window().is_some()) {
            return;
        }
        let Some(cache) = self.cache() else { return };
        let notice = notices::notice(cache, message);
        let target = notifications::Target { guild: message.guild_id, channel: message.channel_id, message: message.id };
        notifications::show(notice, Some(target), cx);
    }

    /// The names of the people typing in a channel.
    pub fn typing_names(&self, channel: Id<ChannelMarker>) -> Vec<String> {
        self.typing.get(&channel).map(|typists| typists.iter().map(|typist| typist.name.clone()).collect()).unwrap_or_default()
    }

    fn started_typing(&mut self, event: &twilight_model::gateway::payload::incoming::TypingStart, cx: &mut Context<Self>) {
        let cached = self.cache().and_then(|cache| {
            let account = cache.user(event.user_id);
            let nick = event.guild_id.and_then(|guild| cache.member(guild, event.user_id)).and_then(|member| member.nick().map(str::to_owned));
            nick.or_else(|| account.map(|account| account.global_name.clone().unwrap_or_else(|| account.name.clone())))
        });
        let name = event
            .member
            .as_ref()
            .and_then(|member| member.nick.clone().or_else(|| member.user.global_name.clone()).or_else(|| Some(member.user.name.clone())))
            .or(cached)
            .unwrap_or_else(|| "Someone".into());
        let until = Instant::now() + TYPING_FOR;
        let typists = self.typing.entry(event.channel_id).or_default();
        match typists.iter_mut().find(|typist| typist.user == event.user_id) {
            Some(typist) => typist.until = until,
            None => typists.push(Typist { user: event.user_id, name, until }),
        }
        self.expire_typing_later(cx);
    }

    /// Wakes up when the next person stops counting as typing.
    fn expire_typing_later(&mut self, cx: &mut Context<Self>) {
        let Some(next) = self.typing.values().flatten().map(|typist| typist.until).min() else {
            self.expire_typing = None;
            return;
        };
        self.expire_typing = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(next.saturating_duration_since(Instant::now())).await;
            this.update(cx, |this, cx| {
                let now = Instant::now();
                for typists in this.typing.values_mut() {
                    typists.retain(|typist| typist.until > now);
                }
                this.typing.retain(|_, typists| !typists.is_empty());
                this.expire_typing_later(cx);
                cx.notify();
            })
            .ok();
        }));
    }

    pub fn toggle_category(&mut self, category: Id<ChannelMarker>, cx: &mut Context<Self>) {
        if !self.collapsed_categories.remove(&category) {
            self.collapsed_categories.insert(category);
        }
        cx.notify();
    }

    fn connect(&mut self, token: String, id: u64, cx: &mut Context<Self>) {
        self.presence = self.accounts.iter().find(|account| account.id == id).map(|account| account.presence.clone()).unwrap_or_default();
        let (session, events) = Session::connect(token, self.presence.clone());
        self.start(session, events, cx);
    }

    fn start(&mut self, session: Session, mut events: EventReceiver, cx: &mut Context<Self>) {
        let api = session.api().clone();
        self.messages.update(cx, |messages, _| messages.reset(Some(api)));
        self.session = Some(session);
        self.guild_order.clear();
        self.status = Status::Connecting;
        self.events = Some(cx.spawn(async move |this, cx| {
            while let Some(event) = events.recv().await {
                if this.update(cx, |this, cx| this.handle(event, cx)).is_err() {
                    break;
                }
            }
        }));
        cx.notify();
    }

    fn stop(&mut self, cx: &mut Context<Self>) {
        if self.call.take().is_some() {
            cx.emit(CallEvent::Ended);
        }
        self.requested_members.clear();
        self.messages.update(cx, |messages, _| messages.reset(None));
        self.session = None;
        self.events = None;
        self.guild_order.clear();
        self.selected_guild = None;
        self.selected_channels.clear();
        self.home = false;
        self.selected_dm = None;
        self.typing.clear();
        self.expire_typing = None;
        self.open_thread = None;
        self.new_thread = None;
        self.joined_threads.clear();
        self.archived.clear();
    }

    fn handle(&mut self, event: SessionEvent, cx: &mut Context<Self>) {
        match event {
            SessionEvent::Gateway(event) => self.handle_gateway(*event, cx),
            SessionEvent::Intents(intents) => {
                if intents != PrivilegedIntents::ALL {
                    tracing::info!(?intents, "connecting without some privileged intents");
                }
                self.intents = intents;
                cx.notify();
            }
            SessionEvent::Raw { kind, data } => cx.emit(RawEvent { kind, data }),
            SessionEvent::Failed(error) => {
                if error == LoginError::InvalidToken
                    && let Ok(Some(id)) = Accounts::load().map(|accounts| accounts.current)
                {
                    drop(forget_account(id));
                }
                self.fail(error, cx);
            }
        }
    }

    fn handle_gateway(&mut self, event: Event, cx: &mut Context<Self>) {
        if let Some(guild) = members_changed(&event, self.intents) {
            cx.emit(MembersChanged(guild));
        }
        match &event {
            Event::GuildScheduledEventUserAdd(add) => cx.emit(EventInterest { event: add.guild_scheduled_event_id.get(), change: 1 }),
            Event::GuildScheduledEventUserRemove(remove) => cx.emit(EventInterest { event: remove.guild_scheduled_event_id.get(), change: -1 }),
            _ => {}
        }
        let me = match &self.status {
            Status::Ready(user) => Some(Id::new(user.id)),
            _ => None,
        };
        self.track_threads(&event, me, cx);
        self.track_call(&event, cx);
        match &event {
            Event::Ready(ready) => {
                // A new connection: whatever was asked for before is gone.
                self.requested_members.clear();
                self.guild_order = ready.guilds.iter().map(|guild| guild.id).collect();
                if self.viewer() != Some(ready.user.id) {
                    self.unread = Unreads::load(ready.user.id.get());
                    self.inbox = botcord_core::inbox::Inbox::load(ready.user.id.get());
                    self.dms = Dms::load(ready.user.id.get());
                    self.mutes = Mutes::load(ready.user.id.get());
                    self.new_since = None;
                    // Back where this bot was left, as far as it still exists.
                    let places = Places::load(ready.user.id.get());
                    self.selected_guild = places.guild.and_then(Id::new_checked).filter(|guild| self.guild_order.contains(guild));
                    self.selected_channels = places.channels.iter().filter_map(|place| Some((Id::new_checked(place.guild)?, Id::new_checked(place.channel)?))).collect();
                    self.selected_dm = places.dm.filter(|dm| self.dms.get(*dm).is_some()).and_then(Id::new_checked);
                    self.home = places.home;
                }
                let user = BotUser::from(&ready.user);
                // The bot may have been renamed or verified since it was saved.
                if let Some(account) = self.accounts.iter_mut().find(|account| account.id == user.id)
                    && (account.name != user.name || account.avatar != user.avatar || account.verified != user.verified)
                {
                    account.name = user.name.clone();
                    account.avatar = user.avatar.clone();
                    account.verified = user.verified;
                    let user = user.clone();
                    session::runtime().spawn_blocking(move || {
                        let saved = Accounts::load().and_then(|mut accounts| {
                            if accounts.refresh(user.id, &user.name, user.avatar.as_deref(), user.verified) {
                                accounts.save()?;
                            }
                            Ok(())
                        });
                        if let Err(error) = saved {
                            tracing::warn!(%error, "could not update the saved bot");
                        }
                    });
                }
                self.status = Status::Ready(user);
            }
            Event::GuildCreate(guild) => {
                if let twilight_model::gateway::payload::incoming::GuildCreate::Available(guild) = &**guild {
                    for channel in &guild.channels {
                        if let Some(latest) = channel.last_message_id {
                            self.unread.connected(channel.id.get(), latest.get());
                        }
                    }
                }
                if !self.guild_order.contains(&guild.id()) {
                    self.guild_order.push(guild.id());
                }
                if self.selected_guild.is_none() {
                    self.selected_guild = Some(guild.id());
                }
                if self.selected_guild == Some(guild.id()) {
                    self.load_members(guild.id());
                    self.read_open(cx);
                }
            }
            Event::GuildDelete(guild) if !guild.unavailable.unwrap_or(false) => {
                self.guild_order.retain(|id| *id != guild.id);
                self.selected_channels.remove(&guild.id);
                if self.selected_guild == Some(guild.id) {
                    self.selected_guild = self.guild_order.first().copied();
                }
            }
            Event::TypingStart(typing) => {
                if Some(typing.user_id) == me {
                    return;
                }
                self.started_typing(typing, cx);
            }
            Event::MessageCreate(message) => {
                // Sending a message ends typing, as in Discord.
                let mut stopped = false;
                if let Some(typists) = self.typing.get_mut(&message.channel_id) {
                    let before = typists.len();
                    typists.retain(|typist| typist.user != message.author.id);
                    stopped = typists.len() != before;
                }
                let open = (self.selected_channel() == Some(message.channel_id) && self.kept_unread != Some(message.channel_id)) || self.open_thread == Some(message.channel_id);
                let mut listed = false;
                let dm = message.guild_id.is_none();
                if dm {
                    let other = (Some(message.author.id) != me).then_some(&message.author);
                    listed = self.dms.arrived(message.channel_id.get(), message.id.get(), other);
                }
                // Every message in a DM pings, as in Discord.
                let mentions = dm || me.zip(self.cache()).is_some_and(|(me, cache)| guilds::mentions(cache, message, me));
                let changed = listed | self.unread.arrived(message.channel_id.get(), message.id.get(), message.author.id.get(), mentions, open);
                if mentions && Some(message.author.id) != me {
                    self.notify(message, open, cx);
                    if !dm {
                        self.inbox.add(message);
                        self.save_later(cx);
                    }
                }
                self.messages.update(cx, |messages, cx| messages.handle(&event, me, cx));
                if changed {
                    self.save_later(cx);
                }
                if changed || stopped {
                    cx.notify();
                }
                return;
            }
            Event::MessageUpdate(_)
            | Event::MessageDelete(_)
            | Event::MessageDeleteBulk(_)
            | Event::MessagePollVoteAdd(_)
            | Event::MessagePollVoteRemove(_)
            | Event::ReactionAdd(_)
            | Event::ReactionRemove(_)
            | Event::ReactionRemoveAll(_)
            | Event::ReactionRemoveEmoji(_) => {
                // The inbox keeps its copies up to date.
                let inbox_changed = match &event {
                    Event::MessageUpdate(update) => {
                        self.inbox.update(update);
                        false
                    }
                    Event::MessageDelete(deleted) => self.inbox.remove(deleted.id),
                    Event::MessageDeleteBulk(deleted) => deleted.ids.iter().fold(false, |changed, id| self.inbox.remove(*id) | changed),
                    _ => false,
                };
                if inbox_changed {
                    self.save_later(cx);
                    cx.notify();
                }
                // Only the chat shows messages, and it listens to the store.
                self.messages.update(cx, |messages, cx| messages.handle(&event, me, cx));
                return;
            }
            // Only the member list shows these, and it listens for
            // MembersChanged. The bot's own roles decide what it can see.
            Event::MemberAdd(member) if Some(member.user.id) != me => return,
            Event::MemberUpdate(member) if Some(member.user.id) != me => return,
            Event::MemberRemove(member) if Some(member.user.id) != me => return,
            Event::MemberChunk(_) | Event::PresenceUpdate(_) => return,
            Event::GatewayHeartbeat | Event::GatewayHeartbeatAck | Event::GatewayHello(_) => return,
            _ => {}
        }
        cx.notify();
    }

    fn fail(&mut self, error: LoginError, cx: &mut Context<Self>) {
        self.stop(cx);
        self.status = Status::LoggedOut { error: Some(error.to_string().into()) };
        cx.notify();
    }
}

/// The server whose member list `event` changes, if any.
fn members_changed(event: &Event, intents: PrivilegedIntents) -> Option<Id<GuildMarker>> {
    match event {
        Event::GuildCreate(guild) => Some(guild.id()),
        Event::MemberAdd(member) => Some(member.guild_id),
        Event::MemberUpdate(member) => Some(member.guild_id),
        Event::MemberRemove(member) => Some(member.guild_id),
        Event::MemberChunk(chunk) => Some(chunk.guild_id),
        Event::PresenceUpdate(presence) => Some(presence.guild_id),
        Event::RoleCreate(role) => Some(role.guild_id),
        Event::RoleUpdate(role) => Some(role.guild_id),
        Event::RoleDelete(role) => Some(role.guild_id),
        // Without Server Members, the list is everyone who has talked.
        Event::MessageCreate(message) if !intents.members && message.member.is_some() => message.guild_id,
        _ => None,
    }
}

/// Removes the token from the keyring and stops logging in on startup.
/// Gives a future for when it's done; it happens whether or not that's awaited.
/// A thread is quiet when its channel is muted.
fn threads_parent_muted(mutes: &Mutes, thread: bool, parent: Id<ChannelMarker>) -> bool {
    thread && mutes.channel(parent.get())
}

fn forget_account(id: u64) -> impl Future<Output = ()> + Send + 'static {
    let done = session::runtime().spawn_blocking(move || {
        if let Err(error) = accounts::delete_token(id) {
            tracing::warn!(%error, "could not delete the saved token");
        }
        match Accounts::load() {
            Ok(mut accounts) => {
                accounts.remove(id);
                if let Err(error) = accounts.save() {
                    tracing::warn!(%error, "could not save accounts");
                }
            }
            Err(error) => tracing::warn!(%error, "could not load accounts"),
        }
    });
    async move {
        done.await.ok();
    }
}
