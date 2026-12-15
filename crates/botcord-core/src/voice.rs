//! Joining voice channels: the gateway half of the handshake, and who is in
//! which voice channel.
//!
//! To join, the bot sends a voice state update on its gateway connection.
//! Discord answers with a voice state update carrying the bot's voice session
//! ID and a voice server update with the server to connect to. Once both
//! are in, [`Handshake`] gives the [`VoiceServer`] the audio side connects to.

use std::sync::Arc;

use twilight_model::{
    gateway::event::Event,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, UserMarker},
    },
    voice::VoiceState,
};

use crate::session::Cache;

/// Everything needed to open the voice connection itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceServer {
    pub guild: Id<GuildMarker>,
    pub channel: Id<ChannelMarker>,
    pub user: Id<UserMarker>,
    pub session_id: String,
    /// The voice server's host, without a scheme.
    pub endpoint: String,
    pub token: String,
}

/// Collects Discord's answers to a join.
#[derive(Debug, Clone)]
pub struct Handshake {
    pub guild: Id<GuildMarker>,
    pub channel: Id<ChannelMarker>,
    user: Id<UserMarker>,
    session_id: Option<String>,
    server: Option<(String, String)>,
}

/// What an event meant for a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HandshakeStep {
    /// Nothing for this call.
    Nothing,
    /// Both answers are in: connect, or reconnect to a new server.
    Ready(VoiceServer),
    /// The bot was moved to another channel.
    Moved(Id<ChannelMarker>),
    /// The bot left the channel or was disconnected from it.
    Ended,
}

impl Handshake {
    pub fn new(guild: Id<GuildMarker>, channel: Id<ChannelMarker>, user: Id<UserMarker>) -> Self {
        Self { guild, channel, user, session_id: None, server: None }
    }

    /// Takes in a gateway event.
    pub fn update(&mut self, event: &Event) -> HandshakeStep {
        match event {
            Event::VoiceStateUpdate(update) if update.user_id == self.user && update.guild_id == Some(self.guild) => {
                let Some(channel) = update.channel_id else { return HandshakeStep::Ended };
                let moved = channel != self.channel;
                self.channel = channel;
                let new_session = self.session_id.as_deref() != Some(update.session_id.as_str());
                self.session_id = Some(update.session_id.clone());
                if new_session && let Some(server) = self.ready() {
                    return HandshakeStep::Ready(server);
                }
                if moved { HandshakeStep::Moved(channel) } else { HandshakeStep::Nothing }
            }
            Event::VoiceServerUpdate(update) if update.guild_id == self.guild => {
                // No endpoint means the server went away; another update follows.
                let Some(endpoint) = &update.endpoint else {
                    self.server = None;
                    return HandshakeStep::Nothing;
                };
                let endpoint = endpoint.trim_start_matches("wss://").trim_end_matches('/').to_owned();
                self.server = Some((endpoint, update.token.clone()));
                self.ready().map_or(HandshakeStep::Nothing, HandshakeStep::Ready)
            }
            Event::GuildDelete(guild) if guild.id == self.guild => HandshakeStep::Ended,
            _ => HandshakeStep::Nothing,
        }
    }

    fn ready(&self) -> Option<VoiceServer> {
        let (endpoint, token) = self.server.clone()?;
        Some(VoiceServer { guild: self.guild, channel: self.channel, user: self.user, session_id: self.session_id.clone()?, endpoint, token })
    }
}

/// Someone in a voice channel, for the sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VoiceMember {
    pub user: Id<UserMarker>,
    pub name: String,
    pub avatar: String,
    /// Muted by themselves or by a moderator.
    pub muted: bool,
    pub deafened: bool,
    /// Muted or deafened by a moderator rather than by themselves.
    pub server_muted: bool,
    pub server_deafened: bool,
    pub streaming: bool,
    pub video: bool,
    /// In a stage channel: in the audience, not on stage.
    pub suppressed: bool,
    /// In a stage channel: when they asked to speak, in Unix seconds.
    pub hand_raised: Option<i64>,
}

/// Who is in a voice channel, in Discord's order: by name.
pub fn members(cache: &Arc<Cache>, guild: Id<GuildMarker>, channel: Id<ChannelMarker>) -> Vec<VoiceMember> {
    let Some(states) = cache.voice_channel_states(channel) else { return Vec::new() };
    let mut members: Vec<VoiceMember> = states.map(|state| member(cache, guild, &state)).collect();
    members.sort_by_cached_key(|member| (member.name.to_lowercase(), member.user));
    members
}

fn member(cache: &Arc<Cache>, guild: Id<GuildMarker>, state: &twilight_cache_inmemory::model::CachedVoiceState) -> VoiceMember {
    let user = state.user_id();
    let cached_user = cache.user(user);
    let nick = cache.member(guild, user).and_then(|member| member.nick().map(str::to_owned));
    let name = nick
        .or_else(|| cached_user.as_ref().and_then(|user| user.global_name.clone()))
        .or_else(|| cached_user.as_ref().map(|user| user.name.clone()))
        .unwrap_or_else(|| user.to_string());
    let avatar = crate::messages::avatar_url(user, cached_user.as_ref().and_then(|user| user.avatar), 48);
    VoiceMember {
        user,
        name,
        avatar,
        muted: state.self_mute() || state.mute(),
        deafened: state.self_deaf() || state.deaf(),
        server_muted: state.mute(),
        server_deafened: state.deaf(),
        streaming: state.self_stream(),
        video: state.self_video(),
        suppressed: state.suppress(),
        hand_raised: state.request_to_speak_timestamp().map(|time| time.as_secs()),
    }
}

/// The voice channel someone is in, in a server.
pub fn channel_of(cache: &Arc<Cache>, guild: Id<GuildMarker>, user: Id<UserMarker>) -> Option<Id<ChannelMarker>> {
    cache.voice_state(user, guild).map(|state| state.channel_id())
}

/// A voice state for tests and the mock.
pub fn state(guild: Id<GuildMarker>, channel: Option<Id<ChannelMarker>>, user: Id<UserMarker>, session_id: &str) -> VoiceState {
    VoiceState {
        channel_id: channel,
        deaf: false,
        guild_id: Some(guild),
        member: None,
        mute: false,
        self_deaf: false,
        self_mute: false,
        self_stream: false,
        self_video: false,
        session_id: session_id.to_owned(),
        suppress: false,
        user_id: user,
        request_to_speak_timestamp: None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use twilight_model::gateway::payload::incoming::{VoiceServerUpdate, VoiceStateUpdate};

    fn server(endpoint: Option<&str>) -> Event {
        Event::VoiceServerUpdate(VoiceServerUpdate { endpoint: endpoint.map(str::to_owned), guild_id: Id::new(1), token: "t".into() })
    }

    fn voice(channel: Option<u64>, user: u64, session: &str) -> Event {
        Event::VoiceStateUpdate(Box::new(VoiceStateUpdate(state(Id::new(1), channel.map(Id::new), Id::new(user), session))))
    }

    #[test]
    fn ready_once_both_answers_are_in() {
        let mut handshake = Handshake::new(Id::new(1), Id::new(5), Id::new(9));
        assert_eq!(handshake.update(&voice(Some(5), 8, "other")), HandshakeStep::Nothing);
        assert_eq!(handshake.update(&voice(Some(5), 9, "s")), HandshakeStep::Nothing);
        let HandshakeStep::Ready(ready) = handshake.update(&server(Some("wss://eu.discord.media/"))) else { panic!() };
        assert_eq!((ready.endpoint.as_str(), ready.session_id.as_str(), ready.token.as_str()), ("eu.discord.media", "s", "t"));
        // Either order works.
        let mut handshake = Handshake::new(Id::new(1), Id::new(5), Id::new(9));
        assert_eq!(handshake.update(&server(Some("a"))), HandshakeStep::Nothing);
        assert!(matches!(handshake.update(&voice(Some(5), 9, "s")), HandshakeStep::Ready(_)));
    }

    #[test]
    fn moves_and_leaves() {
        let mut handshake = Handshake::new(Id::new(1), Id::new(5), Id::new(9));
        handshake.update(&voice(Some(5), 9, "s"));
        handshake.update(&server(Some("a")));
        assert_eq!(handshake.update(&voice(Some(6), 9, "s")), HandshakeStep::Moved(Id::new(6)));
        assert_eq!(handshake.update(&server(None)), HandshakeStep::Nothing);
        let HandshakeStep::Ready(ready) = handshake.update(&server(Some("b"))) else { panic!() };
        assert_eq!(ready.channel, Id::new(6));
        assert_eq!(handshake.update(&voice(None, 9, "s")), HandshakeStep::Ended);
    }
}

#[cfg(test)]
mod cache_tests {
    use super::*;
    use twilight_model::gateway::payload::incoming::VoiceStateUpdate;

    #[test]
    fn joining_keeps_the_others() {
        let cache = crate::session::new_cache();
        let guild = serde_json::json!({"id": "1", "name": "g", "icon": null, "owner_id": "2", "afk_timeout": 300, "verification_level": 0, "default_message_notifications": 0,
            "explicit_content_filter": 0, "roles": [], "emojis": [], "features": [], "mfa_level": 0, "system_channel_flags": 0, "premium_tier": 0, "nsfw_level": 0, "preferred_locale": "en-US",
            "channels": [{"id": "5", "type": 2, "name": "v", "position": 0, "permission_overwrites": []}], "members": [], "presences": [], "threads": [], "stage_instances": [], "stickers": [], "guild_scheduled_events": [],
            "voice_states": [{"channel_id": "5", "user_id": "7", "session_id": "a", "deaf": false, "mute": false, "self_deaf": false, "self_mute": false, "self_video": false, "suppress": false, "request_to_speak_timestamp": null},
                {"channel_id": "5", "user_id": "8", "session_id": "b", "deaf": false, "mute": false, "self_deaf": false, "self_mute": false, "self_video": false, "suppress": false, "request_to_speak_timestamp": null}],
            "member_count": 1, "large": false, "joined_at": "2020-01-01T00:00:00.000000+00:00", "unavailable": false, "nsfw": false, "premium_progress_bar_enabled": false});
        let line = serde_json::json!({"op": 0, "s": 1, "t": "GUILD_CREATE", "d": guild}).to_string();
        let event = crate::session::parse_event(line).unwrap().unwrap();
        crate::session::update_cache(&cache, &event);
        assert_eq!(members(&cache, Id::new(1), Id::new(5)).len(), 2);
        cache.update(&VoiceStateUpdate(state(Id::new(1), Some(Id::new(5)), Id::new(9), "s")));
        assert_eq!(members(&cache, Id::new(1), Id::new(5)).len(), 3);
    }
}
