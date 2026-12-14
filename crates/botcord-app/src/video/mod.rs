//! Playing videos and sounds in the app through libmpv, when it's there.

mod mpv;
mod player;

use std::sync::OnceLock;

use gpui_kit::{App, Global};

pub use player::{Options, Player, Update};

/// Whether videos can play in the app: libmpv is installed.
pub fn available() -> bool {
    mpv::api().is_some()
}

/// Whether yt-dlp is installed, which mpv uses to play YouTube and the like.
pub fn can_play_pages() -> bool {
    static FOUND: OnceLock<bool> = OnceLock::new();
    *FOUND.get_or_init(|| {
        std::process::Command::new("yt-dlp")
            .arg("--version")
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    })
}

/// The volume every player starts at, kept as it's changed.
#[derive(Clone, Copy)]
pub struct Volume {
    /// 0 to 100.
    pub level: f64,
    pub muted: bool,
}

impl Global for Volume {}

impl Volume {
    pub fn get(cx: &App) -> Self {
        cx.try_global::<Self>().copied().unwrap_or(Self { level: 100., muted: false })
    }
}
