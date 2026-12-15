//! Push to talk while BotCord isn't focused: the key's state, read from
//! the whole desktop every few milliseconds. Nothing is grabbed, so the
//! key still works in other apps, as with Discord.
//!
//! X11 and Windows can do this; Wayland doesn't let apps see keys meant
//! for others, so there the key works only while BotCord is focused.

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

/// Watches one key until dropped.
pub struct GlobalKey {
    stop: Arc<AtomicBool>,
}

impl GlobalKey {
    /// Calls `on_change` with whether `key` is down each time that
    /// changes. `key` is named as GPUI names it, like `f13` or `space`.
    pub fn watch(key: &str, on_change: impl Fn(bool) + Send + 'static) -> Result<Self, String> {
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
        Ok(Self { stop })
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
    }
}
