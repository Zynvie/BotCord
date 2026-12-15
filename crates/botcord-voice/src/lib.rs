//! Voice calls: the connection to Discord's voice servers, audio played into
//! the call, and who is talking. No UI code.
//!
//! The gateway half of joining lives in `botcord-core`; once Discord has
//! named a voice server, an [`Engine`] connects to it and hands back a
//! [`Connection`] to control the call. [`SongbirdEngine`] talks to Discord;
//! anything else, like a test double, can stand in for it.

mod clip;
mod hotkey;
mod mic;
pub mod playlist;
mod queue;
mod songbird_engine;
mod speaker;
pub mod spotify;
pub mod spotify_account;
mod ready;
mod spotify_desktop;
pub mod spotify_library;
pub mod youtube;

use std::{fmt, path::PathBuf, sync::Arc, time::Duration};

use tokio::sync::mpsc::UnboundedSender;

pub use clip::{Clip, decode as decode_clip};
pub use hotkey::{GlobalKey, Note as HotkeyNote};
pub use mic::{MicFeed, MicSettings, Microphone, SILENCE_DB, input_devices, output_devices};
pub use queue::{Queue, QueuedTrack};
pub use songbird_engine::SongbirdEngine;
pub use speaker::{Playback, Speaker};

/// Where to connect, from Discord's answers to a join.
#[derive(Clone, PartialEq, Eq)]
pub struct ConnectionInfo {
    pub guild: u64,
    pub channel: u64,
    pub user: u64,
    pub session_id: String,
    pub endpoint: String,
    pub token: String,
}

impl fmt::Debug for ConnectionInfo {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("ConnectionInfo")
            .field("guild", &self.guild)
            .field("channel", &self.channel)
            .field("endpoint", &self.endpoint)
            .finish_non_exhaustive()
    }
}

/// Something to play into the call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// An audio or video file on this computer.
    File(PathBuf),
    /// A page or file on the web, fetched with yt-dlp, so YouTube,
    /// SoundCloud and plain links to audio all work.
    Link(String),
}

impl Source {
    /// What to call it until its own title is known.
    pub fn label(&self) -> String {
        match self {
            Self::File(path) => path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned()),
            Self::Link(url) => url.clone(),
        }
    }
}

/// What a track turned out to be once it started.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct TrackInfo {
    pub title: Option<String>,
    pub artist: Option<String>,
    pub duration: Option<Duration>,
    pub thumbnail: Option<String>,
}

/// What happens in a call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VoiceEvent {
    Connected,
    /// The connection dropped and is being made again.
    Reconnecting,
    /// The call ended without being asked to, with why if known.
    Disconnected(Option<String>),
    /// Someone started or stopped talking.
    Speaking { user: u64, speaking: bool },
    /// The track asked for with [`Connection::play`] started playing.
    TrackStarted(TrackInfo),
    /// It played to the end.
    TrackEnded,
    /// It couldn't be played.
    TrackFailed(String),
    /// A seek finished, landing here.
    Seeked(std::time::Duration),
}

/// Connects to voice servers.
pub trait Engine: Send + Sync + 'static {
    /// Starts connecting; how it goes comes in on `events`.
    fn connect(&self, info: ConnectionInfo, events: UnboundedSender<VoiceEvent>) -> Box<dyn Connection>;
}

/// A call in progress. Each method returns at once; results come as events.
pub trait Connection: Send {
    /// Moves to a new voice server, or a new channel on the same server.
    fn reconnect(&mut self, info: ConnectionInfo);
    /// Plays `source` in place of anything playing.
    fn play(&mut self, source: Source);
    fn pause(&mut self);
    fn resume(&mut self);
    /// Stops what's playing, without a [`VoiceEvent::TrackEnded`].
    fn stop(&mut self);
    /// Jumps to `to` in the playing track.
    fn seek(&mut self, to: std::time::Duration);
    /// From 0 to 2, where 1 is as loud as the source.
    fn set_volume(&mut self, volume: f32);
    /// Sends the microphone, whenever it says to, or stops with none.
    fn set_mic(&mut self, mic: Option<MicFeed>);
    /// Keeps the microphone quiet; what's played still goes out.
    fn set_mute(&mut self, mute: bool);
    /// Gets `source` ready to play next, so it starts at once when it does.
    fn prepare(&mut self, _source: &Source) {}
    /// Plays everyone else's voices there, or nowhere with none.
    fn set_playback(&mut self, playback: Option<Playback>);
    /// Hangs up. The connection does nothing after this.
    fn leave(&mut self);
}

/// The engine to use, shared.
pub type SharedEngine = Arc<dyn Engine>;
