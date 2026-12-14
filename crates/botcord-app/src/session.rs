//! The app's view of the connection: which screen to show, the running
//! session, and what the person has selected.

use std::{
    collections::{HashMap, HashSet},
    sync::Arc,
    time::{Duration, Instant},
};

use botcord_core::{
    accounts::{self, Accounts, SavedAccount},
    dms::{self, DmChannel, Dms},
    guilds,
    session::{self, Api, BotUser, Cache, EventReceiver, LoginError, PrivilegedIntents, Session, SessionEvent},
    typing::TYPING_FOR,
    unread::{self, Unreads},
};
use gpui_kit::*;

use crate::messages::MessageStore;
use twilight_model::{
    gateway::event::Event,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, UserMarker},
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

/// Someone joined, left, changed or went on- or offline in a server.
pub struct MembersChanged(pub Id<GuildMarker>);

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
    pub collapsed_categories: HashSet<Id<ChannelMarker>>,
    /// Messages of the channels opened in this session.
    pub messages: Entity<MessageStore>,
    /// The privileged intents the bot has; it works without them, with less.
    pub intents: PrivilegedIntents,
    /// Servers whose full member list was asked for on this connection.
    requested_members: HashSet<Id<GuildMarker>>,
    /// Which channels have something new, kept per bot.
    pub unread: Unreads,
    /// The open channel and the last message read in it before it opened,
    /// for the "NEW" line in the chat.
    pub new_since: Option<(Id<ChannelMarker>, u64)>,
    /// Writes `unread` and `dms` to disk a moment after they last changed.
    save_unread: Option<Task<()>>,
    /// Who's typing in each channel, in the order they started.
    pub typing: HashMap<Id<ChannelMarker>, Vec<Typist>>,
    /// Clears out typing that ran out.
    expire_typing: Option<Task<()>>,
}

pub struct Typist {
    pub user: Id<UserMarker>,
    pub name: String,
    until: Instant,
}

impl EventEmitter<MembersChanged> for SessionModel {}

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
            collapsed_categories: HashSet::new(),
            messages: cx.new(|_| MessageStore::default()),
            intents: PrivilegedIntents::ALL,
            requested_members: HashSet::new(),
            unread: Unreads::default(),
            new_since: None,
            save_unread: None,
            typing: HashMap::new(),
            expire_typing: None,
        };

        if let Some(source) = source {
            let (session, events) = source();
            this.start(session, events, cx);
            return this;
        }

        let saved = Accounts::load()
            .inspect_err(|error| tracing::warn!(%error, "could not load accounts"))
            .ok()
            .and_then(|accounts| accounts.current);
        if let Some(id) = saved {
            this.status = Status::Connecting;
            cx.spawn(async move |this, cx| {
                let token = session::runtime()
                    .spawn_blocking(move || accounts::load_token(id))
                    .await
                    .map_err(|error| error.to_string())
                    .and_then(|result| result.map_err(|error| error.to_string()));
                this.update(cx, |this, cx| match token {
                    Ok(token) => this.connect(token, cx),
                    Err(error) => {
                        tracing::warn!(%error, "could not read the saved token");
                        this.status = Status::LoggedOut { error: None };
                        cx.notify();
                    }
                })
                .ok();
            })
            .detach();
        }

        this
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

        cx.spawn(async move |this, cx| {
            let result = match session::check_token(token.clone()).await {
                Ok(result) => result,
                Err(error) => Err(LoginError::Network(error.to_string())),
            };
            let user = match result {
                Ok(user) => user,
                Err(error) => {
                    this.update(cx, |this, cx| this.fail(error, cx)).ok();
                    return;
                }
            };

            let saved = SavedAccount { id: user.id, name: user.name.clone(), avatar: user.avatar.clone() };
            let save_token = token.clone();
            let stored = session::runtime()
                .spawn_blocking(move || -> Result<(), accounts::AccountsError> {
                    accounts::save_token(saved.id, &save_token)?;
                    let mut accounts = Accounts::load()?;
                    accounts.set_current(saved);
                    accounts.save()
                })
                .await;
            match stored {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::warn!(%error, "logged in, but could not remember the account"),
                Err(error) => tracing::warn!(%error, "logged in, but could not remember the account"),
            }

            this.update(cx, |this, cx| this.connect(token, cx)).ok();
        })
        .detach();
    }

    pub fn log_out(&mut self, cx: &mut Context<Self>) {
        let id = match &self.status {
            Status::Ready(user) => Some(user.id),
            _ => None,
        };
        self.stop(cx);
        self.status = Status::LoggedOut { error: None };
        cx.notify();
        if let Some(id) = id {
            forget_account(id);
        }
    }

    pub fn select_guild(&mut self, guild: Id<GuildMarker>, cx: &mut Context<Self>) {
        self.selected_guild = Some(guild);
        self.home = false;
        self.load_members(guild);
        self.read_open(cx);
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
        if let Some(channel) = self.selected_channels.get(&guild) {
            return Some(*channel);
        }
        let (Status::Ready(user), Some(cache)) = (&self.status, self.cache()) else {
            return None;
        };
        guilds::sidebar(cache, guild, Id::new(user.id))
            .into_iter()
            .flat_map(|group| group.channels)
            .find(|channel| channel.can_open())
            .map(|channel| channel.id)
    }

    /// Shows DMs, with the last one opened.
    pub fn open_home(&mut self, cx: &mut Context<Self>) {
        self.home = true;
        if self.selected_dm.is_none() {
            self.selected_dm = self.dms.list().first().map(|dm| Id::new(dm.channel));
        }
        self.read_open(cx);
        cx.notify();
    }

    pub fn open_dm(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        self.home = true;
        self.selected_dm = Some(channel);
        self.read_open(cx);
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
                        let cached = this.cache().and_then(|cache| cache.user(user).map(|user| (user.name.clone(), user.global_name.clone(), user.avatar, user.bot)));
                        let (username, global, avatar, bot) = cached.unwrap_or_else(|| (user.to_string(), None, None, false));
                        DmChannel { channel: channel.id.get(), user: user.get(), name: global.unwrap_or_else(|| username.clone()), username, avatar: avatar.map(|hash| hash.to_string()), bot, last_message: 0 }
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
            .filter(|dm| self.unread.is_unread(dm.channel))
            .map(|dm| (dm, self.unread.mentions(dm.channel)))
            .collect()
    }

    pub fn select_channel(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        if let Some(guild) = self.selected_guild {
            self.selected_channels.insert(guild, channel);
            self.read_open(cx);
            cx.notify();
        }
    }

    /// Marks the open channel read. What was new in it keeps its "NEW" line
    /// until another channel opens.
    fn read_open(&mut self, cx: &mut Context<Self>) {
        let Some(channel) = self.selected_channel() else { return };
        if self.new_since.is_some_and(|(open, _)| open != channel) {
            self.new_since = None;
        }
        if let Some(before) = self.unread.mark_read(channel.get()) {
            self.new_since = Some((channel, before));
            self.save_later(cx);
        }
    }

    /// Writes what was read, and the DM list, after a moment's quiet.
    fn save_later(&mut self, cx: &mut Context<Self>) {
        self.save_unread = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let Ok((read, dms)) = this.update(cx, |this, _| (this.unread.snapshot(), this.dms.snapshot())) else { return };
            let saved = session::runtime().spawn_blocking(move || unread::save(read).and_then(|()| dms::save(dms))).await;
            match saved {
                Ok(Ok(())) => {}
                Ok(Err(error)) => tracing::warn!(%error, "could not save read states and DMs"),
                Err(error) => tracing::warn!(%error, "could not save read states and DMs"),
            }
        }));
    }

    /// Whether a server has channels with something new, and how many times
    /// the bot was mentioned in them.
    pub fn guild_unread(&self, guild: Id<GuildMarker>) -> (bool, u32) {
        let (Some(viewer), Some(cache)) = (self.viewer(), self.cache()) else { return (false, 0) };
        guilds::sidebar(cache, guild, viewer).into_iter().flat_map(|group| group.channels).fold((false, 0), |(unread, mentions), channel| {
            (unread || self.unread.is_unread(channel.id.get()), mentions + self.unread.mentions(channel.id.get()))
        })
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

    fn connect(&mut self, token: String, cx: &mut Context<Self>) {
        let (session, events) = Session::connect(token);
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
            SessionEvent::Failed(error) => {
                if error == LoginError::InvalidToken
                    && let Ok(Some(id)) = Accounts::load().map(|accounts| accounts.current)
                {
                    forget_account(id);
                }
                self.fail(error, cx);
            }
        }
    }

    fn handle_gateway(&mut self, event: Event, cx: &mut Context<Self>) {
        if let Some(guild) = members_changed(&event, self.intents) {
            cx.emit(MembersChanged(guild));
        }
        let me = match &self.status {
            Status::Ready(user) => Some(Id::new(user.id)),
            _ => None,
        };
        match &event {
            Event::Ready(ready) => {
                // A new connection: whatever was asked for before is gone.
                self.requested_members.clear();
                self.guild_order = ready.guilds.iter().map(|guild| guild.id).collect();
                if self.viewer() != Some(ready.user.id) {
                    self.unread = Unreads::load(ready.user.id.get());
                    self.dms = Dms::load(ready.user.id.get());
                    self.selected_dm = None;
                    self.home = false;
                    self.new_since = None;
                }
                self.status = Status::Ready(BotUser::from(&ready.user));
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
                let open = self.selected_channel() == Some(message.channel_id);
                let mut listed = false;
                let dm = message.guild_id.is_none();
                if dm {
                    let other = (Some(message.author.id) != me).then_some(&message.author);
                    listed = self.dms.arrived(message.channel_id.get(), message.id.get(), other);
                }
                // Every message in a DM pings, as in Discord.
                let mentions = dm || me.zip(self.cache()).is_some_and(|(me, cache)| guilds::mentions(cache, message, me));
                let changed = listed | self.unread.arrived(message.channel_id.get(), message.id.get(), message.author.id.get(), mentions, open);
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
            | Event::ReactionAdd(_)
            | Event::ReactionRemove(_)
            | Event::ReactionRemoveAll(_)
            | Event::ReactionRemoveEmoji(_) => {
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
fn forget_account(id: u64) {
    session::runtime().spawn_blocking(move || {
        if let Err(error) = accounts::delete_token(id) {
            tracing::warn!(%error, "could not delete the saved token");
        }
        match Accounts::load() {
            Ok(mut accounts) => {
                accounts.current = None;
                if let Err(error) = accounts.save() {
                    tracing::warn!(%error, "could not save accounts");
                }
            }
            Err(error) => tracing::warn!(%error, "could not load accounts"),
        }
    });
}
