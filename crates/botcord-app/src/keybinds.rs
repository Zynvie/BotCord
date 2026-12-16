//! Keys that mute and deafen from anywhere on the desktop, watched the
//! way the push-to-talk key is.

use botcord_voice::{GlobalKey, HotkeyNote};
use gpui_kit::*;

use crate::{session::SessionModel, settings::AppSettings};

/// What a global key does when pressed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Toggle {
    Mute,
    Deafen,
}

impl Toggle {
    pub const ALL: [Self; 2] = [Self::Mute, Self::Deafen];

    pub fn name(self) -> &'static str {
        match self {
            Self::Mute => "Toggle Mute",
            Self::Deafen => "Toggle Deafen",
        }
    }

    /// What the desktop knows it by, where it's registered there.
    fn id(self) -> &'static str {
        match self {
            Self::Mute => "toggle-mute",
            Self::Deafen => "toggle-deafen",
        }
    }

    fn index(self) -> usize {
        self as usize
    }

    /// The saved key.
    pub fn key(self, cx: &App) -> Option<String> {
        let voice = AppSettings::voice(cx);
        match self {
            Self::Mute => voice.mute_key.clone(),
            Self::Deafen => voice.deafen_key.clone(),
        }
    }

    pub fn set_key(self, key: Option<String>, cx: &mut App) {
        AppSettings::set_voice(cx, move |voice| match self {
            Self::Mute => voice.mute_key = key,
            Self::Deafen => voice.deafen_key = key,
        });
    }

    /// Does it, as the user panel's buttons do.
    pub fn press(self, session: &Entity<SessionModel>, cx: &mut App) {
        session.update(cx, |session, cx| match self {
            Self::Mute => session.set_self_mute(!session.self_mute, cx),
            Self::Deafen => session.set_self_deaf(!session.self_deaf, cx),
        });
    }
}

struct Watch {
    key: String,
    _watch: GlobalKey,
    _listen: Task<()>,
}

pub struct Keybinds {
    session: Entity<SessionModel>,
    watching: [Option<Watch>; 2],
    /// Why each key works only while BotCord is focused.
    errors: [Option<SharedString>; 2],
}

pub struct AppKeybinds(pub Entity<Keybinds>);

impl Global for AppKeybinds {}

impl Keybinds {
    /// Starts watching the saved keys, and again whenever they change.
    pub fn install(session: Entity<SessionModel>, cx: &mut App) {
        let keybinds = cx.new(|cx| {
            cx.observe_global::<AppSettings>(|this: &mut Self, cx| this.sync(cx)).detach();
            let mut this = Self { session, watching: [None, None], errors: [None, None] };
            this.sync(cx);
            this
        });
        cx.set_global(AppKeybinds(keybinds));
    }

    pub fn error(&self, toggle: Toggle) -> Option<SharedString> {
        self.errors[toggle.index()].clone()
    }

    /// Whether `toggle`'s key is watched across the desktop, so BotCord
    /// shouldn't also act on it while focused.
    fn global(&self, toggle: Toggle) -> bool {
        self.watching[toggle.index()].is_some() && self.errors[toggle.index()].is_none()
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        for toggle in Toggle::ALL {
            let i = toggle.index();
            let Some(key) = toggle.key(cx) else {
                self.watching[i] = None;
                self.errors[i] = None;
                continue;
            };
            if self.watching[i].as_ref().is_some_and(|watch| watch.key == key) {
                continue;
            }
            self.watching[i] = None;
            self.errors[i] = None;
            let (events, mut heard) = futures::channel::mpsc::unbounded::<Result<(), HotkeyNote>>();
            let pressed = events.clone();
            let on_change = move |down: bool| {
                if down {
                    let _ = pressed.unbounded_send(Ok(()));
                }
            };
            let on_note = move |note| drop(events.unbounded_send(Err(note)));
            match GlobalKey::watch_as((toggle.id(), toggle.name()), &key, botcord_core::APP_ID, on_change, on_note) {
                Ok(watch) => {
                    let listen = cx.spawn(async move |this, cx| {
                        use futures::StreamExt;
                        while let Some(event) = heard.next().await {
                            let Ok(()) = this.update(cx, |this, cx| {
                                match event {
                                    Ok(()) => {
                                        let session = this.session.clone();
                                        cx.defer(move |cx| toggle.press(&session, cx));
                                    }
                                    Err(HotkeyNote::Bound { .. }) => this.errors[i] = None,
                                    Err(HotkeyNote::Failed(error)) => this.errors[i] = Some(error.into()),
                                }
                                cx.notify();
                            }) else { break };
                        }
                    });
                    self.watching[i] = Some(Watch { key, _watch: watch, _listen: listen });
                }
                Err(error) => {
                    tracing::warn!(%error, shortcut = toggle.id(), "the key works only while focused");
                    self.errors[i] = Some(error.into());
                }
            }
        }
        cx.notify();
    }
}

/// A key pressed while BotCord is focused does what it's bound to, where
/// the desktop isn't already watching it.
pub fn key_down(key: &str, cx: &mut App) {
    let Some(keybinds) = cx.try_global::<AppKeybinds>().map(|keybinds| keybinds.0.clone()) else { return };
    for toggle in Toggle::ALL {
        if toggle.key(cx).as_deref() == Some(key) && !keybinds.read(cx).global(toggle) {
            let session = keybinds.read(cx).session.clone();
            toggle.press(&session, cx);
        }
    }
}
