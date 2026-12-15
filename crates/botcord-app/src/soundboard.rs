//! The soundboard's sounds, kept as Discord says they change, and playing
//! them: into the call, or just here to hear one first.

use std::{
    collections::HashMap,
    sync::Arc,
    time::{Duration, Instant},
};

use botcord_core::{
    session,
    soundboard::{self, Sound},
};
use botcord_voice::Clip;
use gpui_kit::*;
use twilight_model::id::{
    Id,
    marker::{GuildMarker, UserMarker},
};

use crate::{
    session::{RawEvent, SessionModel},
    voice::AppVoice,
};

/// The soundboard, for anywhere in the app that shows it.
pub struct AppSoundboard(pub Entity<SoundboardModel>);

impl Global for AppSoundboard {}

/// How long a played sound's emoji shows by who played it.
const EFFECT_SHOWN: Duration = Duration::from_secs(3);

#[derive(Clone)]
pub enum Load<T> {
    Loading,
    Ready(T),
    Failed(SharedString),
}

pub struct SoundboardModel {
    session: Entity<SessionModel>,
    /// Discord's own sounds.
    pub defaults: Option<Load<Vec<Sound>>>,
    /// Each server's, once asked for.
    guilds: HashMap<Id<GuildMarker>, Load<Vec<Sound>>>,
    /// Why the last sound didn't play.
    pub error: Option<SharedString>,
    /// Sounds heard here before, decoded.
    clips: HashMap<u64, Arc<Clip>>,
    /// The sound being heard here, while it plays.
    pub previewing: Option<u64>,
    preview: Option<Task<()>>,
    /// The emoji of a sound someone just played, by them.
    effects: HashMap<Id<UserMarker>, (Sound, Instant)>,
    effects_timer: Option<Task<()>>,
}

impl SoundboardModel {
    pub fn new(session: &Entity<SessionModel>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(session, |this, _, event: &RawEvent, cx| this.handle(event, cx)).detach();
        // A new bot has its own servers' sounds.
        cx.observe(session, |this, session, cx| {
            if session.read(cx).api().is_none() && (!this.guilds.is_empty() || this.defaults.is_some()) {
                this.guilds.clear();
                this.defaults = None;
                cx.notify();
            }
        })
        .detach();
        Self {
            session: session.clone(),
            defaults: None,
            guilds: HashMap::new(),
            error: None,
            clips: HashMap::new(),
            previewing: None,
            preview: None,
            effects: HashMap::new(),
            effects_timer: None,
        }
    }

    /// Discord's own sounds, getting them the first time.
    pub fn defaults(&mut self, cx: &mut Context<Self>) -> Load<Vec<Sound>> {
        if self.defaults.is_none() {
            self.fetch(None, cx);
        }
        self.defaults.clone().unwrap_or(Load::Loading)
    }

    /// A server's sounds, getting them the first time.
    pub fn guild(&mut self, guild: Id<GuildMarker>, cx: &mut Context<Self>) -> Load<Vec<Sound>> {
        if !self.guilds.contains_key(&guild) {
            self.fetch(Some(guild), cx);
        }
        self.guilds.get(&guild).cloned().unwrap_or(Load::Loading)
    }

    /// Gets them again, like after a failure.
    pub fn refresh(&mut self, guild: Option<Id<GuildMarker>>, cx: &mut Context<Self>) {
        self.fetch(guild, cx);
    }

    fn fetch(&mut self, guild: Option<Id<GuildMarker>>, cx: &mut Context<Self>) {
        let Some(api) = self.session.read(cx).api() else { return };
        match guild {
            Some(guild) => drop(self.guilds.insert(guild, Load::Loading)),
            None => self.defaults = Some(Load::Loading),
        }
        let call = match guild {
            Some(guild) => soundboard::guild_sounds(&api, guild),
            None => soundboard::default_sounds(&api),
        };
        let request = session::runtime().spawn(call);
        cx.spawn(async move |this, cx| {
            let result = match request.await {
                Ok(Ok(sounds)) => Load::Ready(sounds),
                Ok(Err(error)) => Load::Failed(error.to_string().into()),
                Err(_) => Load::Failed("Something went wrong.".into()),
            };
            this.update(cx, |this, cx| {
                match guild {
                    Some(guild) => drop(this.guilds.insert(guild, result)),
                    None => this.defaults = Some(result),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn handle(&mut self, event: &RawEvent, cx: &mut Context<Self>) {
        let data = &event.data;
        let guild = data.get("guild_id").and_then(|id| id.as_str()).and_then(|id| id.parse().ok()).map(Id::<GuildMarker>::new);
        match event.kind.as_str() {
            "GUILD_SOUNDBOARD_SOUND_CREATE" | "GUILD_SOUNDBOARD_SOUND_UPDATE" => {
                let Ok(sound) = serde_json::from_value::<Sound>(data.clone()) else { return };
                if let Some(Load::Ready(sounds)) = guild.and_then(|guild| self.guilds.get_mut(&guild)) {
                    match sounds.iter_mut().find(|known| known.sound_id == sound.sound_id) {
                        Some(known) => *known = sound,
                        None => sounds.push(sound),
                    }
                }
            }
            "GUILD_SOUNDBOARD_SOUND_DELETE" => {
                let id = data.get("sound_id").and_then(|id| id.as_str()).and_then(|id| id.parse::<u64>().ok());
                if let (Some(Load::Ready(sounds)), Some(id)) = (guild.and_then(|guild| self.guilds.get_mut(&guild)), id) {
                    sounds.retain(|sound| sound.sound_id != id);
                }
            }
            "GUILD_SOUNDBOARD_SOUNDS_UPDATE" => {
                if let Some(guild) = guild {
                    self.guilds.insert(guild, Load::Ready(soundboard::read_list(data)));
                }
            }
            "VOICE_CHANNEL_EFFECT_SEND" => {
                let user = data.get("user_id").and_then(|id| id.as_str()).and_then(|id| id.parse().ok()).map(Id::<UserMarker>::new);
                // Kept as a sound, so its emoji draws like the board's.
                let emoji = data.get("emoji").filter(|emoji| !emoji.is_null());
                let sound = serde_json::from_value::<Sound>(serde_json::json!({
                    "sound_id": data.get("sound_id").cloned().unwrap_or_else(|| "0".into()),
                    "name": "",
                    "emoji_id": emoji.and_then(|emoji| emoji.get("id")),
                    "emoji_name": emoji.and_then(|emoji| emoji.get("name")),
                }));
                if let (Some(user), Ok(sound)) = (user, sound) {
                    self.effects.insert(user, (sound, Instant::now()));
                    self.expire_effects(cx);
                }
            }
            _ => return,
        }
        cx.notify();
    }

    /// Takes away shown emoji once their time is up.
    fn expire_effects(&mut self, cx: &mut Context<Self>) {
        if self.effects_timer.is_some() {
            return;
        }
        self.effects_timer = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_millis(250)).await;
                let more = this.update(cx, |this, cx| {
                    let before = this.effects.len();
                    this.effects.retain(|_, (_, at)| at.elapsed() < EFFECT_SHOWN);
                    if this.effects.len() != before {
                        cx.notify();
                    }
                    let more = !this.effects.is_empty();
                    if !more {
                        this.effects_timer = None;
                    }
                    more
                });
                if !matches!(more, Ok(true)) {
                    break;
                }
            }
        }));
    }

    /// The emoji of a sound `user` just played, while it shows.
    pub fn effect(&self, user: Id<UserMarker>) -> Option<&Sound> {
        self.effects.get(&user).filter(|(_, at)| at.elapsed() < EFFECT_SHOWN).map(|(sound, _)| sound)
    }

    /// Puts in a sound Discord just gave back, before its event comes.
    pub fn upsert(&mut self, guild: Id<GuildMarker>, sound: Sound, cx: &mut Context<Self>) {
        if let Some(Load::Ready(sounds)) = self.guilds.get_mut(&guild) {
            match sounds.iter_mut().find(|known| known.sound_id == sound.sound_id) {
                Some(known) => *known = sound,
                None => sounds.push(sound),
            }
            cx.notify();
        }
    }

    pub fn remove(&mut self, guild: Id<GuildMarker>, sound: u64, cx: &mut Context<Self>) {
        if let Some(Load::Ready(sounds)) = self.guilds.get_mut(&guild) {
            sounds.retain(|known| known.sound_id != sound);
            cx.notify();
        }
    }

    /// Plays `sound` into the bot's call, for everyone there.
    pub fn play(&mut self, sound: &Sound, cx: &mut Context<Self>) {
        let model = self.session.read(cx);
        let (Some(api), Some(call)) = (model.api(), model.call.as_ref()) else { return };
        let request = session::runtime().spawn(soundboard::play(&api, call.channel, sound));
        self.error = None;
        cx.spawn(async move |this, cx| {
            let error = match request.await {
                Ok(Ok(())) => None,
                Ok(Err(error)) => Some(format!("Couldn't play it: {error}")),
                Err(_) => Some("Couldn't play it.".to_owned()),
            };
            this.update(cx, |this, cx| {
                this.error = error.map(Into::into);
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    /// Plays `sound` here only, so it can be heard before everyone does.
    pub fn preview(&mut self, sound: &Sound, cx: &mut Context<Self>) {
        let (id, volume) = (sound.sound_id, sound.volume as f32);
        self.previewing = Some(id);
        self.error = None;
        cx.notify();
        let known = self.clips.get(&id).cloned();
        let client = cx.http_client();
        let url = sound.url();
        self.preview = Some(cx.spawn(async move |this, cx| {
            let clip = match known {
                Some(clip) => Ok(clip),
                None => {
                    let decoded = match crate::ui::fetch(client, &url).await {
                        Ok(bytes) => cx.background_spawn(async move { botcord_voice::decode_clip(bytes) }).await,
                        Err(error) => Err(format!("Couldn't get the sound: {error}")),
                    };
                    decoded.map(Arc::new)
                }
            };
            let seconds = match &clip {
                Ok(clip) => clip.seconds(),
                Err(_) => 0.,
            };
            let played = this.update(cx, |this, cx| match clip {
                Ok(clip) => {
                    this.clips.insert(id, clip.clone());
                    if let Some(voice) = cx.try_global::<AppVoice>().map(|voice| voice.0.clone()) {
                        voice.update(cx, |voice, cx| voice.play_clip(&clip, volume, cx));
                    }
                    true
                }
                Err(error) => {
                    this.error = Some(error.into());
                    this.previewing = None;
                    cx.notify();
                    false
                }
            });
            if !matches!(played, Ok(true)) {
                return;
            }
            cx.background_executor().timer(Duration::from_secs_f64(seconds + 0.2)).await;
            this.update(cx, |this, cx| {
                if this.previewing == Some(id) {
                    this.previewing = None;
                    cx.notify();
                }
            })
            .ok();
        }));
    }
}
