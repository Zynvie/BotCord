use std::borrow::Cow;
use std::collections::HashMap;
use std::sync::OnceLock;

use gpui_kit::{App, AssetSource, Result, SharedString};

/// The full-color app icon (black circle with the logo).
pub const APP_ICON: &str = "botcord/icon.png";
/// Just the logo glyph, drawn in the current text color.
pub const LOGO: &str = "botcord/logo.svg";

/// Tooltip arrows, named by the way they point.
pub const ARROW_UP: &str = "botcord/arrow-up.svg";
pub const ARROW_DOWN: &str = "botcord/arrow-down.svg";
pub const ARROW_LEFT: &str = "botcord/arrow-left.svg";
pub const ARROW_RIGHT: &str = "botcord/arrow-right.svg";
/// A game controller, for activities.
pub const GAMEPAD: &str = "botcord/gamepad.svg";

/// The UI font. Bundled so the app looks the same everywhere instead of
/// depending on whatever sans-serif font the system has.
pub const UI_FONT: &str = "Inter";

/// Inter turns `->`, `<=` and the like into single symbols; text shows as
/// typed instead.
pub fn ui_font_features() -> gpui_kit::FontFeatures {
    gpui_kit::FontFeatures(std::sync::Arc::new(vec![("calt".into(), 0), ("liga".into(), 0)]))
}

/// The font of the gap left in text where an emoji's picture goes: one
/// empty character, U+E000, as wide as an emoji. `scripts/emoji-gap-font.py`
/// makes it.
pub const EMOJI_GAP_FONT: &str = "BotCord Emoji Gap";
pub const EMOJI_GAP: char = '\u{e000}';

const FONTS: [&[u8]; 6] = [
    include_bytes!("../../../assets/fonts/Inter-Regular.otf"),
    include_bytes!("../../../assets/fonts/Inter-Medium.otf"),
    include_bytes!("../../../assets/fonts/Inter-SemiBold.otf"),
    include_bytes!("../../../assets/fonts/Inter-Bold.otf"),
    include_bytes!("../../../assets/fonts/Inter-Italic.otf"),
    include_bytes!("../../../assets/fonts/BotCordEmojiGap.ttf"),
];

/// BotCord's own assets, falling back to the full Lucide icon set from GPUI Kit.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            APP_ICON => Ok(Some(Cow::Borrowed(include_bytes!("../../../assets/icon-256.png")))),
            LOGO => Ok(Some(Cow::Borrowed(include_bytes!("../../../assets/discord.svg")))),
            ARROW_UP => Ok(Some(arrow("0 0 12 6", "M0 6H12L6 0Z"))),
            ARROW_DOWN => Ok(Some(arrow("0 0 12 6", "M0 0H12L6 6Z"))),
            ARROW_LEFT => Ok(Some(arrow("0 0 6 12", "M6 0V12L0 6Z"))),
            ARROW_RIGHT => Ok(Some(arrow("0 0 6 12", "M0 0V12L6 6Z"))),
            GAMEPAD => Ok(Some(Cow::Borrowed(GAMEPAD_SVG.as_bytes()))),
            _ => match path.strip_prefix(TWEMOJI).and_then(|name| name.strip_suffix(".svg")) {
                Some(name) => Ok(twemoji_svg(name).map(Cow::Owned)),
                None => gpui_kit::assets::AllAssets.load(path),
            },
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}

const GAMEPAD_SVG: &str = r#"<svg viewBox="0 0 24 24" xmlns="http://www.w3.org/2000/svg"><path fill-rule="evenodd" d="M7.5 5h9a5.5 5.5 0 0 1 5.4 4.4l1 5.1a3 3 0 0 1-5 2.8L15.5 15h-7l-2.4 2.3a3 3 0 0 1-5-2.8l1-5.1A5.5 5.5 0 0 1 7.5 5ZM7 8.5v2H5v1.5h2v2h1.5v-2h2v-1.5h-2v-2ZM16 9a1.1 1.1 0 1 0 0 2.2A1.1 1.1 0 0 0 16 9Zm2.2 2.6a1.1 1.1 0 1 0 0 2.2 1.1 1.1 0 0 0 0-2.2Z"/></svg>"#;

fn arrow(view_box: &str, path: &str) -> Cow<'static, [u8]> {
    let svg = format!(r#"<svg viewBox="{view_box}" xmlns="http://www.w3.org/2000/svg"><path d="{path}"/></svg>"#);
    Cow::Owned(svg.into_bytes())
}

pub fn load_fonts(cx: &App) {
    let fonts = FONTS.iter().map(|font| Cow::Borrowed(*font)).collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        tracing::warn!("couldn't load the bundled fonts: {error}");
    }
}

const TWEMOJI: &str = "twemoji/";

/// Every Twemoji picture, each deflated on its own. `scripts/emoji.py`
/// makes it: a count, then each picture's name, offset and length, then the
/// pictures.
const TWEMOJI_PACK: &[u8] = include_bytes!("../../../assets/twemoji.pack");

fn twemoji_index() -> &'static HashMap<&'static str, (usize, usize)> {
    static INDEX: OnceLock<HashMap<&'static str, (usize, usize)>> = OnceLock::new();
    INDEX.get_or_init(|| {
        let mut index = HashMap::new();
        let pack = TWEMOJI_PACK;
        let u32_at = |at: usize| u32::from_le_bytes([pack[at], pack[at + 1], pack[at + 2], pack[at + 3]]) as usize;
        let count = u32_at(0);
        let mut at = 4;
        let mut entries = Vec::with_capacity(count);
        for _ in 0..count {
            let length = pack[at] as usize;
            let name = std::str::from_utf8(&pack[at + 1..at + 1 + length]).unwrap_or_default();
            at += 1 + length;
            entries.push((name, u32_at(at), u32_at(at + 4)));
            at += 8;
        }
        // Offsets count from the end of the list.
        for (name, offset, length) in entries {
            index.insert(name, (at + offset, length));
        }
        index
    })
}

/// The path of the Twemoji picture for a Unicode emoji, if there is one.
pub fn twemoji(emoji: &str) -> Option<SharedString> {
    let name = botcord_core::emoji::twemoji_name(emoji);
    let index = twemoji_index();
    if index.contains_key(name.as_str()) {
        return Some(format!("{TWEMOJI}{name}.svg").into());
    }
    // A few are named with every variation selector, and a few with none.
    let hex = |keep: bool| emoji.chars().filter(|&c| keep || c != '\u{fe0f}').map(|c| format!("{:x}", c as u32)).collect::<Vec<_>>().join("-");
    [hex(true), hex(false)].into_iter().find(|name| index.contains_key(name.as_str())).map(|name| format!("{TWEMOJI}{name}.svg").into())
}

fn twemoji_svg(name: &str) -> Option<Vec<u8>> {
    let &(start, length) = twemoji_index().get(name)?;
    let svg = miniz_oxide::inflate::decompress_to_vec(TWEMOJI_PACK.get(start..start + length)?).ok()?;
    // Drawn at 72px instead of the 36px it says, so it stays sharp when big.
    let svg = String::from_utf8(svg).ok()?;
    Some(svg.replacen("<svg ", r#"<svg width="72" height="72" "#, 1).into_bytes())
}
