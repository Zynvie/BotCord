use std::borrow::Cow;

use gpui_kit::{App, AssetSource, Result, SharedString};

/// The full-colour app icon (black circle with the logo).
pub const APP_ICON: &str = "botcord/icon.png";
/// Just the logo glyph, drawn in the current text colour.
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

const FONTS: [&[u8]; 5] = [
    include_bytes!("../../../assets/fonts/Inter-Regular.otf"),
    include_bytes!("../../../assets/fonts/Inter-Medium.otf"),
    include_bytes!("../../../assets/fonts/Inter-SemiBold.otf"),
    include_bytes!("../../../assets/fonts/Inter-Bold.otf"),
    include_bytes!("../../../assets/fonts/Inter-Italic.otf"),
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
            _ => gpui_kit::assets::AllAssets.load(path),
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
