//! The app's settings while it runs. Changes are saved straight away.

use botcord_core::{session, settings::Settings};
use gpui_kit::{App, Global};

/// Development builds always record for DevTools.
pub const DEV_BUILD: bool = cfg!(debug_assertions);

pub struct AppSettings {
    saved: Settings,
}

impl Global for AppSettings {}

impl AppSettings {
    pub fn load(cx: &mut App) {
        let saved = Settings::load()
            .inspect_err(|error| tracing::warn!(%error, "could not load settings"))
            .unwrap_or_default();
        cx.set_global(Self { saved });
    }

    pub fn developer_mode(cx: &App) -> bool {
        DEV_BUILD || cx.global::<Self>().saved.developer_mode
    }

    pub fn set_developer_mode(on: bool, cx: &mut App) {
        let this = cx.global_mut::<Self>();
        this.saved.developer_mode = on;
        let saved = this.saved.clone();
        session::runtime().spawn_blocking(move || {
            if let Err(error) = saved.save() {
                tracing::warn!(%error, "could not save settings");
            }
        });
        crate::ui::devtools::developer_mode_changed(cx);
        cx.refresh_windows();
    }
}
