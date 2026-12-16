//! Push to talk while BotCord isn't focused: the key's state, read from
//! the whole desktop every few milliseconds. Nothing is grabbed, so the
//! key still works in other apps, as with Discord.
//!
//! X11 and Windows can do this. Wayland doesn't let apps see keys meant
//! for others, so there the shortcut is registered with the desktop
//! through its GlobalShortcuts portal, as Discord does, and the desktop
//! says when it's pressed and let go.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    thread,
    time::Duration,
};

/// How often the key is looked at.
const POLL: Duration = Duration::from_millis(15);

/// What became of a shortcut registered with the desktop.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Note {
    /// The desktop has it, set off by `trigger` (its own words, empty
    /// while nothing is assigned). `configurable` is whether it can show
    /// its settings for changing that.
    Bound { trigger: String, configurable: bool },
    /// It couldn't be registered, so the key works only while focused.
    Failed(String),
}

/// Watches one key until dropped.
pub struct GlobalKey {
    stop: Arc<AtomicBool>,
    /// Asks the desktop to show its shortcut settings; closed on drop.
    #[cfg(target_os = "linux")]
    configure: Option<async_channel::Sender<()>>,
}

impl GlobalKey {
    /// Calls `on_change` with whether `key` is down each time that
    /// changes. `key` is named as GPUI names it, like `f13` or `space`.
    /// On Wayland the key is registered with the desktop under `app_id`,
    /// and `on_note` hears how that went; elsewhere it isn't called.
    pub fn watch(key: &str, app_id: &str, on_change: impl Fn(bool) + Send + 'static, on_note: impl Fn(Note) + Send + 'static) -> Result<Self, String> {
        Self::watch_as(("push-to-talk", "Push to Talk"), key, app_id, on_change, on_note)
    }

    /// Like [`watch`](Self::watch), for a shortcut the desktop knows by
    /// `id` and shows as `name`.
    pub fn watch_as(shortcut: (&'static str, &'static str), key: &str, app_id: &str, on_change: impl Fn(bool) + Send + 'static, on_note: impl Fn(Note) + Send + 'static) -> Result<Self, String> {
        #[cfg(target_os = "linux")]
        if std::env::var_os("WAYLAND_DISPLAY").is_some() {
            let configure = portal::watch(shortcut, key, app_id, on_change, on_note)?;
            return Ok(Self { stop: Arc::default(), configure: Some(configure) });
        }
        let _ = (shortcut, app_id, on_note);
        let mut reader = platform::Reader::new(key)?;
        let stop = Arc::new(AtomicBool::new(false));
        let stopped = stop.clone();
        thread::Builder::new()
            .name("botcord-push-to-talk".into())
            .spawn(move || {
                let mut down = false;
                while !stopped.load(Ordering::Relaxed) {
                    let now = reader.is_down();
                    if now != down {
                        down = now;
                        on_change(down);
                    }
                    thread::sleep(POLL);
                }
                if down {
                    on_change(false);
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(Self {
            stop,
            #[cfg(target_os = "linux")]
            configure: None,
        })
    }

    /// Asks the desktop to show its settings for the shortcut, where it
    /// was registered with one that can.
    pub fn configure(&self) {
        #[cfg(target_os = "linux")]
        if let Some(configure) = &self.configure {
            let _ = configure.try_send(());
        }
    }
}

impl Drop for GlobalKey {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

/// X11's name for a key (its keysym), from GPUI's.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn keysym(key: &str) -> Option<u32> {
    let key = key.to_ascii_lowercase();
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=35).contains(n)) {
        return Some(0xffbe + n - 1);
    }
    let named = match key.as_str() {
        "space" => 0x20,
        "tab" => 0xff09,
        "enter" => 0xff0d,
        "escape" => 0xff1b,
        "backspace" => 0xff08,
        "delete" => 0xffff,
        "insert" => 0xff63,
        "home" => 0xff50,
        "end" => 0xff57,
        "pageup" => 0xff55,
        "pagedown" => 0xff56,
        "left" => 0xff51,
        "up" => 0xff52,
        "right" => 0xff53,
        "down" => 0xff54,
        "capslock" => 0xffe5,
        "shift" => 0xffe1,
        "control" | "ctrl" => 0xffe3,
        "alt" => 0xffe9,
        "pause" => 0xff13,
        "scrolllock" => 0xff14,
        "printscreen" => 0xff61,
        "menu" => 0xff67,
        _ => {
            let mut chars = key.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else { return None };
            // Letters, digits and punctuation are their own keysyms.
            return (c.is_ascii_graphic()).then_some(c as u32);
        }
    };
    Some(named)
}

/// The desktop portal's name for a key, an XKB keysym name, from GPUI's.
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn portal_trigger(key: &str) -> Option<String> {
    let key = key.to_ascii_lowercase();
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<u32>().ok()).filter(|n| (1..=35).contains(n)) {
        return Some(format!("F{n}"));
    }
    let named = match key.as_str() {
        "space" => "space",
        "tab" => "Tab",
        "enter" => "Return",
        "escape" => "Escape",
        "backspace" => "BackSpace",
        "delete" => "Delete",
        "insert" => "Insert",
        "home" => "Home",
        "end" => "End",
        "pageup" => "Prior",
        "pagedown" => "Next",
        "left" => "Left",
        "up" => "Up",
        "right" => "Right",
        "down" => "Down",
        "capslock" => "Caps_Lock",
        "shift" => "Shift_L",
        "control" | "ctrl" => "Control_L",
        "alt" => "Alt_L",
        "pause" => "Pause",
        "scrolllock" => "Scroll_Lock",
        "printscreen" => "Print",
        "menu" => "Menu",
        ";" => "semicolon",
        "=" => "equal",
        "," => "comma",
        "-" => "minus",
        "." => "period",
        "/" => "slash",
        "`" => "grave",
        "[" => "bracketleft",
        "\\" => "backslash",
        "]" => "bracketright",
        "'" => "apostrophe",
        _ => {
            let mut chars = key.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else { return None };
            return c.is_ascii_alphanumeric().then(|| c.to_string());
        }
    };
    Some(named.into())
}

#[cfg(target_os = "linux")]
mod portal {
    use super::Note;
    use ashpd::desktop::global_shortcuts::{GlobalShortcuts, NewShortcut, Shortcut};
    use futures_lite::{FutureExt, StreamExt};

    /// Registers the shortcut on a thread of its own and returns what asks
    /// for its settings; the shortcut is let go once that's dropped.
    pub fn watch(shortcut: (&'static str, &'static str), key: &str, app_id: &str, on_change: impl Fn(bool) + Send + 'static, on_note: impl Fn(Note) + Send + 'static) -> Result<async_channel::Sender<()>, String> {
        let trigger = super::portal_trigger(key);
        let app_id = app_id.to_owned();
        let (configure, requests) = async_channel::bounded(1);
        std::thread::Builder::new()
            .name("botcord-push-to-talk".into())
            .spawn(move || {
                let mut down = false;
                let result = futures_lite::future::block_on(run(shortcut, trigger.as_deref(), &app_id, &requests, &mut |now| {
                    if now != down {
                        down = now;
                        on_change(now);
                    }
                }, &on_note));
                if down {
                    on_change(false);
                }
                if let Err(error) = result {
                    tracing::warn!(%error, shortcut = shortcut.0, "the desktop didn't take a shortcut");
                    on_note(Note::Failed(format!("Your desktop didn't take a global shortcut, so {} works only while BotCord is focused.", shortcut.1.to_lowercase())));
                }
            })
            .map_err(|error| error.to_string())?;
        Ok(configure)
    }

    fn bound(id: &str, shortcuts: &[Shortcut], configurable: bool) -> Option<Note> {
        shortcuts.iter().find(|shortcut| shortcut.id() == id).map(|shortcut| Note::Bound { trigger: shortcut.trigger_description().to_owned(), configurable })
    }

    enum Step {
        Pressed(bool),
        Changed(Vec<Shortcut>),
        Configure,
        Done,
    }

    async fn run((id, name): (&'static str, &'static str), trigger: Option<&str>, app_id: &str, requests: &async_channel::Receiver<()>, on_change: &mut impl FnMut(bool), on_note: &impl Fn(Note)) -> ashpd::Result<()> {
        // Apps outside Flatpak have to say who they are first; desktops
        // that don't need it may not offer this.
        if let Ok(app_id) = ashpd::AppID::try_from(app_id)
            && let Err(error) = ashpd::register_host_app(app_id).await
        {
            tracing::debug!(%error, "couldn't register with the portal");
        }
        let portal = GlobalShortcuts::new().await?;
        let configurable = portal.version() >= 2;
        let session = portal.create_session(Default::default()).await?;
        let shortcut = NewShortcut::new(id, name).preferred_trigger(trigger);
        let response = portal.bind_shortcuts(&session, &[shortcut], None, Default::default()).await?.response()?;
        on_note(bound(id, response.shortcuts(), configurable).unwrap_or_else(|| Note::Failed(format!("Your desktop turned down the {} shortcut, so it works only while BotCord is focused.", name.to_lowercase()))));
        let mut activated = portal.receive_activated().await?;
        let mut deactivated = portal.receive_deactivated().await?;
        let mut changed = portal.receive_shortcuts_changed().await?;
        loop {
            let step = async { activated.next().await.map_or(Step::Done, |event| if event.shortcut_id() == id { Step::Pressed(true) } else { Step::Changed(Vec::new()) }) }
                .or(async { deactivated.next().await.map_or(Step::Done, |event| if event.shortcut_id() == id { Step::Pressed(false) } else { Step::Changed(Vec::new()) }) })
                .or(async { changed.next().await.map_or(Step::Done, |event| Step::Changed(event.shortcuts().to_vec())) })
                .or(async { requests.recv().await.map_or(Step::Done, |()| Step::Configure) })
                .await;
            match step {
                Step::Pressed(now) => on_change(now),
                Step::Changed(shortcuts) => {
                    if let Some(note) = bound(id, &shortcuts, configurable) {
                        on_note(note);
                    }
                }
                Step::Configure => {
                    if let Err(error) = portal.configure_shortcuts(&session, None, Default::default()).await {
                        tracing::warn!(%error, "couldn't open the desktop's shortcut settings");
                    }
                }
                Step::Done => break,
            }
        }
        let _ = session.close().await;
        Ok(())
    }
}

/// Windows' name for a key (its virtual-key code), from GPUI's.
#[cfg_attr(not(windows), allow(dead_code))]
fn virtual_key(key: &str) -> Option<i32> {
    let key = key.to_ascii_lowercase();
    if let Some(n) = key.strip_prefix('f').and_then(|n| n.parse::<i32>().ok()).filter(|n| (1..=24).contains(n)) {
        return Some(0x70 + n - 1);
    }
    let named = match key.as_str() {
        "space" => 0x20,
        "tab" => 0x09,
        "enter" => 0x0d,
        "escape" => 0x1b,
        "backspace" => 0x08,
        "delete" => 0x2e,
        "insert" => 0x2d,
        "home" => 0x24,
        "end" => 0x23,
        "pageup" => 0x21,
        "pagedown" => 0x22,
        "left" => 0x25,
        "up" => 0x26,
        "right" => 0x27,
        "down" => 0x28,
        "capslock" => 0x14,
        "shift" => 0x10,
        "control" | "ctrl" => 0x11,
        "alt" => 0x12,
        "pause" => 0x13,
        "scrolllock" => 0x91,
        "printscreen" => 0x2c,
        "menu" => 0x5d,
        ";" => 0xba,
        "=" => 0xbb,
        "," => 0xbc,
        "-" => 0xbd,
        "." => 0xbe,
        "/" => 0xbf,
        "`" => 0xc0,
        "[" => 0xdb,
        "\\" => 0xdc,
        "]" => 0xdd,
        "'" => 0xde,
        _ => {
            let mut chars = key.chars();
            let (Some(c), None) = (chars.next(), chars.next()) else { return None };
            return c.is_ascii_alphanumeric().then_some(c.to_ascii_uppercase() as i32);
        }
    };
    Some(named)
}

#[cfg(target_os = "linux")]
mod platform {
    use x11rb::{connection::Connection, protocol::xproto::ConnectionExt, rust_connection::RustConnection};

    pub struct Reader {
        connection: RustConnection,
        /// Every keycode that types the key.
        codes: Vec<u8>,
    }

    impl Reader {
        pub fn new(key: &str) -> Result<Self, String> {
            let sym = super::keysym(key).ok_or_else(|| format!("BotCord can't watch the {key} key outside its window."))?;
            if std::env::var_os("DISPLAY").is_none() {
                return Err("Push to talk works only while BotCord is focused here: Wayland doesn't let apps see keys pressed in others.".into());
            }
            let (connection, _) = x11rb::connect(None).map_err(|error| format!("Couldn't reach the X server: {error}"))?;
            let setup = connection.setup();
            let (first, last) = (setup.min_keycode, setup.max_keycode);
            let mapping = connection
                .get_keyboard_mapping(first, last - first + 1)
                .map_err(|error| error.to_string())?
                .reply()
                .map_err(|error| error.to_string())?;
            let per = usize::from(mapping.keysyms_per_keycode.max(1));
            // Letters are listed by their lowercase keysym.
            let wanted = [sym, if (0x41..=0x5a).contains(&sym) { sym + 0x20 } else { sym }];
            let codes: Vec<u8> = mapping
                .keysyms
                .chunks(per)
                .enumerate()
                .filter(|(_, syms)| syms.iter().any(|found| wanted.contains(found)))
                .map(|(ix, _)| first + ix as u8)
                .collect();
            if codes.is_empty() {
                return Err(format!("The keyboard has no {key} key."));
            }
            Ok(Self { connection, codes })
        }

        pub fn is_down(&mut self) -> bool {
            let Ok(reply) = self.connection.query_keymap().map_err(drop).and_then(|cookie| cookie.reply().map_err(drop)) else { return false };
            self.codes.iter().any(|code| reply.keys[usize::from(code / 8)] & (1 << (code % 8)) != 0)
        }
    }
}

#[cfg(windows)]
mod platform {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::GetAsyncKeyState;

    pub struct Reader {
        key: i32,
    }

    impl Reader {
        pub fn new(key: &str) -> Result<Self, String> {
            let key = super::virtual_key(key).ok_or_else(|| format!("BotCord can't watch the {key} key outside its window."))?;
            Ok(Self { key })
        }

        pub fn is_down(&mut self) -> bool {
            // The high bit is set while the key is down.
            unsafe { GetAsyncKeyState(self.key) as u16 & 0x8000 != 0 }
        }
    }
}

#[cfg(not(any(target_os = "linux", windows)))]
mod platform {
    pub struct Reader;

    impl Reader {
        pub fn new(_key: &str) -> Result<Self, String> {
            Err("Push to talk works only while BotCord is focused on this system.".into())
        }

        pub fn is_down(&mut self) -> bool {
            false
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_keys_for_each_system() {
        assert_eq!(keysym("f13"), Some(0xffca));
        assert_eq!(keysym("v"), Some(0x76));
        assert_eq!(keysym("space"), Some(0x20));
        assert_eq!(keysym("`"), Some(0x60));
        assert_eq!(keysym("nonsense"), None);
        assert_eq!(virtual_key("f13"), Some(0x7c));
        assert_eq!(virtual_key("v"), Some(0x56));
        assert_eq!(virtual_key("5"), Some(0x35));
        assert_eq!(virtual_key("`"), Some(0xc0));
        assert_eq!(virtual_key("nonsense"), None);
        assert_eq!(portal_trigger("f13").as_deref(), Some("F13"));
        assert_eq!(portal_trigger("V").as_deref(), Some("v"));
        assert_eq!(portal_trigger("`").as_deref(), Some("grave"));
        assert_eq!(portal_trigger("pagedown").as_deref(), Some("Next"));
        assert_eq!(portal_trigger("nonsense"), None);
    }
}
