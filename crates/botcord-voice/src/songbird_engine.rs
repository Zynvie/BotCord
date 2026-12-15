//! Calls through songbird, which speaks Discord's voice protocol, its
//! end-to-end encryption included.

use std::{
    collections::{HashMap, HashSet},
    num::NonZeroU64,
    sync::{
        Arc, Mutex as StdMutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
};

use async_trait::async_trait;
use songbird::{
    Config, CoreEvent, Driver, Event, EventContext, EventHandler, TrackEvent,
    driver::{DecodeConfig, DecodeMode},
    id::{ChannelId, GuildId, UserId},
    input::{File, Input, RawAdapter, YoutubeDl},
    tracks::{PlayMode, TrackHandle},
};
use tokio::{runtime::Handle, sync::{Mutex, mpsc::UnboundedSender}};

use crate::{spotify_account::SpotifyPlay, Connection, ConnectionInfo, Engine, MicFeed, Playback, Source, TrackInfo, VoiceEvent};

/// How many 20ms ticks of silence before someone stops showing as talking,
/// so a lost packet or a short breath doesn't make the ring flicker.
const QUIET_TICKS: u32 = 10;

pub struct SongbirdEngine {
    runtime: Handle,
    http: reqwest::Client,
}

impl SongbirdEngine {
    /// Runs calls on `runtime`.
    pub fn new(runtime: Handle) -> Self {
        Self { runtime, http: reqwest::Client::new() }
    }
}

impl Engine for SongbirdEngine {
    fn connect(&self, info: ConnectionInfo, events: UnboundedSender<VoiceEvent>) -> Box<dyn Connection> {
        let driver = {
            let _runtime = self.runtime.enter();
            let config = Config::default().decode_mode(DecodeMode::Decode(DecodeConfig::default()));
            Driver::new(config)
        };
        let driver = Arc::new(Mutex::new(driver));
        let connection = SongbirdConnection {
            runtime: self.runtime.clone(),
            http: self.http.clone(),
            driver,
            events,
            track: Arc::default(),
            spotify: Arc::default(),
            generation: Arc::default(),
            volume: 1.0,
            mic: None,
            muted: Arc::default(),
            playback: Arc::default(),
        };
        connection.start(info);
        Box::new(connection)
    }
}

/// The microphone's track, once made, and what stops its gate following it.
type MicTrack = (Arc<StdMutex<Option<TrackHandle>>>, Arc<AtomicBool>);

struct SongbirdConnection {
    runtime: Handle,
    http: reqwest::Client,
    driver: Arc<Mutex<Driver>>,
    events: UnboundedSender<VoiceEvent>,
    track: Arc<StdMutex<Option<TrackHandle>>>,
    /// The Spotify song playing, when it's one.
    spotify: Arc<StdMutex<Option<SpotifyPlay>>>,
    /// Counts plays and stops, so a stopped track's events are dropped.
    generation: Arc<AtomicU64>,
    volume: f32,
    mic: Option<MicTrack>,
    muted: Arc<AtomicBool>,
    playback: Arc<StdMutex<Option<Playback>>>,
}

impl SongbirdConnection {
    fn start(&self, info: ConnectionInfo) {
        let (driver, events, playback) = (self.driver.clone(), self.events.clone(), self.playback.clone());
        self.runtime.spawn(async move {
            let mut driver = driver.lock().await;
            let speakers = Arc::new(StdMutex::new(Speakers::default()));
            driver.remove_all_global_events();
            for event in [CoreEvent::DriverConnect, CoreEvent::DriverReconnect, CoreEvent::DriverDisconnect, CoreEvent::SpeakingStateUpdate, CoreEvent::VoiceTick, CoreEvent::ClientDisconnect] {
                driver.add_global_event(Event::Core(event), Handler { events: events.clone(), speakers: speakers.clone(), playback: playback.clone() });
            }
            let Some(info) = to_songbird(&info) else {
                let _ = events.send(VoiceEvent::Disconnected(Some("Discord sent a voice server BotCord can't use.".into())));
                return;
            };
            if let Err(error) = driver.connect(info).await {
                tracing::warn!(%error, "could not connect to voice");
            }
        });
    }
}

impl Connection for SongbirdConnection {
    fn reconnect(&mut self, info: ConnectionInfo) {
        self.start(info);
    }

    fn play(&mut self, source: Source) {
        let generation = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        if let Some(old) = self.track.lock().unwrap().take() {
            let _ = old.stop();
        }
        self.spotify.lock().unwrap().take();
        let (driver, events, track, current, http, volume, spotify_play) = (self.driver.clone(), self.events.clone(), self.track.clone(), self.generation.clone(), self.http.clone(), self.volume, self.spotify.clone());
        self.runtime.spawn(async move {
            // With a Spotify account connected, Spotify plays its own songs.
            if let Source::Link(url) = &source
                && crate::spotify::is_spotify(url)
                && crate::spotify_account::connected()
                && !crate::spotify_account::refused()
            {
                let started = crate::spotify_account::play(url).await;
                if current.load(Ordering::SeqCst) != generation {
                    return;
                }
                let started = match started {
                    Ok(started) => Some(started),
                    // Spotify won't let this account play it, so it's found on YouTube below.
                    Err(message) if message == crate::spotify_account::REFUSED => None,
                    Err(message) => {
                        let _ = events.send(VoiceEvent::TrackFailed(message));
                        return;
                    }
                };
                if let Some((play, info)) = started {
                let input: Input = RawAdapter::new(play.reader(), SpotifyPlay::SAMPLE_RATE, SpotifyPlay::CHANNELS).into();
                let handle = driver.lock().await.play_input(input);
                let _ = handle.set_volume(volume);
                for (event, kind) in [(TrackEvent::Playable, TrackKind::Started(info.clone())), (TrackEvent::End, TrackKind::Ended), (TrackEvent::Error, TrackKind::Failed)] {
                    let _ = handle.add_event(Event::Track(event), TrackHandler { events: events.clone(), generation, current: current.clone(), kind });
                }
                *track.lock().unwrap() = Some(handle);
                *spotify_play.lock().unwrap() = Some(play);
                // Stopped while it was being put in place.
                if current.load(Ordering::SeqCst) != generation {
                    spotify_play.lock().unwrap().take();
                }
                return;
                }
            }
            // Without one, or when Spotify refuses, its songs play from YouTube.
            let spotify = match &source {
                Source::Link(url) if crate::spotify::is_spotify(url) => match async { let song = crate::spotify::look_up(&http, url).await?; let video = crate::spotify::find_on_youtube(&song).await?; Ok::<_, String>((song, video)) }.await {
                    Ok(found) => Some(found),
                    Err(message) => {
                        if current.load(Ordering::SeqCst) == generation {
                            let _ = events.send(VoiceEvent::TrackFailed(message));
                        }
                        return;
                    }
                },
                _ => None,
            };
            let mut input: Input = match (&source, &spotify) {
                (_, Some((_, video))) => YoutubeDl::new(http, video.clone()).into(),
                (Source::File(path), _) => File::new(path.clone()).into(),
                (Source::Link(url), _) => YoutubeDl::new(http, url.clone()).into(),
            };
            // For links this runs yt-dlp, which says what it is or why not.
            let info = match input.aux_metadata().await {
                Ok(meta) => match &spotify {
                    // Spotify's names, with the length of what really plays.
                    Some((song, _)) => TrackInfo { duration: meta.duration.or(song.info.duration), ..song.info.clone() },
                    None => TrackInfo { title: meta.title.or(meta.track), artist: meta.artist.or(meta.channel), duration: meta.duration, thumbnail: meta.thumbnail },
                },
                Err(error) => {
                    if let Source::Link(_) = source {
                        let error = error.to_string();
                        let message = if error.contains("No such file") || error.contains("not found") { "yt-dlp isn't installed, so links can't play.".to_owned() } else { format!("Couldn't play that link: {error}") };
                        if current.load(Ordering::SeqCst) == generation {
                            let _ = events.send(VoiceEvent::TrackFailed(message));
                        }
                        return;
                    }
                    TrackInfo::default()
                }
            };
            if current.load(Ordering::SeqCst) != generation {
                return;
            }
            let handle = driver.lock().await.play_input(input);
            let _ = handle.set_volume(volume);
            for (event, kind) in [(TrackEvent::Playable, TrackKind::Started(info.clone())), (TrackEvent::End, TrackKind::Ended), (TrackEvent::Error, TrackKind::Failed)] {
                let _ = handle.add_event(Event::Track(event), TrackHandler { events: events.clone(), generation, current: current.clone(), kind });
            }
            *track.lock().unwrap() = Some(handle);
        });
    }

    fn pause(&mut self) {
        if let Some(play) = &*self.spotify.lock().unwrap() {
            play.pause();
        }
        if let Some(track) = &*self.track.lock().unwrap() {
            let _ = track.pause();
        }
    }

    fn resume(&mut self) {
        if let Some(play) = &*self.spotify.lock().unwrap() {
            play.resume();
        }
        if let Some(track) = &*self.track.lock().unwrap() {
            let _ = track.play();
        }
    }

    fn stop(&mut self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
        if let Some(track) = self.track.lock().unwrap().take() {
            let _ = track.stop();
        }
        self.spotify.lock().unwrap().take();
    }

    fn seek(&mut self, to: std::time::Duration) {
        // Spotify's songs seek in Spotify; the call just plays on.
        if let Some(play) = &*self.spotify.lock().unwrap() {
            play.seek(to);
            let _ = self.events.send(VoiceEvent::Seeked(to));
            return;
        }
        let Some(track) = self.track.lock().unwrap().clone() else { return };
        let (events, generation, current) = (self.events.clone(), self.generation.load(Ordering::SeqCst), self.generation.clone());
        self.runtime.spawn(async move {
            match track.seek_async(to).await {
                Ok(at) if current.load(Ordering::SeqCst) == generation => {
                    let _ = events.send(VoiceEvent::Seeked(at));
                }
                Ok(_) => {}
                Err(error) => tracing::debug!(%error, "could not seek"),
            }
        });
    }

    fn set_volume(&mut self, volume: f32) {
        self.volume = volume.clamp(0., 2.);
        if let Some(track) = &*self.track.lock().unwrap() {
            let _ = track.set_volume(self.volume);
        }
    }

    fn set_mic(&mut self, mic: Option<MicFeed>) {
        if let Some((track, done)) = self.mic.take() {
            done.store(true, Ordering::Relaxed);
            if let Some(track) = track.lock().unwrap().take() {
                let _ = track.stop();
            }
        }
        let Some(feed) = mic else { return };
        let (track, done) = (Arc::new(StdMutex::new(None)), Arc::new(AtomicBool::new(false)));
        self.mic = Some((track.clone(), done.clone()));
        let (driver, muted) = (self.driver.clone(), self.muted.clone());
        self.runtime.spawn(async move {
            let input: Input = RawAdapter::new(feed.reader(), feed.sample_rate(), feed.channels()).into();
            let handle = driver.lock().await.play_input(input);
            let _ = handle.pause();
            *track.lock().unwrap() = Some(handle.clone());
            // Follows the gate: paused, nothing goes out, not even silence,
            // so others don't see the bot talking.
            let mut sending = false;
            let mut tick = tokio::time::interval(std::time::Duration::from_millis(10));
            while !done.load(Ordering::Relaxed) && !feed.is_closed() {
                tick.tick().await;
                let send = feed.transmitting() && !muted.load(Ordering::Relaxed);
                if send != sending {
                    sending = send;
                    let _ = if send { handle.play() } else { handle.pause() };
                }
            }
        });
    }

    fn set_mute(&mut self, mute: bool) {
        self.muted.store(mute, Ordering::Relaxed);
    }

    fn set_playback(&mut self, playback: Option<Playback>) {
        *self.playback.lock().unwrap() = playback;
    }

    fn leave(&mut self) {
        self.stop();
        self.set_mic(None);
        let driver = self.driver.clone();
        self.runtime.spawn(async move {
            let mut driver = driver.lock().await;
            driver.remove_all_global_events();
            driver.leave();
        });
    }
}

impl Drop for SongbirdConnection {
    fn drop(&mut self) {
        self.leave();
    }
}

fn to_songbird(info: &ConnectionInfo) -> Option<songbird::ConnectionInfo> {
    Some(songbird::ConnectionInfo {
        channel_id: ChannelId(NonZeroU64::new(info.channel)?),
        endpoint: info.endpoint.clone(),
        guild_id: GuildId(NonZeroU64::new(info.guild)?),
        session_id: info.session_id.clone(),
        token: info.token.clone(),
        user_id: UserId(NonZeroU64::new(info.user)?),
    })
}

/// Who is talking, from who sends audio.
#[derive(Default)]
pub(crate) struct Speakers {
    /// Each audio stream's sender, as Discord says.
    users: HashMap<u32, u64>,
    /// Those talking, with how many ticks they've been quiet.
    talking: HashMap<u64, u32>,
}

impl Speakers {
    pub(crate) fn user(&self, ssrc: u32) -> Option<u64> {
        self.users.get(&ssrc).copied()
    }

    pub(crate) fn learn(&mut self, ssrc: u32, user: u64) {
        self.users.insert(ssrc, user);
    }

    /// Someone left: they stop talking.
    pub(crate) fn forget(&mut self, user: u64) -> bool {
        self.users.retain(|_, known| *known != user);
        self.talking.remove(&user).is_some()
    }

    /// One 20ms tick of who sent audio; returns who started or stopped.
    pub(crate) fn tick(&mut self, sending: impl IntoIterator<Item = u32>) -> Vec<(u64, bool)> {
        let heard: HashSet<u64> = sending.into_iter().filter_map(|ssrc| self.users.get(&ssrc).copied()).collect();
        let mut changes = Vec::new();
        for &user in &heard {
            if self.talking.insert(user, 0).is_none() {
                changes.push((user, true));
            }
        }
        self.talking.retain(|user, quiet| {
            if heard.contains(user) {
                return true;
            }
            *quiet += 1;
            if *quiet > QUIET_TICKS {
                changes.push((*user, false));
                return false;
            }
            true
        });
        changes
    }
}

struct Handler {
    events: UnboundedSender<VoiceEvent>,
    speakers: Arc<StdMutex<Speakers>>,
    playback: Arc<StdMutex<Option<Playback>>>,
}

#[async_trait]
impl EventHandler for Handler {
    async fn act(&self, context: &EventContext<'_>) -> Option<Event> {
        match context {
            EventContext::DriverConnect(_) => drop(self.events.send(VoiceEvent::Connected)),
            EventContext::DriverReconnect(_) => drop(self.events.send(VoiceEvent::Connected)),
            EventContext::DriverDisconnect(data) => {
                // Asked for: leaving, or moving to a new server.
                if let Some(reason) = data.reason {
                    let _ = self.events.send(VoiceEvent::Disconnected(Some(format!("{reason:?}"))));
                }
            }
            EventContext::SpeakingStateUpdate(speaking) => {
                if let Some(user) = speaking.user_id {
                    self.speakers.lock().unwrap().learn(speaking.ssrc, user.0);
                }
            }
            EventContext::VoiceTick(tick) => {
                let speakers = self.speakers.lock().unwrap();
                if let Some(playback) = self.playback.lock().unwrap().as_ref() {
                    playback.push(tick.speaking.iter().filter_map(|(ssrc, data)| Some((speakers.user(*ssrc)?, data.decoded_voice.as_deref()?))));
                }
                drop(speakers);
                let changes = self.speakers.lock().unwrap().tick(tick.speaking.keys().copied());
                for (user, speaking) in changes {
                    let _ = self.events.send(VoiceEvent::Speaking { user, speaking });
                }
            }
            EventContext::ClientDisconnect(left) if self.speakers.lock().unwrap().forget(left.user_id.0) => {
                let _ = self.events.send(VoiceEvent::Speaking { user: left.user_id.0, speaking: false });
            }
            _ => {}
        }
        None
    }
}

#[derive(Clone)]
enum TrackKind {
    Started(TrackInfo),
    Ended,
    Failed,
}

struct TrackHandler {
    events: UnboundedSender<VoiceEvent>,
    generation: u64,
    current: Arc<AtomicU64>,
    kind: TrackKind,
}

#[async_trait]
impl EventHandler for TrackHandler {
    async fn act(&self, context: &EventContext<'_>) -> Option<Event> {
        if self.current.load(Ordering::SeqCst) != self.generation {
            return None;
        }
        let event = match &self.kind {
            TrackKind::Started(info) => VoiceEvent::TrackStarted(info.clone()),
            TrackKind::Ended => VoiceEvent::TrackEnded,
            TrackKind::Failed => {
                let why = match context {
                    EventContext::Track(tracks) => tracks.first().and_then(|(state, _)| match &state.playing {
                        PlayMode::Errored(error) => Some(error.to_string()),
                        _ => None,
                    }),
                    _ => None,
                };
                VoiceEvent::TrackFailed(why.map_or_else(|| "It couldn't be played.".to_owned(), |why| format!("It couldn't be played: {why}")))
            }
        };
        let _ = self.events.send(event);
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn talking_starts_at_once_and_ends_after_a_pause() {
        let mut speakers = Speakers::default();
        speakers.learn(1, 100);
        speakers.learn(2, 200);
        assert_eq!(speakers.tick([1, 3]), vec![(100, true)]);
        assert!(speakers.tick([1]).is_empty());
        for _ in 0..QUIET_TICKS {
            assert!(speakers.tick([]).is_empty());
        }
        assert_eq!(speakers.tick([]), vec![(100, false)]);
        assert_eq!(speakers.tick([2]), vec![(200, true)]);
        assert!(speakers.forget(200));
        assert!(speakers.tick([2]).is_empty());
    }
}
