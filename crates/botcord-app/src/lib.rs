//! The BotCord desktop app. `main.rs` just calls [`run`].

mod assets;
mod session;
mod theme;
mod ui;

pub use session::SessionSource;

use botcord_core::{APP_ID, APP_NAME};
use gpui_kit::component::{Theme, ThemeMode, TitleBar};
use gpui_kit::*;
use tracing_subscriber::EnvFilter;

#[derive(Default)]
pub struct RunOptions {
    /// Use this instead of logging in to Discord, e.g. for recorded events.
    pub session_source: Option<SessionSource>,
}

pub fn run(options: RunOptions) {
    let RunOptions { session_source } = options;
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn,botcord=info,gpui::text_system=error,gpui_component::theme::mono_font=error")),
        )
        .init();

    gpui_kit::application()
        .with_assets(assets::Assets)
        .run(move |cx: &mut App| {
            assets::load_fonts(cx);
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            let colors = theme::Colors::dark();
            theme::apply_to_components(&colors, cx);
            cx.set_global(colors);

            let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
            let window_options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(940.), px(500.))),
                window_decorations: Some(WindowDecorations::Client),
                app_id: Some(APP_ID.into()),
                // The window border draws a soft shadow around the window on
                // Linux, which needs a transparent window or X11 paints it black.
                window_background: if cfg!(target_os = "linux") {
                    WindowBackgroundAppearance::Transparent
                } else {
                    WindowBackgroundAppearance::Opaque
                },
                ..TitleBar::window_options()
            };

            let session_source = session_source.clone();
            gpui_kit::open_window(window_options, cx, move |window, cx| {
                window.set_window_title(APP_NAME);
                cx.new(|cx| ui::AppShell::new(session_source, window, cx))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
