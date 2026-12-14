//! The app's settings while it runs. Changes are saved straight away.

use botcord_core::{session, settings::Settings};
use gpui_kit::{App, Global, Pixels, px};

/// Development builds always record for DevTools.
pub const DEV_BUILD: bool = cfg!(debug_assertions);

/// How many recent emoji are kept.
const RECENT_EMOJI: usize = 36;

/// The columns that can be resized by dragging their edge.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Column {
    Sidebar,
    SidePanel,
}

struct Range {
    default: f32,
    min: f32,
    max: f32,
}

impl Range {
    fn clamp(&self, width: f32) -> f32 {
        width.clamp(self.min, self.max)
    }
}

const SIDEBAR: Range = Range { default: 244., min: 200., max: 420. };
const SIDE_PANEL: Range = Range { default: 440., min: 340., max: 900. };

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

    /// Emoji picked lately, newest first.
    pub fn recent_emoji(cx: &App) -> &[String] {
        &cx.global::<Self>().saved.recent_emoji
    }

    /// Moves `emoji` to the front of the recent emoji, keeping the newest few.
    pub fn used_emoji(emoji: &str, cx: &mut App) {
        let recent = &mut cx.global_mut::<Self>().saved.recent_emoji;
        recent.retain(|other| other != emoji);
        recent.insert(0, emoji.to_owned());
        recent.truncate(RECENT_EMOJI);
        Self::save(cx);
    }

    pub fn skin_tone(cx: &App) -> u8 {
        cx.global::<Self>().saved.skin_tone.min(5)
    }

    pub fn set_skin_tone(tone: u8, cx: &mut App) {
        cx.global_mut::<Self>().saved.skin_tone = tone.min(5);
        Self::save(cx);
    }

    /// Whether the profile panel shows beside DMs.
    pub fn dm_profile(cx: &App) -> bool {
        !cx.global::<Self>().saved.hide_dm_profile
    }

    /// Shows or hides the profile panel for every DM.
    pub fn set_dm_profile(show: bool, cx: &mut App) {
        cx.global_mut::<Self>().saved.hide_dm_profile = !show;
        Self::save(cx);
        cx.refresh_windows();
    }

    /// How wide the channel and DM list is.
    pub fn sidebar_width(cx: &App) -> Pixels {
        px(cx.global::<Self>().saved.sidebar_width.map_or(SIDEBAR.default, |width| SIDEBAR.clamp(width as f32)))
    }

    /// How wide the thread and forum post panel is.
    pub fn side_panel_width(cx: &App) -> Pixels {
        px(cx.global::<Self>().saved.side_panel_width.map_or(SIDE_PANEL.default, |width| SIDE_PANEL.clamp(width as f32)))
    }

    /// Resizes a column; `save` once the drag ends rather than on every move.
    pub fn set_width(column: Column, width: f32, save: bool, cx: &mut App) {
        let saved = &mut cx.global_mut::<Self>().saved;
        match column {
            Column::Sidebar => saved.sidebar_width = Some(SIDEBAR.clamp(width).round() as u32),
            Column::SidePanel => saved.side_panel_width = Some(SIDE_PANEL.clamp(width).round() as u32),
        }
        if save {
            Self::save(cx);
        }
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
