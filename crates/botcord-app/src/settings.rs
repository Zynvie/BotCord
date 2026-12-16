//! The app's settings while it runs. Changes are saved straight away.

use botcord_core::{session, settings::Settings};
use gpui_kit::{App, Global, Pixels};

use crate::zoom::{self, px};

/// Development builds always record for DevTools.
pub const DEV_BUILD: bool = cfg!(debug_assertions);

/// How many recent emoji are kept.
const RECENT_EMOJI: usize = 36;

/// The columns that can be resized by dragging their edge.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Column {
    Sidebar,
    SidePanel,
    Members,
    DmProfile,
}

impl Column {
    fn range(self) -> Range {
        match self {
            Column::Sidebar => Range { default: 244., min: 200., max: 420. },
            Column::SidePanel => Range { default: 440., min: 340., max: 900. },
            Column::Members => Range { default: 240., min: 200., max: 420. },
            Column::DmProfile => Range { default: 340., min: 280., max: 520. },
        }
    }

    /// Whether the column sits right of the chat, so dragging left widens it.
    pub fn on_right(self) -> bool {
        self != Column::Sidebar
    }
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


pub struct AppSettings {
    saved: Settings,
}

impl Global for AppSettings {}

impl AppSettings {
    pub fn load(cx: &mut App) {
        let saved = Settings::load()
            .inspect_err(|error| tracing::warn!(%error, "could not load settings"))
            .unwrap_or_default();
        zoom::set(saved.zoom.unwrap_or(zoom::DEFAULT));
        cx.set_global(Self { saved });
    }

    /// Zooms the app to `percent`, snapped to the nearest of Discord's steps.
    pub fn set_zoom(percent: u32, cx: &mut App) {
        let level = zoom::set(percent);
        let saved = (level != zoom::DEFAULT).then_some(level);
        if cx.global::<Self>().saved.zoom != saved {
            cx.global_mut::<Self>().saved.zoom = saved;
            Self::save(cx);
        }
        cx.refresh_windows();
    }

    /// The theme picked: "" for Dark, "onyx", a color theme's id or "custom".
    pub fn theme(cx: &App) -> (String, Option<[u32; 2]>) {
        let saved = &cx.global::<Self>().saved;
        (saved.theme.clone(), saved.custom_theme)
    }

    /// Switches to a theme, and keeps it for next time.
    pub fn set_theme(id: &str, custom: Option<[u32; 2]>, cx: &mut App) {
        let saved = &mut cx.global_mut::<Self>().saved;
        saved.theme = id.to_owned();
        if custom.is_some() {
            saved.custom_theme = custom;
        }
        Self::save(cx);
        Self::apply_theme(cx);
    }

    /// Draws with the saved theme from now on.
    pub fn apply_theme(cx: &mut App) {
        let (id, custom) = Self::theme(cx);
        let colors = crate::theme::Colors::named(&id, custom);
        crate::theme::apply_to_components(&colors, cx);
        cx.set_global(colors);
        cx.refresh_windows();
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

    /// Whether mentions and DMs show desktop notifications.
    pub fn notifications(cx: &App) -> bool {
        !cx.global::<Self>().saved.disable_notifications
    }

    pub fn set_notifications(on: bool, cx: &mut App) {
        cx.global_mut::<Self>().saved.disable_notifications = !on;
        Self::save(cx);
        cx.refresh_windows();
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

    /// How wide a resizable column is.
    pub fn width(column: Column, cx: &App) -> Pixels {
        let range = column.range();
        px(Self::saved_width(column, cx).map_or(range.default, |width| range.clamp(width as f32)))
    }

    fn saved_width(column: Column, cx: &App) -> Option<u32> {
        let saved = &cx.global::<Self>().saved;
        match column {
            Column::Sidebar => saved.sidebar_width,
            Column::SidePanel => saved.side_panel_width,
            Column::Members => saved.member_list_width,
            Column::DmProfile => saved.dm_profile_width,
        }
    }

    /// Resizes a column to `width` on screen, or puts it back to its default
    /// with `None`; `save` once a drag ends rather than on every move. It's
    /// kept at 100% zoom, so it zooms with the rest.
    pub fn set_width(column: Column, width: Option<f32>, save: bool, cx: &mut App) {
        let width = width.map(|width| column.range().clamp(width / zoom::factor()).round() as u32);
        let saved = &mut cx.global_mut::<Self>().saved;
        let slot = match column {
            Column::Sidebar => &mut saved.sidebar_width,
            Column::SidePanel => &mut saved.side_panel_width,
            Column::Members => &mut saved.member_list_width,
            Column::DmProfile => &mut saved.dm_profile_width,
        };
        *slot = width;
        if save {
            Self::save(cx);
        }
    }

    pub fn voice(cx: &App) -> &botcord_core::settings::VoiceSettings {
        &cx.global::<Self>().saved.voice
    }

    /// Changes the Voice & Audio settings; the call picks them up.
    pub fn set_voice(cx: &mut App, change: impl FnOnce(&mut botcord_core::settings::VoiceSettings)) {
        let before = Self::voice(cx).clone();
        change(&mut cx.global_mut::<Self>().saved.voice);
        if *Self::voice(cx) != before {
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
