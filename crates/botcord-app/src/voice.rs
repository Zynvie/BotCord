//! The audio side of calls: connecting to the voice server Discord gave,
//! what the bot plays, and who is talking.

use std::{collections::{HashMap, HashSet}, path::PathBuf, sync::Arc, time::{Duration, Instant}};

use botcord_core::session;
use botcord_voice::{Connection, ConnectionInfo, GlobalKey, HotkeyNote, MicSettings, Microphone, Clip, Queue, SharedEngine, Source, SongbirdEngine, Speaker, VoiceEvent};
use gpui_kit::*;
use twilight_model::id::{Id, marker::UserMarker};

use crate::{session::{CallEvent, SessionModel}, settings::AppSettings};

/// The call's audio, for anywhere in the app that shows it.
pub struct AppVoice(pub Entity<VoiceModel>);

impl Global for AppVoice {}

/// What connects to voice servers; set before the window opens.
pub struct VoiceEngine(pub SharedEngine);

impl Global for VoiceEngine {}

impl VoiceEngine {
    pub fn songbird() -> Self {
        Self(Arc::new(SongbirdEngine::new(session::runtime().handle().clone())))
    }
}

pub struct VoiceModel {
    connection: Option<Box<dyn Connection>>,
    /// The bot, in this call.
    me: Option<Id<UserMarker>>,
    /// Connected to the voice server, so audio can go both ways.
    pub connected: bool,
    /// Who else is talking right now.
    speaking: HashSet<Id<UserMarker>>,
    pub queue: Queue,
    /// Playlists being read before their songs are queued.
    pub opening_lists: usize,
    /// From 0 to 2, where 1 is as loud as the source.
    pub volume: f32,
    /// Why the last track or connection failed, until the next one works.
    pub error: Option<SharedString>,
    /// Logging in to Spotify in the browser.
    pub spotify_connecting: bool,
    /// Why connecting Spotify failed.
    pub spotify_error: Option<SharedString>,
    muted: bool,
    events: Option<Task<()>>,
    ticker: Option<Task<()>>,
    mic: Option<Microphone>,
    /// The device `mic` was opened with, or is opening with.
    mic_device: Option<Option<String>>,
    opening_mic: Option<Task<()>>,
    /// Why the microphone can't be used.
    pub mic_error: Option<SharedString>,
    /// The Voice & Audio settings are showing the input level.
    testing: bool,
    mic_poll: Option<Task<()>>,
    transmitting: bool,
    /// Where everyone else's voices play, while in a call.
    speaker: Option<Speaker>,
    /// The device `speaker` was opened with, or is opening with.
    speaker_device: Option<Option<String>>,
    opening_speaker: Option<Task<()>>,
    /// Why the speakers can't be used.
    pub speaker_error: Option<SharedString>,
    deafened: bool,
    /// Watches the push-to-talk key outside BotCord, by its name.
    hotkey: Option<(String, GlobalKey, Task<()>)>,
    /// Why the push-to-talk key works only while BotCord is focused.
    pub hotkey_error: Option<SharedString>,
    /// What the desktop set the key off with, where it was registered
    /// with the desktop (Wayland), and whether it can change that.
    pub hotkey_trigger: Option<(SharedString, bool)>,
    /// Speakers opened just to hear a sound, out of a call.
    clip_speaker: Option<Task<()>>,
}

impl VoiceModel {
    pub fn new(session: &Entity<SessionModel>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(session, |this, _, event: &CallEvent, cx| this.handle_call(event, cx)).detach();
        // Muting in the user panel stops what goes out.
        cx.observe(session, |this, session, cx| {
            let deafened = session.read(cx).self_deaf;
            if deafened != this.deafened {
                this.deafened = deafened;
                if let Some(speaker) = &this.speaker {
                    speaker.set_deafened(deafened);
                }
            }
            let muted = session.read(cx).self_mute;
            if muted != this.muted {
                this.muted = muted;
                if let Some(connection) = &mut this.connection {
                    connection.set_mute(muted);
                }
                cx.notify();
            }
        })
        .detach();
        cx.observe_global::<AppSettings>(|this, cx| {
            if let Some(mic) = &this.mic {
                mic.apply(&mic_settings(cx));
            }
            if let Some(speaker) = &this.speaker {
                apply_speaker(speaker, cx);
            }
            this.sync_mic(cx);
            this.sync_speaker(cx);
            this.sync_hotkey(cx);
        })
        .detach();
        Self {
            connection: None,
            me: None,
            connected: false,
            speaking: HashSet::new(),
            queue: Queue::default(),
            opening_lists: 0,
            volume: 1.0,
            error: None,
            spotify_connecting: false,
            spotify_error: None,
            muted: false,
            events: None,
            ticker: None,
            mic: None,
            mic_device: None,
            opening_mic: None,
            mic_error: None,
            testing: false,
            mic_poll: None,
            transmitting: false,
            speaker: None,
            speaker_device: None,
            opening_speaker: None,
            speaker_error: None,
            deafened: false,
            hotkey: None,
            hotkey_error: None,
            hotkey_trigger: None,
            clip_speaker: None,
        }
    }

    /// Plays a short sound here only: on the call's speakers, or on ones
    /// opened for it.
    pub fn play_clip(&mut self, clip: &Arc<Clip>, volume: f32, cx: &mut Context<Self>) {
        if let Some(speaker) = &self.speaker {
            speaker.play_clip(clip, volume);
            return;
        }
        let voice = AppSettings::voice(cx);
        let (device, output) = (voice.output_device.clone(), voice.output_volume as f32 / 100.);
        let clip = clip.clone();
        let opening = cx.background_spawn(async move { Speaker::open(device.as_deref()) });
        self.clip_speaker = Some(cx.spawn(async move |this, cx| {
            let speaker = match opening.await {
                Ok(speaker) => speaker,
                Err(error) => {
                    tracing::warn!(%error, "could not open the speakers for a sound");
                    this.update(cx, |this, cx| {
                        this.speaker_error = Some(error.into());
                        cx.notify();
                    })
                    .ok();
                    return;
                }
            };
            speaker.set_volume(output);
            speaker.play_clip(&clip, volume);
            // Kept open until it has played.
            while speaker.clip_left() > 0 {
                cx.background_executor().timer(Duration::from_millis(100)).await;
            }
            cx.background_executor().timer(Duration::from_millis(300)).await;
        }));
    }

    /// Watches the push-to-talk key across the desktop while the
    /// microphone is open in push-to-talk mode.
    fn sync_hotkey(&mut self, cx: &mut Context<Self>) {
        let settings = AppSettings::voice(cx);
        let key = settings.push_to_talk.then(|| settings.push_to_talk_key.clone()).flatten().filter(|_| self.mic.is_some());
        let Some(key) = key else {
            self.hotkey = None;
            return;
        };
        if self.hotkey.as_ref().is_some_and(|(watched, ..)| *watched == key) {
            return;
        }
        self.hotkey = None;
        self.hotkey_trigger = None;
        let Some(mic) = &self.mic else { return };
        let (notes, mut noted) = futures::channel::mpsc::unbounded();
        let on_note = move |note| drop(notes.unbounded_send(note));
        match GlobalKey::watch(&key, botcord_core::APP_ID, mic.presser(), on_note) {
            Ok(watch) => {
                let listen = cx.spawn(async move |this, cx| {
                    use futures::StreamExt;
                    while let Some(note) = noted.next().await {
                        let Ok(()) = this.update(cx, |this, cx| {
                            match note {
                                HotkeyNote::Bound { trigger, configurable } => {
                                    this.hotkey_trigger = Some((trigger.into(), configurable));
                                    this.hotkey_error = None;
                                }
                                HotkeyNote::Failed(error) => {
                                    this.hotkey_trigger = None;
                                    this.hotkey_error = Some(error.into());
                                }
                            }
                            cx.notify();
                        }) else { break };
                    }
                });
                self.hotkey = Some((key, watch, listen));
                self.hotkey_error = None;
            }
            Err(error) => {
                tracing::warn!(%error, "push to talk works only while focused");
                self.hotkey_error = Some(error.into());
            }
        }
        cx.notify();
    }

    /// Asks the desktop to show its settings for the push-to-talk
    /// shortcut, where it was registered with the desktop.
    pub fn configure_hotkey(&self) {
        if let Some((_, watch, _)) = &self.hotkey {
            watch.configure();
        }
    }

    /// Opens the speakers in a call, and again on another device.
    fn sync_speaker(&mut self, cx: &mut Context<Self>) {
        if self.connection.is_none() {
            self.close_speaker();
            return;
        }
        let device = AppSettings::voice(cx).output_device.clone();
        if self.speaker_device.as_ref() == Some(&device) {
            return;
        }
        self.close_speaker();
        self.speaker_device = Some(device.clone());
        let opening = cx.background_spawn(async move { Speaker::open(device.as_deref()) });
        self.opening_speaker = Some(cx.spawn(async move |this, cx| {
            let opened = opening.await;
            this.update(cx, |this, cx| {
                this.opening_speaker = None;
                match opened {
                    Ok(speaker) => {
                        this.speaker_error = None;
                        apply_speaker(&speaker, cx);
                        speaker.set_deafened(this.deafened);
                        if let Some(connection) = &mut this.connection {
                            connection.set_playback(Some(speaker.playback()));
                        }
                        this.speaker = Some(speaker);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "could not open the speakers");
                        this.speaker_error = Some(error.into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn close_speaker(&mut self) {
        if self.speaker.take().is_some()
            && let Some(connection) = &mut self.connection
        {
            connection.set_playback(None);
        }
        self.speaker_device = None;
        self.opening_speaker = None;
    }

    /// Whether `user` is in this call with the bot, so their volume can be set.
    pub fn hears(&self, user: Id<UserMarker>) -> bool {
        self.connection.is_some() && self.me != Some(user)
    }

    /// Opens or closes the microphone: open in a call, or while its level
    /// shows in settings, and opened again on another device.
    fn sync_mic(&mut self, cx: &mut Context<Self>) {
        let want = self.connection.is_some() || self.testing;
        let settings = mic_settings(cx);
        if !want {
            self.close_mic(cx);
            return;
        }
        if self.mic_device.as_ref() == Some(&settings.device) {
            return;
        }
        self.close_mic(cx);
        self.mic_device = Some(settings.device.clone());
        let opening = cx.background_spawn(async move { Microphone::open(&settings) });
        self.opening_mic = Some(cx.spawn(async move |this, cx| {
            let opened = opening.await;
            this.update(cx, |this, cx| {
                this.opening_mic = None;
                match opened {
                    Ok(mic) => {
                        this.mic_error = None;
                        if let Some(connection) = &mut this.connection {
                            connection.set_mic(Some(mic.feed()));
                        }
                        this.mic = Some(mic);
                        this.poll_mic(cx);
                        this.sync_hotkey(cx);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "could not open the microphone");
                        this.mic_error = Some(error.into());
                    }
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn close_mic(&mut self, cx: &mut Context<Self>) {
        if self.mic.take().is_some()
            && let Some(connection) = &mut self.connection
        {
            connection.set_mic(None);
        }
        self.mic_device = None;
        self.opening_mic = None;
        self.mic_poll = None;
        self.hotkey = None;
        self.transmitting = false;
        cx.notify();
    }

    /// Watches the microphone's gate, and its level while it shows.
    fn poll_mic(&mut self, cx: &mut Context<Self>) {
        self.mic_poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(50)).await;
                let alive = this.update(cx, |this, cx| {
                    let Some(mic) = &this.mic else { return false };
                    let transmitting = mic.transmitting();
                    if transmitting != this.transmitting || this.testing {
                        this.transmitting = transmitting;
                        cx.notify();
                    }
                    true
                });
                if !matches!(alive, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// Shows the microphone's level, opening it if it isn't.
    pub fn set_testing(&mut self, testing: bool, cx: &mut Context<Self>) {
        if self.testing != testing {
            self.testing = testing;
            self.sync_mic(cx);
            if testing && self.mic.is_some() {
                self.poll_mic(cx);
            }
        }
    }

    /// How loud the microphone is, in dBFS, if it's open.
    pub fn mic_level(&self) -> Option<f32> {
        self.mic.as_ref().map(Microphone::level)
    }

    /// Whether the microphone would send now.
    pub fn mic_transmitting(&self) -> bool {
        self.transmitting
    }

    /// The push-to-talk key went down or up.
    pub fn set_push_to_talk(&mut self, pressed: bool) {
        if let Some(mic) = &self.mic {
            mic.set_pressed(pressed);
        }
    }

    fn handle_call(&mut self, event: &CallEvent, cx: &mut Context<Self>) {
        match event {
            CallEvent::Connect(server) => {
                let info = ConnectionInfo {
                    guild: server.guild.get(),
                    channel: server.channel.get(),
                    user: server.user.get(),
                    session_id: server.session_id.clone(),
                    endpoint: server.endpoint.clone(),
                    token: server.token.clone(),
                };
                tracing::info!(endpoint = %info.endpoint, channel = info.channel, "connecting to voice");
                self.me = Some(server.user);
                if let Some(connection) = &mut self.connection {
                    connection.reconnect(info);
                } else {
                    let (sender, mut receiver) = tokio::sync::mpsc::unbounded_channel();
                    let engine = cx.global::<VoiceEngine>().0.clone();
                    let mut connection = engine.connect(info, sender);
                    connection.set_mute(self.muted);
                    connection.set_volume(self.volume);
                    self.connection = Some(connection);
                    // Opened before the call, for settings: it joins in.
                    if let (Some(mic), Some(connection)) = (&self.mic, &mut self.connection) {
                        connection.set_mic(Some(mic.feed()));
                    }
                    self.sync_mic(cx);
                    self.sync_speaker(cx);
                    self.events = Some(cx.spawn(async move |this, cx| {
                        while let Some(event) = receiver.recv().await {
                            if this.update(cx, |this, cx| this.handle_voice(event, cx)).is_err() {
                                break;
                            }
                        }
                    }));
                }
            }
            CallEvent::Ended => {
                if let Some(mut connection) = self.connection.take() {
                    connection.leave();
                }
                self.events = None;
                self.ticker = None;
                self.connected = false;
                self.speaking.clear();
                self.queue.clear();
                self.error = None;
                self.sync_mic(cx);
                self.sync_speaker(cx);
            }
        }
        cx.notify();
    }

    fn handle_voice(&mut self, event: VoiceEvent, cx: &mut Context<Self>) {
        match event {
            VoiceEvent::Connected => {
                self.connected = true;
                self.error = None;
            }
            VoiceEvent::Reconnecting => self.connected = false,
            VoiceEvent::Disconnected(reason) => {
                self.connected = false;
                self.speaking.clear();
                self.error = Some(reason.map_or_else(|| "Disconnected from voice.".into(), |reason| format!("Disconnected from voice: {reason}").into()));
            }
            VoiceEvent::Speaking { user, speaking } => {
                let Some(user) = Id::new_checked(user) else { return };
                if speaking { self.speaking.insert(user) } else { self.speaking.remove(&user) };
            }
            VoiceEvent::TrackStarted(info) => {
                self.queue.started(info, Instant::now());
                self.error = None;
                self.tick(cx);
            }
            VoiceEvent::TrackEnded => self.play_next(cx),
            VoiceEvent::Seeked(at) => self.queue.seek(at, Instant::now()),
            VoiceEvent::TrackFailed(why) => {
                self.error = Some(why.into());
                self.play_next(cx);
            }
        }
        cx.notify();
    }

    /// Redraws while something plays, so its time moves on.
    fn tick(&mut self, cx: &mut Context<Self>) {
        self.ticker = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(500)).await;
                let playing = this.update(cx, |this, cx| {
                    cx.notify();
                    this.queue.is_playing()
                });
                if !matches!(playing, Ok(true)) {
                    break;
                }
            }
        }));
    }

    fn play_next(&mut self, cx: &mut Context<Self>) {
        let next = self.queue.advance();
        self.play(next, cx);
    }

    fn play(&mut self, source: Option<Source>, cx: &mut Context<Self>) {
        if let (Some(source), Some(connection)) = (source, &mut self.connection) {
            connection.play(source);
        }
        // What's next gets ready while this plays, so it starts at once.
        if let (Some(next), Some(connection)) = (self.queue.upcoming.front(), &mut self.connection) {
            connection.prepare(&next.source);
        }
        cx.notify();
    }

    /// Connects a Spotify Premium account by logging in in the browser.
    pub fn connect_spotify(&mut self, cx: &mut Context<Self>) {
        self.spotify_connecting = true;
        self.spotify_error = None;
        cx.notify();
        let login = session::runtime().spawn(botcord_voice::spotify_account::connect());
        cx.spawn(async move |this, cx| {
            let login = login.await.unwrap_or_else(|_| Err("The Spotify login stopped.".into()));
            let _ = this.update(cx, |this, cx| {
                this.spotify_connecting = false;
                this.spotify_error = login.err().map(Into::into);
                cx.notify();
            });
        })
        .detach();
    }

    pub fn disconnect_spotify(&mut self, cx: &mut Context<Self>) {
        let forget = session::runtime().spawn(botcord_voice::spotify_account::disconnect());
        cx.spawn(async move |this, cx| {
            let _ = forget.await;
            let _ = this.update(cx, |this, cx| {
                this.spotify_error = None;
                cx.notify();
            });
        })
        .detach();
    }

    /// Adds to the queue, playing it if nothing is.
    /// A playlist's songs are read first, then all queued.
    pub fn add(&mut self, source: Source, cx: &mut Context<Self>) {
        if let Source::Link(url) = &source
            && botcord_voice::playlist::is_list(url)
        {
            let url = url.clone();
            self.opening_lists += 1;
            cx.notify();
            let songs = session::runtime().spawn(async move { botcord_voice::playlist::expand(&url).await });
            cx.spawn(async move |this, cx| {
                let songs = songs.await.unwrap_or_else(|_| Err("Couldn't open that playlist.".into()));
                let _ = this.update(cx, |this, cx| {
                    this.opening_lists -= 1;
                    match songs {
                        Ok(songs) => {
                            for song in songs {
                                let now = this.queue.add_named(song.source, song.name);
                                this.play(now, cx);
                            }
                        }
                        Err(why) => this.error = Some(why.into()),
                    }
                    cx.notify();
                });
            })
            .detach();
            return;
        }
        let now = self.queue.add(source);
        self.play(now, cx);
    }

    /// Plays these songs, in order, in place of everything lined up.
    pub fn play_all(&mut self, songs: Vec<(Source, Option<String>)>, cx: &mut Context<Self>) {
        if songs.is_empty() {
            return;
        }
        if let Some(connection) = &mut self.connection {
            connection.stop();
        }
        self.queue.clear();
        self.error = None;
        let mut first = None;
        for (source, name) in songs {
            let now = self.queue.add_named(source, name);
            first = first.or(now);
        }
        self.play(first, cx);
    }

    /// Plays one song now in place of what's playing, keeping what's up next.
    pub fn play_now(&mut self, source: Source, name: Option<String>, cx: &mut Context<Self>) {
        if let Some(connection) = &mut self.connection {
            connection.stop();
        }
        self.error = None;
        let now = self.queue.play_now(source, name);
        self.play(Some(now), cx);
    }

    /// Adds one song to the end, named until it plays.
    pub fn queue_named(&mut self, source: Source, name: Option<String>, cx: &mut Context<Self>) {
        let now = self.queue.add_named(source, name);
        self.play(now, cx);
    }

    pub fn add_files(&mut self, paths: Vec<PathBuf>, cx: &mut Context<Self>) {
        for path in paths {
            self.add(Source::File(path), cx);
        }
    }

    pub fn toggle_pause(&mut self, cx: &mut Context<Self>) {
        let Some(connection) = &mut self.connection else { return };
        if self.queue.current.is_none() {
            return;
        }
        if self.queue.paused {
            connection.resume();
            self.queue.resume(Instant::now());
            self.tick(cx);
        } else {
            connection.pause();
            self.queue.pause(Instant::now());
        }
        cx.notify();
    }

    pub fn skip(&mut self, cx: &mut Context<Self>) {
        if let Some(connection) = &mut self.connection {
            connection.stop();
        }
        self.play_next(cx);
    }

    /// Jumps to `to` in the playing track.
    pub fn seek(&mut self, to: Duration, cx: &mut Context<Self>) {
        let Some(connection) = &mut self.connection else { return };
        if self.queue.current.as_ref().is_none_or(|current| current.info.is_none()) {
            return;
        }
        let to = match self.queue.current.as_ref().and_then(|current| current.info.as_ref()?.duration) {
            Some(duration) => to.min(duration),
            None => to,
        };
        connection.seek(to);
        // Shown at once; the engine says where it really landed.
        self.queue.seek(to, Instant::now());
        cx.notify();
    }

    /// Stops and empties the queue.
    pub fn stop(&mut self, cx: &mut Context<Self>) {
        if let Some(connection) = &mut self.connection {
            connection.stop();
        }
        self.queue.clear();
        cx.notify();
    }

    pub fn remove(&mut self, id: u64, cx: &mut Context<Self>) {
        self.queue.remove(id);
        cx.notify();
    }

    pub fn set_volume(&mut self, volume: f32, cx: &mut Context<Self>) {
        self.volume = volume;
        if let Some(connection) = &mut self.connection {
            connection.set_volume(volume);
        }
        cx.notify();
    }

    /// Whether the bot itself is sending audio.
    pub fn sending(&self) -> bool {
        self.connected && (self.queue.is_playing() || (self.transmitting && !self.muted))
    }

    pub fn is_speaking(&self, user: Id<UserMarker>) -> bool {
        self.speaking.contains(&user) || (Some(user) == self.me && self.sending())
    }
}

/// Output volume and each person's volume, from settings.
fn apply_speaker(speaker: &Speaker, cx: &App) {
    let voice = AppSettings::voice(cx);
    speaker.set_volume(voice.output_volume as f32 / 100.);
    speaker.set_user_volumes(voice.user_volumes.iter().filter_map(|(user, volume)| Some((user.parse().ok()?, *volume as f32 / 100.))).collect::<HashMap<u64, f32>>());
}

/// How loud `user` plays, in percent.
pub fn user_volume(user: Id<UserMarker>, cx: &App) -> u32 {
    AppSettings::voice(cx).user_volumes.get(&user.to_string()).copied().unwrap_or(100)
}

pub fn set_user_volume(user: Id<UserMarker>, volume: u32, cx: &mut App) {
    AppSettings::set_voice(cx, |voice| {
        if volume == 100 {
            voice.user_volumes.remove(&user.to_string());
        } else {
            voice.user_volumes.insert(user.to_string(), volume);
        }
    });
}

fn mic_settings(cx: &App) -> MicSettings {
    let voice = AppSettings::voice(cx);
    MicSettings {
        device: voice.input_device.clone(),
        volume: voice.input_volume as f32 / 100.,
        push_to_talk: voice.push_to_talk,
        threshold_db: voice.sensitivity as f32,
        noise_suppression: voice.noise_suppression,
    }
}

/// The push-to-talk key, if it's in use.
pub fn push_to_talk_key(cx: &App) -> Option<String> {
    let voice = AppSettings::voice(cx);
    voice.push_to_talk.then(|| voice.push_to_talk_key.clone()).flatten()
}

/// Whether `user` is talking in the bot's call.
pub fn is_speaking(user: Id<UserMarker>, cx: &App) -> bool {
    cx.try_global::<AppVoice>().is_some_and(|voice| voice.0.read(cx).is_speaking(user))
}
