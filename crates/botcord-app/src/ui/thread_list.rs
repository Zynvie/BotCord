//! The list of a channel's threads, under the chat header's threads
//! button: active ones from the cache, then archived ones from the API.

use std::time::{Duration, Instant};

use botcord_core::{
    guilds,
    messages::{self, Body},
    threads::{self, Thread},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Escape, Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use jiff::tz::TimeZone;
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, MessageMarker},
};

use super::{chat::{look, written_out}, scroll_list::ScrollList, tooltip::{Tooltip, TooltipExt as _}};
use crate::{
    session::{Archived, SessionModel},
    theme::ActiveColors,
};

pub struct ThreadList {
    session: Entity<SessionModel>,
    /// The channel whose threads are shown, while open.
    channel: Option<Id<ChannelMarker>>,
    search: Entity<InputState>,
    /// When a click outside closed it, so the same click on the threads
    /// button doesn't open it again.
    closed_at: Option<Instant>,
    _subscriptions: Vec<Subscription>,
}

impl ThreadList {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search threads"));
        let subscriptions = vec![
            cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            }),
            cx.observe(&session, |this, session, cx| {
                // Another channel, or a thread opened from the list.
                let model = session.read(cx);
                if this.channel.is_some() && (model.home || model.selected_channel() != this.channel) {
                    this.channel = None;
                }
                cx.notify();
            }),
            cx.observe(&session.read(cx).messages.clone(), |this, _, cx| {
                if this.channel.is_some() {
                    cx.notify();
                }
            }),
        ];
        Self { session, channel: None, search, closed_at: None, _subscriptions: subscriptions }
    }

    pub fn is_open(&self) -> bool {
        self.channel.is_some()
    }

    pub fn toggle(&mut self, channel: Id<ChannelMarker>, window: &mut Window, cx: &mut Context<Self>) {
        let just_closed = self.closed_at.is_some_and(|at| at.elapsed() < Duration::from_millis(250));
        if self.channel.is_some() || just_closed {
            self.close(cx);
            return;
        }
        self.channel = Some(channel);
        self.session.update(cx, |session, cx| session.load_archived(channel, cx));
        self.search.update(cx, |search, cx| {
            search.set_value("", window, cx);
            search.focus(window, cx);
        });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.channel.take().is_some() {
            self.closed_at = Some(Instant::now());
            cx.notify();
        }
    }
}

impl Render for ThreadList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let Some(channel) = self.channel else { return div().into_any_element() };
        let query = self.search.read(cx).value().trim().to_lowercase();
        let matches = |thread: &Thread| query.is_empty() || thread.name.to_lowercase().contains(&query);
        let model = self.session.read(cx);
        let active: Vec<Thread> = match (model.cache(), model.selected_guild) {
            (Some(cache), Some(guild)) => threads::active_threads(cache, guild, channel).into_iter().filter(|thread| matches(thread)).collect(),
            _ => Vec::new(),
        };
        let (archived, archived_note): (Vec<Thread>, Option<SharedString>) = match model.archived.get(&channel) {
            Some(Archived::Loaded(list)) => (
                list.iter().filter(|thread| matches(thread) && !active.iter().any(|known| known.id == thread.id)).cloned().collect(),
                None,
            ),
            Some(Archived::Failed(error)) => (Vec::new(), Some(format!("Couldn't load older threads: {error}").into())),
            Some(Archived::Loading) | None => (Vec::new(), Some("Loading older threads…".into())),
        };
        let can_start = model.viewer().zip(model.cache()).is_some_and(|(viewer, cache)| guilds::can_start_threads(cache, channel, viewer));

        // Each row shows the thread's newest message.
        let store = model.messages.clone();
        let last_ids: Vec<_> = active
            .iter()
            .chain(&archived)
            .map(|thread| (thread.id, model.cache().and_then(|cache| cache.channel(thread.id)?.last_message_id).map(|id| id.cast::<MessageMarker>())))
            .collect();
        let previews: Vec<_> = last_ids
            .into_iter()
            .map(|(thread, last)| {
                let fetched = last.and_then(|last| store.update(cx, |store, cx| store.preview(thread, last, cx)));
                fetched.or_else(|| store.read(cx).latest(thread))
            })
            .collect();
        let mut previews = previews.into_iter();

        let section = |text: String| div().px_4().pt_3().pb_1().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text_muted).child(text);
        let active_count = active.len();
        let active_rows: Vec<_> = active.iter().map(|thread| self.row(thread, previews.next().flatten(), cx).into_any_element()).collect();
        let archived_rows: Vec<_> = archived.iter().map(|thread| self.row(thread, previews.next().flatten(), cx).into_any_element()).collect();
        let empty = active_rows.is_empty() && archived_rows.is_empty() && archived_note.is_none();

        let header = div()
            .h(px(52.))
            .flex_none()
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(c.border)
            .child(Icon::new(IconName::MessagesSquare).size(px(20.)))
            .child(div().flex_none().font_weight(FontWeight::BOLD).child("Threads"))
            .child(div().flex_none().w(px(1.)).h(px(20.)).bg(c.border))
            .child(div().flex_1().min_w_0().child(Input::new(&self.search).cleanable(true).prefix(Icon::new(IconName::Search).size(px(14.)).text_color(c.text_muted))))
            .when(can_start, |this| {
                let session = self.session.clone();
                this.child(
                    div()
                        .id("start-thread")
                        .flex_none()
                        .h(px(28.))
                        .px_2()
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .bg(c.accent)
                        .text_color(white())
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .cursor_pointer()
                        .child("Create")
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.close(cx);
                            session.update(cx, |session, cx| session.start_new_thread(channel, None, String::new(), cx));
                        })),
                )
            })
            .child(
                div()
                    .id("close-threads")
                    .flex_none()
                    .cursor_pointer()
                    .text_color(c.text_muted)
                    .hover(|style| style.text_color(c.text))
                    .child(Icon::new(IconName::X).size(px(18.)))
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                    .with_tooltip("close-threads-tip", Tooltip::text("Close")),
            );

        div()
            .id("thread-list")
            .absolute()
            .top(px(52.))
            .right(px(12.))
            .w(px(440.))
            .h(px(520.))
            .flex()
            .flex_col()
            .rounded(px(10.))
            .bg(c.sidebar)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close(cx)))
            .on_action(cx.listener(|this, _: &Escape, _, cx| this.close(cx)))
            .child(header)
            .child(
                div().flex_1().min_h_0().child(ScrollList::new(
                    "thread-list-rows",
                    div()
                        .pb_3()
                        .when(!active_rows.is_empty(), |this| {
                            let noun = if active_count == 1 { "thread" } else { "threads" };
                            this.child(section(format!("{active_count} active {noun}"))).child(div().px_2().flex().flex_col().gap_1().children(active_rows))
                        })
                        .when(!archived_rows.is_empty(), |this| {
                            this.child(section("Older threads".into())).child(div().px_2().flex().flex_col().gap_1().children(archived_rows))
                        })
                        .when_some(archived_note, |this, note| this.child(div().px_4().pt_3().text_size(px(13.)).text_color(c.text_muted).child(note)))
                        .when(empty, |this| {
                            let text = if query.is_empty() { "There are no threads here yet." } else { "No threads match." };
                            this.child(div().px_4().pt_6().flex().justify_center().text_color(c.text_muted).child(text))
                        })
                        .child(
                            div()
                                .px_4()
                                .pt_3()
                                .text_size(px(12.))
                                .text_color(c.text_muted)
                                .child("Private threads only show if the bot is in them."),
                        ),
                )),
            )
            .into_any_element()
    }
}

impl ThreadList {
    fn row(&self, thread: &Thread, last: Option<std::rc::Rc<botcord_core::messages::ChatMessage>>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let model = self.session.read(cx);
        let joined = model.joined_threads.contains(&thread.id);
        let guild = model.selected_guild;
        let now = messages::now_micros();
        let latest = last.map(|message| {
            let look = look(&message.author, guild, &self.session, cx);
            let text = match &message.body {
                Body::Text(text) => written_out(&botcord_core::markdown::plain(text), &message.mentions, guild, &self.session, now, &TimeZone::system(), cx)
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join(" "),
                Body::System(text) => text.clone(),
            };
            div()
                .flex()
                .gap_2()
                .min_w_0()
                .text_size(px(14.))
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(look.color.unwrap_or(c.text)).child(look.name))
                .child(div().min_w_0().truncate().text_color(c.text_muted).child(text))
        });
        let noun = if thread.message_count == 1 { "Message" } else { "Messages" };
        let (session, id) = (self.session.clone(), thread.id);
        div()
            .id(("thread-row", thread.id.get()))
            .px_3()
            .py_2()
            .flex()
            .flex_col()
            .gap(px(2.))
            .rounded(px(8.))
            .bg(c.card)
            .cursor_pointer()
            .hover(|style| style.bg(c.hover))
            .on_click(cx.listener(move |this, _, _, cx| {
                this.close(cx);
                session.update(cx, |session, cx| session.open_thread(id, cx));
            }))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .when(thread.private, |this| this.child(Icon::new(IconName::Lock).size(px(14.)).text_color(c.text_muted)))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child(thread.name.clone()))
                    .when(joined && !thread.archived, |this| this.child(div().flex_none().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.success).child("Joined")))
                    .when(thread.archived, |this| {
                        this.child(div().flex_none().h(px(18.)).px_1().flex().items_center().rounded(px(4.)).border_1().border_color(c.border).text_color(c.text_muted).text_size(px(11.)).font_weight(FontWeight::BOLD).child("ARCHIVED"))
                    }),
            )
            .children(latest)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_1()
                    .text_size(px(12.))
                    .text_color(c.text_muted)
                    .child(Icon::new(IconName::MessageCircle).size(px(12.)))
                    .child(format!("{} {noun} · {}", thread.message_count, messages::format_ago(thread.active_at(), now))),
            )
    }
}
