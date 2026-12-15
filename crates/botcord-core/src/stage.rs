//! Stage channels: starting and ending a stage, its topic, who is on stage
//! and who is listening, raising a hand, and inviting people up or moving
//! them back to the audience.
//!
//! On a stage, everyone in the audience has a suppressed voice state, and
//! asking to speak sets when they asked.

use std::sync::Arc;

use serde_json::{Value, json};
use twilight_model::{
    channel::StageInstance,
    guild::Permissions,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, UserMarker},
    },
};

use crate::server_settings::{send_empty, send_json};
use crate::session::{Api, ApiFuture, Cache, RawMethod};
use crate::voice::{self, VoiceMember};

/// Longest topic Discord takes.
pub const TOPIC_MAX: usize = 120;

/// The stage going on in a channel, if one is.
pub fn instance(cache: &Cache, guild: Id<GuildMarker>, channel: Id<ChannelMarker>) -> Option<StageInstance> {
    let ids = cache.guild_stage_instances(guild)?;
    ids.iter().filter_map(|id| cache.stage_instance(*id)).find(|stage| stage.channel_id == channel).map(|stage| stage.resource().clone())
}

/// Who is in a stage channel: speakers, then those asking to speak, oldest
/// ask first, then the rest of the audience.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct People {
    pub speakers: Vec<VoiceMember>,
    pub asking: Vec<VoiceMember>,
    pub audience: Vec<VoiceMember>,
}

pub fn people(cache: &Arc<Cache>, guild: Id<GuildMarker>, channel: Id<ChannelMarker>) -> People {
    let mut people = People::default();
    for member in voice::members(cache, guild, channel) {
        match (member.suppressed, member.hand_raised) {
            (false, _) => people.speakers.push(member),
            (true, Some(_)) => people.asking.push(member),
            (true, None) => people.audience.push(member),
        }
    }
    people.asking.sort_by_key(|member| member.hand_raised);
    people
}

/// Whether `viewer` is a stage moderator there: it can start and end the
/// stage, and move people on and off it.
pub fn is_moderator(cache: &Cache, channel: Id<ChannelMarker>, viewer: Id<UserMarker>) -> bool {
    cache
        .permissions()
        .in_channel(viewer, channel)
        .is_ok_and(|permissions| permissions.contains(Permissions::MANAGE_CHANNELS | Permissions::MUTE_MEMBERS | Permissions::MOVE_MEMBERS))
}

/// Whether `viewer` may ask to speak there.
pub fn can_ask(cache: &Cache, channel: Id<ChannelMarker>, viewer: Id<UserMarker>) -> bool {
    cache.permissions().in_channel(viewer, channel).is_ok_and(|permissions| permissions.contains(Permissions::REQUEST_TO_SPEAK))
}

/// Whether `viewer` may ping everyone when the stage starts.
pub fn can_notify(cache: &Cache, channel: Id<ChannelMarker>, viewer: Id<UserMarker>) -> bool {
    cache.permissions().in_channel(viewer, channel).is_ok_and(|permissions| permissions.contains(Permissions::MENTION_EVERYONE))
}

/// What's wrong with a topic, if anything.
pub fn topic_problem(topic: &str) -> Option<String> {
    let topic = topic.trim();
    if topic.is_empty() {
        Some("Give the stage a topic.".into())
    } else if topic.chars().count() > TOPIC_MAX {
        Some(format!("Topics can be at most {TOPIC_MAX} characters."))
    } else {
        None
    }
}

/// Starts a stage, pinging everyone who can see it if `notify`.
pub fn start(api: &Arc<dyn Api>, channel: Id<ChannelMarker>, topic: &str, notify: bool) -> ApiFuture<StageInstance> {
    let body = json!({"channel_id": channel.to_string(), "topic": topic.trim(), "privacy_level": 2, "send_start_notification": notify});
    send_json(api, RawMethod::Post, "stage-instances".into(), Some(body), None)
}

pub fn set_topic(api: &Arc<dyn Api>, channel: Id<ChannelMarker>, topic: &str) -> ApiFuture<StageInstance> {
    send_json(api, RawMethod::Patch, format!("stage-instances/{channel}"), Some(json!({"topic": topic.trim()})), None)
}

pub fn end(api: &Arc<dyn Api>, channel: Id<ChannelMarker>) -> ApiFuture<()> {
    send_empty(api, RawMethod::Delete, format!("stage-instances/{channel}"), None, None)
}

/// The voice state change that puts someone on stage or back in the
/// audience: the bot itself with `None`.
fn speaker_body(channel: Id<ChannelMarker>, own: bool, speaker: bool) -> Value {
    let mut body = json!({"channel_id": channel.to_string(), "suppress": !speaker});
    // Going up or down ends the bot's own ask.
    if own {
        body["request_to_speak_timestamp"] = Value::Null;
    }
    body
}

fn state_path(guild: Id<GuildMarker>, user: Option<Id<UserMarker>>) -> String {
    match user {
        Some(user) => format!("guilds/{guild}/voice-states/{user}"),
        None => format!("guilds/{guild}/voice-states/@me"),
    }
}

/// Puts someone on stage, or moves them to the audience. For someone else,
/// putting them on stage invites them up; they choose whether to accept.
pub fn set_speaker(api: &Arc<dyn Api>, guild: Id<GuildMarker>, channel: Id<ChannelMarker>, user: Option<Id<UserMarker>>, speaker: bool) -> ApiFuture<()> {
    send_empty(api, RawMethod::Patch, state_path(guild, user), Some(speaker_body(channel, user.is_none(), speaker)), None)
}

/// Raises or lowers the bot's hand.
pub fn ask_to_speak(api: &Arc<dyn Api>, guild: Id<GuildMarker>, channel: Id<ChannelMarker>, ask: bool, now: i64) -> ApiFuture<()> {
    let when = if ask { json!(iso(now)) } else { Value::Null };
    send_empty(api, RawMethod::Patch, state_path(guild, None), Some(json!({"channel_id": channel.to_string(), "request_to_speak_timestamp": when})), None)
}

fn iso(seconds: i64) -> String {
    jiff::Timestamp::from_second(seconds).unwrap_or(jiff::Timestamp::UNIX_EPOCH).strftime("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_speaker_changes() {
        assert_eq!(speaker_body(Id::new(5), true, true), json!({"channel_id": "5", "suppress": false, "request_to_speak_timestamp": null}));
        assert_eq!(speaker_body(Id::new(5), false, false), json!({"channel_id": "5", "suppress": true}));
        assert_eq!(state_path(Id::new(1), None), "guilds/1/voice-states/@me");
        assert_eq!(state_path(Id::new(1), Some(Id::new(9))), "guilds/1/voice-states/9");
        assert_eq!(iso(0), "1970-01-01T00:00:00+00:00");
    }

    #[test]
    fn checks_topics() {
        assert!(topic_problem("  ").is_some());
        assert!(topic_problem(&"a".repeat(121)).is_some());
        assert_eq!(topic_problem("Office hours"), None);
    }
}
