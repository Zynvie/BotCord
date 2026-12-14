//! The Gateway and API tabs: what was sent and received, newest at the
//! bottom, and the selected one in full on the right.

use std::rc::Rc;

use botcord_core::devtools::{ApiEntry, ApiSource, Direction, GatewayEntry, recorder};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::tz::TimeZone;

use super::{clock, first_lines, mono, pretty_json, small_button, sync_list};
use crate::theme::ActiveColors;

const ROW_HEIGHT: Pixels = px(26.);
/// Lines of a payload shown before it's cut short.
const MAX_LINES: usize = 3000;

/// What the two tabs share: a filtered list and the one picked from it.
struct Picker {
    list: ListState,
    ids: Rc<Vec<u64>>,
    filter: Entity<InputState>,
    selected: Option<u64>,
    /// The selected entry laid out for reading, worked out once.
    detail: Option<(u64, SharedString)>,
}

impl Picker {
    fn new(placeholder: &'static str, window: &mut Window, cx: &mut App) -> Self {
        let list =
            ListState::new(0, ListAlignment::Bottom, px(400.)).with_uniform_item_height(ROW_HEIGHT);
        list.set_follow_mode(FollowMode::Tail);
        Self {
            list,
            ids: Rc::default(),
            filter: cx.new(|cx| InputState::new(window, cx).placeholder(placeholder)),
            selected: None,
            detail: None,
        }
    }

    fn update(&mut self, ids: Vec<u64>) {
        sync_list(&self.list, &self.ids, &ids);
        self.ids = Rc::new(ids);
    }

    fn query(&self, cx: &App) -> String {
        self.filter.read(cx).value().to_lowercase()
    }
}

fn toolbar(
    filter: &Entity<InputState>,
    count: usize,
    noun: &str,
    clear: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
    cx: &App,
) -> impl IntoElement {
    let c = cx.colors();
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(8.))
        .px(px(10.))
        .py(px(6.))
        .border_b_1()
        .border_color(c.border)
        .child(div().w(px(260.)).child(Input::new(filter).cleanable(true)))
        .child(
            div()
                .flex_1()
                .text_size(px(12.))
                .text_color(c.text_muted)
                .child(format!("{count} {noun}")),
        )
        .child(
            small_button(SharedString::from(format!("clear-{noun}")), "Clear", cx).on_click(clear),
        )
}

fn split(rows: impl IntoElement, detail: impl IntoElement, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .child(
            div()
                .w(px(460.))
                .flex_none()
                .h_full()
                .border_r_1()
                .border_color(c.border)
                .child(rows),
        )
        .child(div().flex_1().min_w_0().h_full().child(detail))
}

fn empty_detail(text: &'static str, cx: &App) -> AnyElement {
    let c = cx.colors();
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(13.))
        .text_color(c.text_muted)
        .child(text)
        .into_any_element()
}

fn detail_pane(
    id: &'static str,
    header: AnyElement,
    sections: Vec<(&'static str, SharedString)>,
    copy: String,
    cx: &App,
) -> AnyElement {
    let c = cx.colors();
    let font = mono(cx);
    div()
        .size_full()
        .flex()
        .flex_col()
        .child(
            div()
                .flex_none()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(14.))
                .py(px(10.))
                .border_b_1()
                .border_color(c.border)
                .child(div().flex_1().min_w_0().child(header))
                .child(
                    small_button(SharedString::from(format!("{id}-copy")), "Copy", cx).on_click(
                        move |_, _, cx| {
                            cx.write_to_clipboard(ClipboardItem::new_string(copy.clone()))
                        },
                    ),
                ),
        )
        .child(
            div()
                .id(id)
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .px(px(14.))
                .py(px(10.))
                .flex()
                .flex_col()
                .gap(px(14.))
                .children(sections.into_iter().map(|(title, text)| {
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .when(!title.is_empty(), |this| {
                            this.child(
                                div()
                                    .text_size(px(11.))
                                    .font_weight(FontWeight::BOLD)
                                    .text_color(c.text_muted)
                                    .child(title.to_uppercase()),
                            )
                        })
                        .child(
                            div()
                                .font_family(font.clone())
                                .text_size(px(12.5))
                                .line_height(px(18.))
                                .whitespace_normal()
                                .child(text),
                        )
                })),
        )
        .into_any_element()
}

fn size_text(bytes: usize) -> String {
    if bytes < 1024 {
        format!("{bytes} B")
    } else if bytes < 1024 * 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.)
    } else {
        format!("{:.1} MB", bytes as f64 / (1024. * 1024.))
    }
}

pub struct GatewayTab {
    picker: Picker,
    tz: TimeZone,
    _subscription: Subscription,
}

impl GatewayTab {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let picker = Picker::new("Filter by event, like MESSAGE_CREATE", window, cx);
        let subscription = cx.subscribe(&picker.filter, |this, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                this.sync(cx);
            }
        });
        let mut this = Self {
            picker,
            tz: TimeZone::system(),
            _subscription: subscription,
        };
        this.sync(cx);
        this
    }

    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let query = self.picker.query(cx);
        let ids = recorder()
            .snapshot()
            .gateway()
            .iter()
            .filter(|entry| query.is_empty() || entry.label().to_lowercase().contains(&query))
            .map(|entry| entry.id)
            .collect();
        self.picker.update(ids);
        cx.notify();
    }

    fn select(&mut self, id: u64, cx: &mut Context<Self>) {
        self.picker.selected = Some(id);
        let snapshot = recorder().snapshot();
        let entries = snapshot.gateway();
        self.picker.detail = entries
            .binary_search_by_key(&id, |entry| entry.id)
            .ok()
            .map(|found| {
                (
                    id,
                    first_lines(&pretty_json(&entries[found].json), MAX_LINES).into(),
                )
            });
        cx.notify();
    }
}

impl Render for GatewayTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ids = self.picker.ids.clone();
        let selected = self.picker.selected;
        let tz = self.tz.clone();
        let this = cx.entity().downgrade();
        let font = mono(cx);

        let rows = list(self.picker.list.clone(), move |ix, _, cx| {
            let Some(id) = ids.get(ix).copied() else {
                return div().into_any_element();
            };
            let snapshot = recorder().snapshot();
            let entries = snapshot.gateway();
            let Ok(found) = entries.binary_search_by_key(&id, |entry| entry.id) else {
                return div().into_any_element();
            };
            let this = this.clone();
            gateway_row(&entries[found], selected == Some(id), &tz, font.clone(), cx)
                .on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.select(id, cx)).ok();
                })
                .into_any_element()
        })
        .size_full();

        let detail = self.render_detail(cx);
        let count = self.picker.ids.len();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar(
                &self.picker.filter,
                count,
                "events",
                |_, _, _| recorder().clear_gateway(),
                cx,
            ))
            .child(split(rows, detail, cx))
    }
}

impl GatewayTab {
    fn render_detail(&self, cx: &App) -> AnyElement {
        let c = cx.colors();
        let Some((id, text)) = self.picker.detail.clone() else {
            return empty_detail("Pick an event to see its payload.", cx);
        };
        let snapshot = recorder().snapshot();
        let entries = snapshot.gateway();
        let Ok(found) = entries.binary_search_by_key(&id, |entry| entry.id) else {
            return empty_detail("That event is no longer kept.", cx);
        };
        let entry = &entries[found];
        let mut facts = vec![match entry.direction {
            Direction::Received => "Received".to_owned(),
            Direction::Sent => "Sent".to_owned(),
        }];
        if let Some(op) = entry.op {
            facts.push(format!("op {op}"));
        }
        if let Some(seq) = entry.seq {
            facts.push(format!("seq {seq}"));
        }
        facts.push(size_text(entry.size));
        facts.push(clock(entry.at, &self.tz));

        let header = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(entry.label()),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c.text_muted)
                    .child(facts.join(" · ")),
            )
            .into_any_element();
        detail_pane(
            "gateway-detail",
            header,
            vec![("", text)],
            pretty_json(&entry.json),
            cx,
        )
    }
}

fn gateway_row(
    entry: &GatewayEntry,
    selected: bool,
    tz: &TimeZone,
    font: SharedString,
    cx: &App,
) -> Stateful<Div> {
    let c = cx.colors();
    let (icon, color) = match entry.direction {
        Direction::Received => (IconName::ArrowDownLeft, c.success),
        Direction::Sent => (IconName::ArrowUpRight, c.accent),
    };
    div()
        .id(SharedString::from(format!("gateway-{}", entry.id)))
        .w_full()
        .h(ROW_HEIGHT)
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(12.5))
        .cursor_pointer()
        .when(selected, |this| this.bg(c.selected))
        .when(!selected, |this| this.hover(move |style| style.bg(c.hover)))
        .child(Icon::new(icon).size(px(14.)).text_color(color))
        .child(
            div()
                .flex_none()
                .font_family(font.clone())
                .text_color(c.text_muted)
                .child(clock(entry.at, tz)),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .font_family(font)
                .child(entry.label()),
        )
        .child(
            div()
                .flex_none()
                .text_size(px(11.))
                .text_color(c.text_muted)
                .child(size_text(entry.size)),
        )
}

/// A request laid out for reading.
#[derive(Clone)]
struct ApiDetail {
    id: u64,
    finished: bool,
    sections: Vec<(&'static str, SharedString)>,
    copy: String,
}

pub struct ApiTab {
    picker: Picker,
    tz: TimeZone,
    /// Worked out once per request, and again when it finishes.
    detail: Option<ApiDetail>,
    _subscription: Subscription,
}

impl ApiTab {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let picker = Picker::new("Filter by path or method", window, cx);
        let subscription = cx.subscribe(&picker.filter, |this, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                this.sync(cx);
            }
        });
        let mut this = Self {
            picker,
            tz: TimeZone::system(),
            detail: None,
            _subscription: subscription,
        };
        this.sync(cx);
        this
    }

    pub fn sync(&mut self, cx: &mut Context<Self>) {
        let query = self.picker.query(cx);
        let ids = recorder()
            .snapshot()
            .api()
            .iter()
            .filter(|entry| {
                query.is_empty()
                    || entry.path.to_lowercase().contains(&query)
                    || entry.method.to_lowercase() == query
            })
            .map(|entry| entry.id)
            .collect();
        self.picker.update(ids);
        // A request that was pending may have finished.
        if let Some(id) = self.picker.selected {
            self.select(id, cx);
        }
        cx.notify();
    }

    fn select(&mut self, id: u64, cx: &mut Context<Self>) {
        self.picker.selected = Some(id);
        let snapshot = recorder().snapshot();
        let entries = snapshot.api();
        let stale = self
            .detail
            .as_ref()
            .is_none_or(|detail| detail.id != id || !detail.finished);
        if stale && let Ok(found) = entries.binary_search_by_key(&id, |entry| entry.id) {
            self.detail = Some(api_detail(&entries[found]));
        }
        cx.notify();
    }
}

impl Render for ApiTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ids = self.picker.ids.clone();
        let selected = self.picker.selected;
        let tz = self.tz.clone();
        let this = cx.entity().downgrade();
        let font = mono(cx);

        let rows = list(self.picker.list.clone(), move |ix, _, cx| {
            let Some(id) = ids.get(ix).copied() else {
                return div().into_any_element();
            };
            let snapshot = recorder().snapshot();
            let entries = snapshot.api();
            let Ok(found) = entries.binary_search_by_key(&id, |entry| entry.id) else {
                return div().into_any_element();
            };
            let this = this.clone();
            api_row(&entries[found], selected == Some(id), &tz, font.clone(), cx)
                .on_click(move |_, _, cx| {
                    this.update(cx, |this, cx| this.select(id, cx)).ok();
                })
                .into_any_element()
        })
        .size_full();

        let detail = self.render_detail(cx);
        let count = self.picker.ids.len();
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(toolbar(
                &self.picker.filter,
                count,
                "requests",
                |_, _, _| recorder().clear_api(),
                cx,
            ))
            .child(split(rows, detail, cx))
    }
}

impl ApiTab {
    fn render_detail(&self, cx: &App) -> AnyElement {
        let c = cx.colors();
        let Some(id) = self.picker.selected else {
            return empty_detail(
                "Pick a request to see what was sent and what came back.",
                cx,
            );
        };
        let snapshot = recorder().snapshot();
        let entries = snapshot.api();
        let Ok(found) = entries.binary_search_by_key(&id, |entry| entry.id) else {
            return empty_detail("That request is no longer kept.", cx);
        };
        let entry = &entries[found];

        let mut facts = vec![match entry.source {
            ApiSource::App => "BotCord".to_owned(),
            ApiSource::Console => "Console".to_owned(),
        }];
        match (entry.status, entry.duration) {
            (_, None) => facts.push("Waiting for an answer…".to_owned()),
            (Some(status), Some(duration)) => {
                facts.push(status.to_string());
                facts.push(format!("{} ms", duration.as_millis()));
            }
            (None, Some(duration)) => facts.push(format!("{} ms", duration.as_millis())),
        }
        facts.push(clock(entry.at, &self.tz));

        let header = div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .gap(px(8.))
                    .text_size(px(15.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(
                        div()
                            .text_color(method_color(&entry.method, cx))
                            .child(entry.method.clone()),
                    )
                    .child(div().min_w_0().truncate().child(format!("/{}", entry.path))),
            )
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(c.text_muted)
                    .child(facts.join(" · ")),
            )
            .into_any_element();

        let detail = match &self.detail {
            Some(detail) if detail.id == id && detail.finished == !entry.pending() => {
                detail.clone()
            }
            _ => api_detail(entry),
        };
        detail_pane("api-detail", header, detail.sections, detail.copy, cx)
    }
}

fn api_detail(entry: &ApiEntry) -> ApiDetail {
    let mut sections: Vec<(&'static str, SharedString)> = Vec::new();
    let mut copy = format!("{} /{}", entry.method, entry.path);
    if let Some(body) = &entry.request_body {
        let body = pretty_json(body);
        copy.push_str(&format!("\n\n{body}"));
        sections.push(("Request body", first_lines(&body, MAX_LINES).into()));
    }
    if let Some(error) = &entry.error {
        copy.push_str(&format!("\n\n{error}"));
        sections.push(("Error", error.clone().into()));
    }
    if let Some(body) = &entry.response_body {
        let body = pretty_json(body);
        copy.push_str(&format!("\n\n{body}"));
        sections.push(("Response", first_lines(&body, MAX_LINES).into()));
    }
    if sections.is_empty() && !entry.pending() {
        sections.push(("Response", "No body.".into()));
    }
    ApiDetail {
        id: entry.id,
        finished: !entry.pending(),
        sections,
        copy,
    }
}

fn method_color(method: &str, cx: &App) -> Hsla {
    let c = cx.colors();
    match method {
        "GET" => c.success,
        "POST" => c.link,
        "PUT" | "PATCH" => rgb(0xe6a23c).into(),
        "DELETE" => c.danger,
        _ => c.text_muted,
    }
}

fn api_row(
    entry: &ApiEntry,
    selected: bool,
    tz: &TimeZone,
    font: SharedString,
    cx: &App,
) -> Stateful<Div> {
    let c = cx.colors();
    let (status, status_color) = match (entry.status, entry.error.is_some(), entry.pending()) {
        (_, _, true) => ("…".to_owned(), c.text_muted),
        (Some(status), _, _) if status < 400 => (status.to_string(), c.success),
        (Some(status), _, _) => (status.to_string(), c.danger),
        (None, true, _) => ("ERR".to_owned(), c.danger),
        (None, false, _) => ("—".to_owned(), c.text_muted),
    };
    div()
        .id(SharedString::from(format!("api-{}", entry.id)))
        .w_full()
        .h(ROW_HEIGHT)
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
        .text_size(px(12.5))
        .font_family(font.clone())
        .cursor_pointer()
        .when(selected, |this| this.bg(c.selected))
        .when(!selected, |this| this.hover(move |style| style.bg(c.hover)))
        .child(
            div()
                .flex_none()
                .text_color(c.text_muted)
                .child(clock(entry.at, tz)),
        )
        .child(
            div()
                .flex_none()
                .w(px(52.))
                .text_color(method_color(&entry.method, cx))
                .child(entry.method.clone()),
        )
        .child(
            div()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(entry.path.clone()),
        )
        .when(entry.source == ApiSource::Console, |this| {
            this.child(
                Icon::new(IconName::SquareTerminal)
                    .size(px(13.))
                    .text_color(c.text_muted),
            )
        })
        .child(
            div()
                .flex_none()
                .w(px(32.))
                .text_color(status_color)
                .child(status),
        )
        .child(
            div()
                .flex_none()
                .w(px(56.))
                .flex()
                .justify_end()
                .text_color(c.text_muted)
                .child(
                    entry
                        .duration
                        .map(|duration| format!("{} ms", duration.as_millis()))
                        .unwrap_or_default(),
                ),
        )
}
