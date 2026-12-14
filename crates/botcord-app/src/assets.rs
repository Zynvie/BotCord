use std::borrow::Cow;

use gpui_kit::{AssetSource, Result, SharedString};

pub const APP_ICON: &str = "botcord/icon.png";

/// BotCord's own assets, falling back to the full Lucide icon set from GPUI Kit.
pub struct Assets;

impl AssetSource for Assets {
    fn load(&self, path: &str) -> Result<Option<Cow<'static, [u8]>>> {
        match path {
            APP_ICON => Ok(Some(Cow::Borrowed(include_bytes!("../../../assets/icon-256.png")))),
            _ => gpui_kit::assets::AllAssets.load(path),
        }
    }

    fn list(&self, path: &str) -> Result<Vec<SharedString>> {
        gpui_kit::assets::AllAssets.list(path)
    }
}
