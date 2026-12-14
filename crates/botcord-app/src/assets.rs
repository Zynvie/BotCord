use std::borrow::Cow;

use gpui_kit::{App, AssetSource, Result, SharedString};

/// The full-colour app icon (black circle with the logo).
pub const APP_ICON: &str = "botcord/icon.png";
/// Just the logo glyph, drawn in the current text colour.
pub const LOGO: &str = "botcord/logo.svg";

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
            _ => gpui_kit::assets::AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}

pub fn load_fonts(cx: &App) {
    let fonts = FONTS.iter().map(|font| Cow::Borrowed(*font)).collect();
    if let Err(error) = cx.text_system().add_fonts(fonts) {
        tracing::warn!("couldn't load the bundled fonts: {error}");
    }
}
