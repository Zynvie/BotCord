//! Pinned messages, under the chat header's pin button: newest pin first,
//! each with a button to jump to it and, where the bot may, to unpin it.

use std::{
    rc::Rc,
    time::{Duration, Instant},
};

use botcord_core::{
    guilds,
    messages::{self, Body, ChatMessage},
    session::{self, ApiError},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::Escape;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use jiff::tz::TimeZone;
use twilight_model::{
    channel::message::PinsListing,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, MessageMarker},
    },
};

use super::{
    avatar::Avatar,
    chat::{look, written_out},
    scroll_list::ScrollList,
    tooltip::{Tooltip, TooltipExt as _},
};
use crate::{
    messages::HistoryChanged,
    session::SessionModel,
    theme::ActiveColors,
};

/// Asks the chat to jump to a pinned message.
pub struct JumpToPin(pub Id<ChannelMarker>, pub Id<MessageMarker>);

enum Pins {
    Loading,
    Loaded {
        messages: Vec<Rc<ChatMessage>>,
        /// When the oldest one shown was pinned, in Unix seconds, to load
        /// the ones before it.
        oldest_pin: Option<i64>,
        more: bool,
        loading_more: bool,
    },
    Failed(SharedString),
}

pub struct PinsList {
    session: Entity<SessionModel>,
    /// The channel whose pins are shown, while open.
    channel: Option<Id<ChannelMarker>>,
    guild: Option<Id<GuildMarker>>,
    pins: Pins,
    /// Bumped on every fetch, so a late answer for an older one is dropped.
    generation: u64,
    /// When a click outside closed it, so the same click on the pin button
    /// doesn't open it again.
    closed_at: Option<Instant>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<JumpToPin> for PinsList {}

impl PinsList {
    pub fn new(session: Entity<SessionModel>, cx: &mut Context<Self>) -> Self {
        let store = session.read(cx).messages.clone();
        let subscriptions = vec![
            cx.observe(&session, |this, session, cx| {
                let model = session.read(cx);
                let open = if model.open_thread.is_some() && this.channel == model.open_thread { this.channel } else { model.selected_channel() };
                if this.channel.is_some() && open != this.channel {
                    this.channel = None;
                    cx.notify();
                }
            }),
            // A message pinned or unpinned while it's open.
            cx.subscribe(&store, |this, store, HistoryChanged(channel), cx| {
                if this.channel != Some(*channel) {
                    return;
                }
                let Pins::Loaded { messages, .. } = &this.pins else { return };
                let Some(history) = store.read(cx).history(*channel) else { return };
                let changed = history.messages.iter().any(|message| {
                    let listed = messages.iter().any(|pinned| pinned.id == message.id);
                    listed != message.pinned
                });
                if changed {
                    this.fetch(false, cx);
                }
            }),
        ];
        Self { session, channel: None, guild: None, pins: Pins::Loading, generation: 0, closed_at: None, _subscriptions: subscriptions }
    }

    pub fn is_open(&self) -> bool {
        self.channel.is_some()
    }

    pub fn toggle(&mut self, channel: Id<ChannelMarker>, guild: Option<Id<GuildMarker>>, cx: &mut Context<Self>) {
        let just_closed = self.closed_at.is_some_and(|at| at.elapsed() < Duration::from_millis(250));
        if self.channel.is_some() || just_closed {
            self.close(cx);
            return;
        }
        self.channel = Some(channel);
        self.guild = guild;
        self.pins = Pins::Loading;
        self.fetch(false, cx);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.channel.take().is_some() {
            self.closed_at = Some(Instant::now());
            cx.notify();
        }
    }

    /// Fetches the newest pins, or with `more` the ones after those shown.
    fn fetch(&mut self, more: bool, cx: &mut Context<Self>) {
        let (Some(channel), Some(api)) = (self.channel, self.session.read(cx).api()) else { return };
        let before = match &mut self.pins {
            Pins::Loaded { oldest_pin, loading_more, more: has_more, .. } if more => {
                if *loading_more || !*has_more {
                    return;
                }
                *loading_more = true;
                *oldest_pin
            }
            _ => None,
        };
        self.generation += 1;
        let generation = self.generation;
        let request = session::runtime().spawn(api.pins(channel, before));
        cx.spawn(async move |this, cx| {
            let result = request.await.unwrap_or_else(|error| Err(ApiError::Network(error.to_string())));
            this.update(cx, |this, cx| {
                if this.generation == generation && this.channel == Some(channel) {
                    this.fetched(more, result, cx);
                }
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn fetched(&mut self, more: bool, result: Result<PinsListing, ApiError>, cx: &mut Context<Self>) {
        match result {
            Ok(listing) => {
                let oldest = listing.items.last().map(|pin| pin.pinned_at.as_secs());
                let page: Vec<_> = listing.items.iter().map(|pin| Rc::new(ChatMessage::from_message(&pin.message))).collect();
                match &mut self.pins {
                    Pins::Loaded { messages, oldest_pin, more: has_more, loading_more } if more => {
                        messages.extend(page);
                        *oldest_pin = oldest.or(*oldest_pin);
                        *has_more = listing.has_more;
                        *loading_more = false;
                    }
                    _ => self.pins = Pins::Loaded { messages: page, oldest_pin: oldest, more: listing.has_more, loading_more: false },
                }
            }
            Err(error) => {
                let text = match error {
                    ApiError::Forbidden => "The bot can't read this channel's pins.".to_owned(),
                    error => format!("Couldn't load pinned messages: {error}"),
                };
                self.pins = Pins::Failed(text.into());
            }
        }
        cx.notify();
    }

    /// Whether the bot may unpin messages here.
    fn can_unpin(&self, channel: Id<ChannelMarker>, cx: &App) -> bool {
        let model = self.session.read(cx);
        self.guild.is_none() || model.viewer().zip(model.cache()).is_some_and(|(viewer, cache)| guilds::can_manage_messages(cache, channel, viewer))
    }

    fn unpin(&mut self, message: Id<MessageMarker>, cx: &mut Context<Self>) {
        let Some(channel) = self.channel else { return };
        if let Pins::Loaded { messages, .. } = &mut self.pins {
            messages.retain(|pinned| pinned.id != message);
        }
        let store = self.session.read(cx).messages.clone();
        store.update(cx, |store, cx| store.pin(channel, message, false, cx));
        cx.notify();
    }
}

impl Render for PinsList {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let Some(channel) = self.channel else { return div().into_any_element() };
        let can_unpin = self.can_unpin(channel, cx);
        let (rows, note, footer): (Vec<AnyElement>, Option<SharedString>, Option<AnyElement>) = match &self.pins {
            Pins::Loading => (Vec::new(), Some("Loading pinned messages…".into()), None),
            Pins::Failed(error) => (Vec::new(), Some(error.clone()), None),
            Pins::Loaded { messages, .. } if messages.is_empty() => {
                (Vec::new(), Some("This channel doesn't have any pinned messages… yet.".into()), None)
            }
            Pins::Loaded { messages, more, loading_more, .. } => {
                let messages = messages.clone();
                let rows = messages.iter().map(|message| self.row(message, channel, can_unpin, cx).into_any_element()).collect();
                let footer = more.then(|| {
                    div()
                        .id("more-pins")
                        .mx_2()
                        .mt_1()
                        .py_2()
                        .flex()
                        .justify_center()
                        .rounded(px(8.))
                        .text_size(px(14.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(c.link)
                        .cursor_pointer()
                        .hover(|style| style.bg(c.hover))
                        .child(if *loading_more { "Loading…" } else { "Load more" })
                        .on_click(cx.listener(|this, _, _, cx| this.fetch(true, cx)))
                        .into_any_element()
                });
                (rows, None, footer)
            }
        };

        let header = div()
            .h(px(52.))
            .flex_none()
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(c.border)
            .child(Icon::new(IconName::Pin).size(px(20.)))
            .child(div().flex_1().font_weight(FontWeight::BOLD).child("Pinned Messages"))
            .child(
                div()
                    .id("close-pins")
                    .flex_none()
                    .cursor_pointer()
                    .text_color(c.text_muted)
                    .hover(|style| style.text_color(c.text))
                    .child(Icon::new(IconName::X).size(px(18.)))
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                    .with_tooltip("close-pins-tip", Tooltip::text("Close")),
            );

        div()
            .id("pins-list")
            .absolute()
            .top(px(52.))
            .right(px(12.))
            .w(px(440.))
            .max_h(px(560.))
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
                div().flex_shrink_1().min_h_0().child(ScrollList::new(
                    "pins-rows",
                    div()
                        .pt_2()
                        .pb_3()
                        .px_2()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .children(rows)
                        .children(footer)
                        .when_some(note, |this, note| {
                            this.child(div().px_4().pt_6().pb_4().flex().justify_center().text_align(TextAlign::Center).text_color(c.text_muted).child(note))
                        }),
                )),
            )
            .into_any_element()
    }
}

impl PinsList {
    fn row(&self, message: &Rc<ChatMessage>, channel: Id<ChannelMarker>, can_unpin: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let tz = TimeZone::system();
        let now = messages::now_micros();
        let look = look(&message.author, self.guild, &self.session, cx);
        let mut text = match &message.body {
            Body::Text(text) => written_out(&botcord_core::markdown::plain(text), &message.mentions, self.guild, &self.session, now, &tz, cx),
            Body::System(text) => text.clone(),
        };
        let files = message.attachments.len();
        if text.trim().is_empty() {
            text = match (files, message.stickers.first(), message.embeds.is_empty()) {
                (0, Some(sticker), _) => format!("Sticker: {}", sticker.name),
                (0, None, false) => "Embed".to_owned(),
                (0, None, true) => String::new(),
                (1, ..) => "1 attachment".to_owned(),
                (count, ..) => format!("{count} attachments"),
            };
        } else if files > 0 {
            text.push_str(&format!(" · {files} {}", if files == 1 { "attachment" } else { "attachments" }));
        }
        let id = message.id;
        let group: SharedString = format!("pin-{id}").into();
        let button = |key: &'static str, label: &'static str| {
            div()
                .id((key, id.get()))
                .h(px(24.))
                .px_2()
                .flex()
                .items_center()
                .rounded(px(4.))
                .bg(c.card)
                .border_1()
                .border_color(c.border)
                .text_size(px(12.))
                .font_weight(FontWeight::SEMIBOLD)
                .cursor_pointer()
                .hover(|style| style.bg(c.hover))
                .child(label)
        };
        div()
            .id(("pinned", id.get()))
            .group(group.clone())
            .relative()
            .p_3()
            .flex()
            .gap_3()
            .rounded(px(8.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .child(div().flex_none().pt(px(2.)).child(Avatar::new(look.avatar_url.clone(), look.name.clone(), message.author.id.get()).size(px(36.))))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(
                        div()
                            .flex()
                            .items_baseline()
                            .gap_2()
                            .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).text_color(look.color.unwrap_or(c.text)).child(look.name))
                            .child(div().flex_none().text_size(px(12.)).text_color(c.text_muted).child(messages::format_timestamp(message.timestamp, now, &tz))),
                    )
                    .child(div().text_size(px(14.)).line_height(px(20.)).text_color(c.text).line_clamp(5).child(text)),
            )
            .child(
                div()
                    .absolute()
                    .top(px(8.))
                    .right(px(8.))
                    .flex()
                    .gap_1()
                    .invisible()
                    .group_hover(group, |style| style.visible())
                    .child(button("jump-pin", "Jump").on_click(cx.listener(move |this, _, _, cx| {
                        this.close(cx);
                        cx.emit(JumpToPin(channel, id));
                    })))
                    .when(can_unpin, |this| {
                        this.child(
                            button("unpin", "")
                                .px_1()
                                .child(Icon::new(IconName::X).size(px(14.)))
                                .on_click(cx.listener(move |this, _, _, cx| this.unpin(id, cx)))
                                .with_tooltip(("unpin-tip", id.get()), Tooltip::text("Unpin")),
                        )
                    }),
            )
    }
}
