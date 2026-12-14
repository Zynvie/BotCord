//! DevTools: a window of its own with a console, the raw gateway traffic,
//! REST calls, the cache and performance numbers. Only while developer mode
//! is on, which development builds always are.

mod console;
mod lists;
mod state;

use std::time::{Duration, Instant};

use botcord_core::{APP_ID, devtools::recorder};
use gpui_kit::component::{ActiveTheme as _, TitleBar, window_border, window_corner_radii};
use gpui_kit::*;
use jiff::{Timestamp, tz::TimeZone};

use crate::{session::SessionModel, settings::AppSettings, theme::ActiveColors};

actions!(botcord, [ToggleDevTools]);

/// F12 and Ctrl+Shift+I open DevTools from anywhere in the app.
pub fn init(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("f12", ToggleDevTools, None),
        KeyBinding::new("ctrl-shift-i", ToggleDevTools, None),
    ]);
    cx.on_action(|_: &ToggleDevTools, cx| open(cx));
    cx.set_global(Host {
        session: None,
        window: None,
    });
    recorder().set_enabled(AppSettings::developer_mode(cx));
}

struct Host {
    session: Option<Entity<SessionModel>>,
    window: Option<WindowHandle<DevTools>>,
}

impl Global for Host {}

/// The session DevTools looks at.
pub fn set_session(session: Entity<SessionModel>, cx: &mut App) {
    cx.global_mut::<Host>().session = Some(session);
}

/// Opens the DevTools window, or brings it to the front.
pub fn open(cx: &mut App) {
    if !AppSettings::developer_mode(cx) {
        return;
    }
    let Host { session, window } = cx.global::<Host>();
    let (session, window) = (session.clone(), *window);
    // Looked up rather than updated: from inside its own key handling the
    // window can't be updated, and that isn't a reason to open another.
    if let Some(handle) = window
        && cx
            .windows()
            .iter()
            .any(|open| open.window_id() == handle.window_id())
    {
        handle
            .update(cx, |_, window, _| window.activate_window())
            .ok();
        return;
    }
    let Some(session) = session else { return };

    let bounds = Bounds::centered(None, size(px(1100.), px(720.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(720.), px(420.))),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(APP_ID.into()),
        ..TitleBar::window_options()
    };
    let opening = cx.open_window(options, |window, cx| {
        window.set_window_title("BotCord DevTools");
        cx.new(|cx| DevTools::new(session, window, cx))
    });
    cx.spawn(async move |cx| match opening.await {
        Ok(handle) => cx.update(|cx| cx.global_mut::<Host>().window = Some(handle)),
        Err(error) => tracing::warn!(%error, "could not open DevTools"),
    })
    .detach();
}

/// Starts or stops recording, and closes DevTools once it's turned off.
pub fn developer_mode_changed(cx: &mut App) {
    let on = AppSettings::developer_mode(cx);
    recorder().set_enabled(on);
    if !on && let Some(handle) = cx.global_mut::<Host>().window.take() {
        handle
            .update(cx, |_, window, _| window.remove_window())
            .ok();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Console,
    Gateway,
    Api,
    State,
    Performance,
}

impl Tab {
    const ALL: [Self; 5] = [
        Self::Console,
        Self::Gateway,
        Self::Api,
        Self::State,
        Self::Performance,
    ];

    fn title(self) -> &'static str {
        match self {
            Self::Console => "Console",
            Self::Gateway => "Gateway",
            Self::Api => "API",
            Self::State => "State",
            Self::Performance => "Performance",
        }
    }
}

pub struct DevTools {
    tab: Tab,
    seen_version: u64,
    last_tick: Instant,
    console: Entity<console::ConsoleTab>,
    gateway: Entity<lists::GatewayTab>,
    api: Entity<lists::ApiTab>,
    state: Entity<state::StateTab>,
    performance: Entity<state::PerformanceTab>,
    _poll: Task<()>,
}

impl DevTools {
    fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let console = cx.new(|cx| console::ConsoleTab::new(session.clone(), window, cx));
        let gateway = cx.new(|cx| lists::GatewayTab::new(window, cx));
        let api = cx.new(|cx| lists::ApiTab::new(window, cx));
        let state = cx.new(|cx| state::StateTab::new(session.clone(), window, cx));
        let performance = cx.new(|_| state::PerformanceTab::new(session.clone()));
        console.update(cx, |console, cx| console.focus(window, cx));

        // Whatever is recorded arrives from other threads; look for it a few
        // times a second instead of redrawing for every gateway event.
        let poll = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(200))
                    .await;
                if this.update(cx, |this, cx| this.poll(cx)).is_err() {
                    break;
                }
            }
        });

        let mut this = Self {
            tab: Tab::Console,
            seen_version: u64::MAX,
            last_tick: Instant::now(),
            console,
            gateway,
            api,
            state,
            performance,
            _poll: poll,
        };
        this.poll(cx);
        this
    }

    fn poll(&mut self, cx: &mut Context<Self>) {
        let version = recorder().version();
        if version != self.seen_version {
            self.seen_version = version;
            self.console.update(cx, |tab, cx| tab.sync(cx));
            self.gateway.update(cx, |tab, cx| tab.sync(cx));
            self.api.update(cx, |tab, cx| tab.sync(cx));
        }
        if self.last_tick.elapsed() >= Duration::from_secs(1) {
            self.last_tick = Instant::now();
            self.performance.update(cx, |tab, cx| tab.tick(cx));
            if self.tab == Tab::State {
                self.state.update(cx, |_, cx| cx.notify());
            }
        }
    }
}

impl Render for DevTools {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let radii = window_corner_radii(window, cx);
        window.set_rem_size(cx.theme().font_size);

        let tabs = Tab::ALL.into_iter().map(|tab| {
            let selected = self.tab == tab;
            div()
                .id(SharedString::from(format!("devtools-tab-{}", tab.title())))
                .px(px(12.))
                .h_full()
                .flex()
                .items_center()
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if selected { c.text } else { c.text_muted })
                .border_b_2()
                .border_color(if selected {
                    c.accent
                } else {
                    transparent_black()
                })
                .hover(move |style| style.text_color(c.text))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.tab = tab;
                    if tab == Tab::Console {
                        this.console
                            .update(cx, |console, cx| console.focus(window, cx));
                    }
                    cx.notify();
                }))
                .child(tab.title())
        });

        let body = match self.tab {
            Tab::Console => self.console.clone().into_any_element(),
            Tab::Gateway => self.gateway.clone().into_any_element(),
            Tab::Api => self.api.clone().into_any_element(),
            Tab::State => self.state.clone().into_any_element(),
            Tab::Performance => self.performance.clone().into_any_element(),
        };

        window_border().shadow_size(px(0.)).child(
            div()
                .size_full()
                .flex()
                .flex_col()
                // The same keys that open DevTools close it, like in a browser.
                .on_action(|_: &ToggleDevTools, window, _| window.remove_window())
                .bg(c.chat)
                .rounded_tl(radii.top_left)
                .rounded_tr(radii.top_right)
                .rounded_bl(radii.bottom_left)
                .rounded_br(radii.bottom_right)
                .font_family(crate::assets::UI_FONT)
                .text_color(c.text)
                .text_size(px(14.))
                .child(super::title_bar::TitleBar::new("BotCord DevTools"))
                .child(
                    div()
                        .h(px(38.))
                        .flex_none()
                        .flex()
                        .px(px(8.))
                        .bg(c.base)
                        .border_b_1()
                        .border_color(c.border)
                        .children(tabs),
                )
                .child(div().flex_1().min_h_0().child(body)),
        )
    }
}

/// `12:34:56.789` in local time.
fn clock(at: Timestamp, tz: &TimeZone) -> String {
    at.to_zoned(tz.clone()).strftime("%H:%M:%S%.3f").to_string()
}

/// The monospace font the theme found on this machine.
fn mono(cx: &App) -> SharedString {
    cx.theme().mono_font_family.clone()
}

/// JSON laid out for reading, or the text as it was if it isn't JSON.
fn pretty_json(text: &str) -> String {
    match serde_json::from_str::<serde_json::Value>(text) {
        Ok(value) => serde_json::to_string_pretty(&value).unwrap_or_else(|_| text.to_owned()),
        Err(_) => text.to_owned(),
    }
}

/// At most `max` lines of `text`, saying how many were left out.
fn first_lines(text: &str, max: usize) -> String {
    let mut lines = text.lines();
    let shown: Vec<&str> = lines.by_ref().take(max).collect();
    let rest = lines.count();
    let mut out = shown.join("\n");
    if rest > 0 {
        out.push_str(&format!("\n… {rest} more lines. Copy it to see them all."));
    }
    out
}

fn small_button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    cx: &App,
) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id(id)
        .flex_none()
        .h(px(26.))
        .px(px(10.))
        .rounded(px(4.))
        .bg(c.selected)
        .hover(|style| style.bg(rgb(0x3a3a43)))
        .cursor_pointer()
        .flex()
        .items_center()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .child(label.into())
}

/// Keeps a list's rows in step with the entries it shows, without
/// re-measuring the ones it already had.
fn sync_list(list: &ListState, old: &[u64], new: &[u64]) {
    let dropped = match new.first() {
        Some(first) => old.iter().position(|id| id == first),
        None => None,
    };
    match dropped {
        Some(dropped)
            if old.len() - dropped <= new.len() && old[dropped..] == new[..old.len() - dropped] =>
        {
            if dropped > 0 {
                list.splice(0..dropped, 0);
            }
            let kept = old.len() - dropped;
            if new.len() > kept {
                list.splice(kept..kept, new.len() - kept);
            }
        }
        _ => list.reset(new.len()),
    }
}

#[cfg(test)]
mod tests {
    use super::{first_lines, pretty_json, sync_list};
    use gpui_kit::{ListAlignment, ListState, px};

    #[test]
    fn cuts_long_text_to_lines() {
        assert_eq!(first_lines("a\nb\nc", 5), "a\nb\nc");
        assert_eq!(
            first_lines("a\nb\nc", 2),
            "a\nb\n… 1 more lines. Copy it to see them all."
        );
    }

    #[test]
    fn lays_out_json() {
        assert_eq!(pretty_json(r#"{"a":1}"#), "{\n  \"a\": 1\n}");
        assert_eq!(pretty_json("not json"), "not json");
    }

    #[test]
    fn follows_appended_and_dropped_rows() {
        let list = ListState::new(3, ListAlignment::Top, px(100.));
        sync_list(&list, &[1, 2, 3], &[2, 3, 4, 5]);
        assert_eq!(list.item_count(), 4);
        sync_list(&list, &[2, 3, 4, 5], &[9]);
        assert_eq!(list.item_count(), 1);
        sync_list(&list, &[9], &[]);
        assert_eq!(list.item_count(), 0);
    }
}
