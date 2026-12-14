//! Logs, and a command line for REST requests and cache lookups.

use std::{rc::Rc, time::Instant};

use botcord_core::{
    devtools::{ConsoleKind, Level, recorder},
    session::{self, RawMethod},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::tz::TimeZone;

use super::{clock, first_lines, mono, pretty_json, small_button, state::lookup, sync_list};
use crate::{session::SessionModel, theme::ActiveColors};

const HELP: &str = "\
Commands:
  GET /users/@me                         send a REST request as the bot
  POST /channels/ID/messages {\"content\":\"hi\"}
                                         a JSON body goes after the path
  PUT, PATCH and DELETE work the same way; anything but GET asks you to
  press Enter twice, as it changes things on Discord.
  cache ID [ID]                          what the cache has for these IDs
  clear                                  empty the console
  help                                   this list

The bot token is added to requests for you and is never shown.
Up and Down go through what you typed before.";

/// Lines of one entry shown before it's cut short.
const MAX_LINES: usize = 300;

pub struct ConsoleTab {
    session: Entity<SessionModel>,
    input: Entity<InputState>,
    list: ListState,
    ids: Rc<Vec<u64>>,
    filter: Entity<InputState>,
    /// A command that changes things, typed once and waiting for a second Enter.
    confirming: Option<String>,
    history: Vec<String>,
    history_at: Option<usize>,
    tz: TimeZone,
    _subscriptions: Vec<Subscription>,
}

impl ConsoleTab {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Type a command, like GET /users/@me, or help")
        });
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder("Filter"));
        let subscriptions =
            vec![
                cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                    match event {
                        InputEvent::PressEnter { .. } => this.submit(window, cx),
                        InputEvent::Change => {
                            let text = this.input.read(cx).value();
                            if this
                                .confirming
                                .as_deref()
                                .is_some_and(|confirming| confirming != text.trim())
                            {
                                this.confirming = None;
                            }
                        }
                        _ => {}
                    }
                }),
                cx.subscribe(&filter, |this, _, event: &InputEvent, cx| {
                    if let InputEvent::Change = event {
                        this.sync(cx);
                    }
                }),
            ];
        let list = ListState::new(0, ListAlignment::Bottom, px(400.));
        list.set_follow_mode(FollowMode::Tail);
        let mut this = Self {
            session,
            input,
            list,
            ids: Rc::default(),
            filter,
            confirming: None,
            history: Vec::new(),
            history_at: None,
            tz: TimeZone::system(),
            _subscriptions: subscriptions,
        };
        if recorder().snapshot().console().is_empty() {
            recorder().console(
                ConsoleKind::Hint,
                "Type help to see what you can do here.".into(),
            );
        }
        this.sync(cx);
        this
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        self.input.update(cx, |input, cx| input.focus(window, cx));
    }

    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let filter = self.filter.read(cx).value().to_lowercase();
        let ids: Vec<u64> = recorder()
            .snapshot()
            .console()
            .iter()
            .filter(|entry| {
                filter.is_empty()
                    || entry.text.to_lowercase().contains(&filter)
                    || matches!(&entry.kind, ConsoleKind::Log { target, .. } if target.contains(&filter))
            })
            .map(|entry| entry.id)
            .collect();
        sync_list(&self.list, &self.ids, &ids);
        self.ids = Rc::new(ids);
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let line = self.input.read(cx).value().trim().to_owned();
        if line.is_empty() {
            return;
        }
        self.history_at = None;
        self.list.set_follow_mode(FollowMode::Tail);

        let mut words = line.splitn(2, char::is_whitespace);
        let command = words.next().unwrap_or_default().to_owned();
        let rest = words.next().unwrap_or_default().trim().to_owned();

        if let Some(method) = RawMethod::parse(&command) {
            if method != RawMethod::Get && self.confirming.as_deref() != Some(line.as_str()) {
                recorder().console(ConsoleKind::Input, line.clone());
                recorder().console(
                    ConsoleKind::Hint,
                    format!("This {} request changes things on Discord as your bot. Press Enter again to send it.", method.name()),
                );
                self.confirming = Some(line);
                return;
            }
            self.confirming = None;
            if method == RawMethod::Get {
                recorder().console(ConsoleKind::Input, line.clone());
            }
            self.remember(line, window, cx);
            self.request(method, &rest, cx);
            return;
        }

        recorder().console(ConsoleKind::Input, line.clone());
        self.remember(line, window, cx);
        match command.to_lowercase().as_str() {
            "help" | "?" => recorder().console(ConsoleKind::Hint, HELP.into()),
            "clear" | "cls" => recorder().clear_console(),
            "cache" => {
                let ids: Result<Vec<u64>, _> =
                    rest.split_whitespace().map(str::parse::<u64>).collect();
                let answer = match ids {
                    Ok(ids) if !ids.is_empty() => match self.session.read(cx).cache() {
                        Some(cache) => {
                            let found = lookup(cache, &ids);
                            if found.is_empty() {
                                Err("The cache has nothing with those IDs.".to_owned())
                            } else {
                                Ok(found
                                    .into_iter()
                                    .map(|(title, json)| format!("{title}\n{json}"))
                                    .collect::<Vec<_>>()
                                    .join("\n\n"))
                            }
                        }
                        None => Err("Not logged in.".to_owned()),
                    },
                    _ => Err("Give one or two IDs, like: cache 123456789012345678".to_owned()),
                };
                match answer {
                    Ok(text) => recorder().console(ConsoleKind::Output { ok: true }, text),
                    Err(text) => recorder().console(ConsoleKind::Output { ok: false }, text),
                }
            }
            _ => recorder().console(
                ConsoleKind::Output { ok: false },
                format!("There's no command called {command}. Type help to see them."),
            ),
        }
    }

    fn remember(&mut self, line: String, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.last() != Some(&line) {
            self.history.push(line);
        }
        self.input
            .update(cx, |input, cx| input.set_value("", window, cx));
    }

    fn request(&mut self, method: RawMethod, rest: &str, cx: &mut Context<Self>) {
        let (path, body) = match rest.split_once(char::is_whitespace) {
            Some((path, body)) => (
                path.to_owned(),
                Some(body.trim().to_owned()).filter(|body| !body.is_empty()),
            ),
            None => (rest.to_owned(), None),
        };
        if path.is_empty() {
            recorder().console(
                ConsoleKind::Output { ok: false },
                format!("Give a path, like: {} /users/@me", method.name()),
            );
            return;
        }
        if let Some(body) = &body
            && let Err(error) = serde_json::from_str::<serde_json::Value>(body)
        {
            recorder().console(
                ConsoleKind::Output { ok: false },
                format!("The body isn't valid JSON: {error}"),
            );
            return;
        }
        let Some(api) = self.session.read(cx).api() else {
            recorder().console(ConsoleKind::Output { ok: false }, "Not logged in.".into());
            return;
        };
        let started = Instant::now();
        let task = session::runtime().spawn(api.raw(method, path, body));
        cx.background_spawn(async move {
            let answer = task.await;
            let elapsed = started.elapsed().as_millis();
            match answer {
                Ok(Ok(response)) => {
                    let ok = response.status < 400;
                    let mut text = format!(
                        "{} {} · {elapsed} ms",
                        response.status,
                        reason(response.status)
                    );
                    if !response.body.is_empty() {
                        text.push('\n');
                        text.push_str(&pretty_json(&response.body));
                    }
                    recorder().console(ConsoleKind::Output { ok }, text);
                }
                Ok(Err(error)) => {
                    recorder().console(ConsoleKind::Output { ok: false }, error.to_string())
                }
                Err(error) => {
                    recorder().console(ConsoleKind::Output { ok: false }, error.to_string())
                }
            }
        })
        .detach();
    }

    fn browse_history(&mut self, older: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.history.is_empty() {
            return;
        }
        let at = match (self.history_at, older) {
            (None, true) => Some(self.history.len() - 1),
            (None, false) => return,
            (Some(at), true) => Some(at.saturating_sub(1)),
            (Some(at), false) if at + 1 < self.history.len() => Some(at + 1),
            (Some(_), false) => None,
        };
        self.history_at = at;
        let text = at.map(|at| self.history[at].clone()).unwrap_or_default();
        self.input
            .update(cx, |input, cx| input.set_value(text, window, cx));
    }
}

impl Render for ConsoleTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let ids = self.ids.clone();
        let tz = self.tz.clone();
        let font = mono(cx);
        let count = ids.len();

        let rows = list(self.list.clone(), move |ix, _window, cx| {
            let Some(id) = ids.get(ix).copied() else {
                return div().into_any_element();
            };
            let snapshot = recorder().snapshot();
            let entries = snapshot.console();
            let Ok(found) = entries.binary_search_by_key(&id, |entry| entry.id) else {
                return div().into_any_element();
            };
            let entry = &entries[found];
            render_entry(entry, &tz, cx).into_any_element()
        })
        .size_full();

        div()
            .size_full()
            .flex()
            .flex_col()
            .font_family(font.clone())
            .child(
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(6.))
                    .border_b_1()
                    .border_color(c.border)
                    .font_family(crate::assets::UI_FONT)
                    .child(
                        div()
                            .w(px(260.))
                            .child(Input::new(&self.filter).cleanable(true)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .text_size(px(12.))
                            .text_color(c.text_muted)
                            .child(format!("{count} lines")),
                    )
                    .child(
                        small_button("console-clear", "Clear", cx)
                            .on_click(|_, _, _| recorder().clear_console()),
                    ),
            )
            .child(div().flex_1().min_h_0().py(px(4.)).child(rows))
            .child(
                div()
                    .id("console-input")
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(8.))
                    .border_t_1()
                    .border_color(c.border)
                    .capture_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                        match event.keystroke.key.as_str() {
                            "up" => {
                                this.browse_history(true, window, cx);
                                cx.stop_propagation();
                            }
                            "down" => {
                                this.browse_history(false, window, cx);
                                cx.stop_propagation();
                            }
                            _ => {}
                        }
                    }))
                    .child(
                        Icon::new(IconName::ChevronRight)
                            .size(px(16.))
                            .text_color(c.accent),
                    )
                    .child(
                        div()
                            .flex_1()
                            .child(Input::new(&self.input).appearance(false)),
                    ),
            )
    }
}

fn render_entry(
    entry: &botcord_core::devtools::ConsoleEntry,
    tz: &TimeZone,
    cx: &App,
) -> impl IntoElement {
    let c = cx.colors();
    let warn: Hsla = rgb(0xe6a23c).into();
    let (badge, color, text_color): (Option<(&str, Hsla)>, Option<String>, Hsla) = match &entry.kind
    {
        ConsoleKind::Log { level, target } => {
            let level_color = match level {
                Level::Error => c.danger,
                Level::Warn => warn,
                Level::Info => c.link,
                Level::Debug | Level::Trace => c.text_muted,
            };
            let text = match level {
                Level::Error => c.danger,
                Level::Warn => warn,
                _ => c.text,
            };
            (
                Some((level.name(), level_color)),
                Some(target.clone()),
                text,
            )
        }
        ConsoleKind::Input => (None, None, c.text),
        ConsoleKind::Output { ok: true } => (None, None, c.text),
        ConsoleKind::Output { ok: false } => (None, None, c.danger),
        ConsoleKind::Hint => (None, None, c.text_muted),
    };
    let background = match &entry.kind {
        ConsoleKind::Log {
            level: Level::Error,
            ..
        } => Some(hsla(356. / 360., 0.8, 0.6, 0.08)),
        ConsoleKind::Log {
            level: Level::Warn, ..
        } => Some(hsla(38. / 360., 0.8, 0.55, 0.07)),
        _ => None,
    };
    let full = entry.text.clone();
    let shown = first_lines(&entry.text, MAX_LINES);
    let copyable = matches!(
        entry.kind,
        ConsoleKind::Output { .. } | ConsoleKind::Log { .. }
    );

    div()
        .id(SharedString::from(format!("console-{}", entry.id)))
        .group("console-row")
        .relative()
        .flex()
        .gap(px(10.))
        .px(px(10.))
        .py(px(3.))
        .text_size(px(12.5))
        .line_height(px(18.))
        .when_some(background, |this, background| this.bg(background))
        .hover(move |style| style.bg(c.message_hover))
        .child(
            div()
                .flex_none()
                .text_color(c.text_muted)
                .child(clock(entry.at, tz)),
        )
        .child(match &entry.kind {
            ConsoleKind::Input => div().flex_none().w(px(44.)).text_color(c.accent).child("›"),
            ConsoleKind::Output { .. } => div()
                .flex_none()
                .w(px(44.))
                .text_color(c.text_muted)
                .child("‹"),
            ConsoleKind::Hint => div()
                .flex_none()
                .w(px(44.))
                .text_color(c.text_muted)
                .child("·"),
            ConsoleKind::Log { .. } => {
                let (name, color) = badge.unwrap_or(("", c.text_muted));
                div()
                    .flex_none()
                    .w(px(44.))
                    .text_color(color)
                    .font_weight(FontWeight::BOLD)
                    .child(name)
            }
        })
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .text_color(text_color)
                .when_some(color, |this, target| {
                    this.child(div().text_color(c.text_muted).child(target))
                })
                .child(div().whitespace_normal().child(shown)),
        )
        .when(copyable, |this| {
            this.child(
                div()
                    .id(SharedString::from(format!("console-copy-{}", entry.id)))
                    .absolute()
                    .top(px(2.))
                    .right(px(8.))
                    .invisible()
                    .group_hover("console-row", |style| style.visible())
                    .p(px(4.))
                    .rounded(px(4.))
                    .bg(c.card)
                    .cursor_pointer()
                    .on_click(move |_, _, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(full.clone()))
                    })
                    .child(
                        Icon::new(IconName::Copy)
                            .size(px(14.))
                            .text_color(c.text_muted),
                    ),
            )
        })
}

/// The usual wording for a status code.
fn reason(status: u16) -> &'static str {
    match status {
        200 => "OK",
        201 => "Created",
        204 => "No Content",
        304 => "Not Modified",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        503 => "Service Unavailable",
        _ => "",
    }
}
