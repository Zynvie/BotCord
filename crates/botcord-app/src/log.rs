//! Logging: to the terminal, and into DevTools' console while developer
//! mode records.

use std::fmt::Write as _;

use botcord_core::devtools::{Level, recorder};
use tracing::{Event, Subscriber, field::Field};
use tracing_subscriber::{EnvFilter, Layer, layer::Context, prelude::*};

pub fn init() {
    let filter = EnvFilter::try_from_default_env().unwrap_or_else(|_| {
        EnvFilter::new("warn,botcord=info,gpui::text_system=error,gpui_component::theme::mono_font=error,symphonia_bundle_mp3=error,symphonia_core=error")
    });
    // librespot logs Spotify logins and tokens at its quieter levels; those
    // are secrets, so they're never logged whatever RUST_LOG says.
    let filter = ["librespot_oauth=off", "librespot_core=info"].into_iter().filter_map(|directive| directive.parse().ok()).fold(filter, EnvFilter::add_directive);
    tracing_subscriber::registry()
        .with(filter)
        .with(tracing_subscriber::fmt::layer())
        .with(DevToolsLayer)
        .init();
}

/// Copies log lines that pass the filter into DevTools.
struct DevToolsLayer;

impl<S: Subscriber> Layer<S> for DevToolsLayer {
    fn on_event(&self, event: &Event<'_>, _: Context<'_, S>) {
        if !recorder().is_enabled() {
            return;
        }
        let metadata = event.metadata();
        let level = match *metadata.level() {
            tracing::Level::ERROR => Level::Error,
            tracing::Level::WARN => Level::Warn,
            tracing::Level::INFO => Level::Info,
            tracing::Level::DEBUG => Level::Debug,
            tracing::Level::TRACE => Level::Trace,
        };
        let mut text = Text::default();
        event.record(&mut text);
        recorder().log(level, metadata.target(), text.0);
    }
}

/// The message first, then the other fields as `name=value`.
#[derive(Default)]
struct Text(String);

impl tracing::field::Visit for Text {
    fn record_debug(&mut self, field: &Field, value: &dyn std::fmt::Debug) {
        if field.name() == "message" {
            let fields = std::mem::take(&mut self.0);
            let _ = write!(self.0, "{value:?}");
            if !fields.is_empty() {
                self.0.push(' ');
                self.0.push_str(&fields);
            }
        } else {
            if !self.0.is_empty() {
                self.0.push(' ');
            }
            let _ = write!(self.0, "{}={value:?}", field.name());
        }
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        if field.name() == "message" {
            self.record_debug(field, &format_args!("{value}"));
        } else {
            if !self.0.is_empty() {
                self.0.push(' ');
            }
            let _ = write!(self.0, "{}={value}", field.name());
        }
    }
}
