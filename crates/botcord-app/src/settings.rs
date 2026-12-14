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
        cx.global_mut::<Self>().saved.developer_mode = on;
        Self::save(cx);
        crate::ui::devtools::developer_mode_changed(cx);
        cx.refresh_windows();
    }

    /// Whether links to `domain` open without asking first.
    pub fn trusts(domain: &str, cx: &App) -> bool {
        cx.global::<Self>().saved.trusted_domains.iter().any(|trusted| trusted == domain)
    }

    pub fn trust(domain: &str, cx: &mut App) {
        if Self::trusts(domain, cx) {
            return;
        }
        cx.global_mut::<Self>().saved.trusted_domains.push(domain.to_owned());
        Self::save(cx);
    }

    fn save(cx: &App) {
        let saved = cx.global::<Self>().saved.clone();
        session::runtime().spawn_blocking(move || {
            if let Err(error) = saved.save() {
                tracing::warn!(%error, "could not save settings");
            }
        });
    }
}
