//! The BotCord desktop app. `main.rs` just calls [`run`].

mod assets;
mod code;
mod keybinds;
mod log;
mod lottie;
mod messages;
mod notifications;
mod session;
mod settings;
mod theme;
mod ui;
mod video;
mod soundboard;
mod voice;
mod zoom;

pub use session::SessionSource;

use botcord_core::{APP_ID, APP_NAME};
use gpui_kit::component::{Theme, ThemeMode, TitleBar};
use gpui_kit::*;
use crate::zoom::px;

#[derive(Default)]
pub struct RunOptions {
    /// Use this instead of logging in to Discord, e.g. for recorded events.
    pub session_source: Option<SessionSource>,
    /// Use this instead of connecting to Discord's voice servers.
    pub voice_engine: Option<botcord_voice::SharedEngine>,
}

pub fn run(options: RunOptions) {
    let RunOptions { session_source, voice_engine } = options;
    log::init();

    // Downloads avatars and server icons. A generic user agent, as Discord's
    // CDN doesn't need to know more.
    let http = reqwest_client::ReqwestClient::user_agent(concat!("BotCord/", env!("CARGO_PKG_VERSION")))
        .expect("the user agent is valid");

    gpui_kit::application()
        .with_assets(assets::Assets)
        .with_http_client(std::sync::Arc::new(http))
        .run(move |cx: &mut App| {
            assets::load_fonts(cx);
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            let colors = theme::Colors::dark();
            theme::apply_to_components(&colors, cx);
            cx.set_global(colors);
            settings::AppSettings::load(cx);
            settings::AppSettings::apply_theme(cx);
            if let Some(dir) = botcord_core::config_dir() {
                botcord_voice::spotify_account::init(dir.join("spotify"));
                botcord_core::session::runtime().spawn(botcord_voice::spotify_account::warm());
            }
            code::warm();
            cx.set_global(voice_engine.clone().map_or_else(voice::VoiceEngine::songbird, voice::VoiceEngine));
            ui::devtools::init(cx);

            let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(940.), px(500.))),
                window_decorations: Some(WindowDecorations::Client),
                app_id: Some(APP_ID.into()),
                ..TitleBar::window_options()
            };

            let session_source = session_source.clone();
            // Opened without GPUI Kit's Root: on Linux it surrounds the window
            // with a 20px margin for a drop shadow, which shows up as a black
            // or invisible, unclickable strip on some X11 setups. AppShell
            // draws the window frame itself instead.
            cx.open_window(window_options, move |window, cx| {
                window.set_window_title(APP_NAME);
                cx.new(|cx| ui::AppShell::new(session_source, window, cx))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
