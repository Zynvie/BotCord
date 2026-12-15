//! The audio side of calls: connecting to the voice server Discord gave,
//! what the bot plays, and who is talking.

use std::{collections::HashSet, path::PathBuf, sync::Arc, time::{Duration, Instant}};

use botcord_core::session;
use botcord_voice::{Connection, ConnectionInfo, Queue, SharedEngine, Source, SongbirdEngine, VoiceEvent};
use gpui_kit::*;
use twilight_model::id::{Id, marker::UserMarker};

use crate::session::{CallEvent, SessionModel};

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
    /// From 0 to 2, where 1 is as loud as the source.
    pub volume: f32,
    /// Why the last track or connection failed, until the next one works.
    pub error: Option<SharedString>,
    muted: bool,
    events: Option<Task<()>>,
    ticker: Option<Task<()>>,
}

impl VoiceModel {
    pub fn new(session: &Entity<SessionModel>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(session, |this, _, event: &CallEvent, cx| this.handle_call(event, cx)).detach();
        // Muting in the user panel stops what goes out.
        cx.observe(session, |this, session, cx| {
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
        Self { connection: None, me: None, connected: false, speaking: HashSet::new(), queue: Queue::default(), volume: 1.0, error: None, muted: false, events: None, ticker: None }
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
        cx.notify();
    }

    /// Adds to the queue, playing it if nothing is.
    pub fn add(&mut self, source: Source, cx: &mut Context<Self>) {
        let now = self.queue.add(source);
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
        self.connected && !self.muted && self.queue.is_playing()
    }

    pub fn is_speaking(&self, user: Id<UserMarker>) -> bool {
        self.speaking.contains(&user) || (Some(user) == self.me && self.sending())
    }
}

/// Whether `user` is talking in the bot's call.
pub fn is_speaking(user: Id<UserMarker>, cx: &App) -> bool {
    cx.try_global::<AppVoice>().is_some_and(|voice| voice.0.read(cx).is_speaking(user))
}
