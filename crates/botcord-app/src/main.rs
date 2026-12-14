mod assets;
mod session;
mod theme;
mod ui;

use botcord_core::{APP_ID, APP_NAME};
use gpui_kit::component::{Theme, ThemeMode, TitleBar};
use gpui_kit::*;
use tracing_subscriber::EnvFilter;

fn main() {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("warn,botcord=info")),
        )
        .init();

    gpui_kit::application()
        .with_assets(assets::Assets)
        .run(|cx: &mut App| {
            gpui_kit::init(cx);
            Theme::change(ThemeMode::Dark, None, cx);
            let colors = theme::Colors::dark();
            theme::apply_to_components(&colors, cx);
            cx.set_global(colors);

            let bounds = Bounds::centered(None, size(px(1280.), px(800.)), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                window_min_size: Some(size(px(940.), px(500.))),
                window_decorations: Some(WindowDecorations::Client),
                app_id: Some(APP_ID.into()),
                ..TitleBar::window_options()
            };

            gpui_kit::open_window(options, cx, |window, cx| {
                window.set_window_title(APP_NAME);
                cx.new(|cx| ui::AppShell::new(window, cx))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
