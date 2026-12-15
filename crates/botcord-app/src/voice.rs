//! The audio side of calls: connecting to the voice server Discord gave,
//! and who is talking.

use std::collections::HashSet;

use gpui_kit::*;
use twilight_model::id::{Id, marker::UserMarker};

use crate::session::{CallEvent, SessionModel};

/// The call's audio, for anywhere in the app that shows it.
pub struct AppVoice(pub Entity<VoiceModel>);

impl Global for AppVoice {}

pub struct VoiceModel {
    /// Connected to the voice server, so audio can go both ways.
    pub connected: bool,
    /// Who is talking right now.
    pub speaking: HashSet<Id<UserMarker>>,
}

impl VoiceModel {
    pub fn new(session: &Entity<SessionModel>, cx: &mut Context<Self>) -> Self {
        cx.subscribe(session, |this, _, event: &CallEvent, cx| this.handle(event, cx)).detach();
        Self { connected: false, speaking: HashSet::new() }
    }

    fn handle(&mut self, event: &CallEvent, cx: &mut Context<Self>) {
        match event {
            CallEvent::Connect(server) => {
                tracing::info!(endpoint = %server.endpoint, channel = %server.channel, "connecting to voice");
                self.connected = true;
            }
            CallEvent::Ended => {
                self.connected = false;
                self.speaking.clear();
            }
        }
        cx.notify();
    }
}

/// Whether `user` is talking in the bot's call.
pub fn is_speaking(user: Id<UserMarker>, cx: &App) -> bool {
    cx.try_global::<AppVoice>().is_some_and(|voice| voice.0.read(cx).speaking.contains(&user))
}
