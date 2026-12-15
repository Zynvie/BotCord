//! "Forward To": pick up to five channels or DMs, add a note if wanted, and
//! pass a message on, as Discord does.

use std::rc::Rc;

use botcord_core::{
    message_actions::{self, Destination},
    messages::{Body, ChatMessage},
    session,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::{
    channel::ChannelType,
    id::{Id, marker::{ChannelMarker, GuildMarker}},
};

use super::avatar::Avatar;
use crate::{session::SessionModel, theme::ActiveColors};

/// How many places one message can go to at once, as in Discord.
const MOST: usize = 5;
/// How many places the list shows.
const SHOWN: usize = 60;

struct Forwards(Entity<ForwardModal>);

impl Global for Forwards {}

/// Opens the box for `message`, sent where `guild` is (`None` in a DM).
pub fn open(message: Rc<ChatMessage>, guild: Option<Id<GuildMarker>>, window: &mut Window, cx: &mut App) {
    if let Some(modal) = cx.try_global::<Forwards>().map(|modal| modal.0.clone()) {
        modal.update(cx, |modal, cx| modal.show(message, guild, window, cx));
    }
}

pub struct ForwardModal {
    session: Entity<SessionModel>,
    search: Entity<InputState>,
    note: Entity<InputState>,
    message: Option<(Rc<ChatMessage>, Option<Id<GuildMarker>>)>,
    places: Vec<Destination>,
    picked: Vec<Id<ChannelMarker>>,
    /// The one the arrow keys are on.
    cursor: usize,
    sending: bool,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl ForwardModal {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Forwards(cx.entity()));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let note = cx.new(|cx| InputState::new(window, cx).placeholder("Add an optional message…"));
        let subscriptions = vec![
            cx.subscribe_in(&search, window, |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::Change => this.find(cx),
                InputEvent::PressEnter { .. } => this.toggle(this.cursor, cx),
                _ => {}
            }),
            cx.subscribe_in(&note, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.send(cx);
                }
            }),
        ];
        Self { session, search, note, message: None, places: Vec::new(), picked: Vec::new(), cursor: 0, sending: false, error: None, _subscriptions: subscriptions }
    }

    fn show(&mut self, message: Rc<ChatMessage>, guild: Option<Id<GuildMarker>>, window: &mut Window, cx: &mut Context<Self>) {
        self.message = Some((message, guild));
        self.picked.clear();
        self.sending = false;
        self.error = None;
        self.note.update(cx, |note, cx| note.set_value("", window, cx));
        self.search.update(cx, |search, cx| {
            search.set_value("", window, cx);
            search.focus(window, cx);
        });
        self.find(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.message = None;
        cx.notify();
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().to_string();
        let model = self.session.read(cx);
        let (Some(cache), Some(viewer)) = (model.cache(), model.viewer()) else { return };
        self.places = message_actions::destinations(cache, &model.guild_order, model.dms.list(), viewer, &query, SHOWN);
        self.cursor = 0;
        cx.notify();
    }

    fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(place) = self.places.get(ix) else { return };
        self.cursor = ix;
        if let Some(at) = self.picked.iter().position(|id| *id == place.channel) {
            self.picked.remove(at);
        } else if self.picked.len() < MOST {
            self.picked.push(place.channel);
        }
        cx.notify();
    }

    fn move_cursor(&mut self, by: isize, cx: &mut Context<Self>) {
        if !self.places.is_empty() {
            self.cursor = (self.cursor as isize + by).rem_euclid(self.places.len() as isize) as usize;
            cx.notify();
        }
    }

    fn send(&mut self, cx: &mut Context<Self>) {
        let Some((message, guild)) = self.message.clone() else { return };
        if self.picked.is_empty() || self.sending {
            return;
        }
        let Some(api) = self.session.read(cx).api() else { return };
        let note = self.note.read(cx).value().trim().to_owned();
        let targets = self.picked.clone();
        let (from, id) = (message.channel_id, message.id);
        self.sending = true;
        self.error = None;
        cx.notify();
        let work = session::runtime().spawn(async move {
            for to in targets {
                message_actions::forward(&api, guild, from, id, to).await?;
                if !note.is_empty() {
                    message_actions::send_text(&api, to, &note).await?;
                }
            }
            Ok::<(), botcord_core::session::ApiError>(())
        });
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.sending = false;
                match result {
                    Ok(Ok(())) => this.message = None,
                    Ok(Err(error)) => this.error = Some(format!("Couldn't forward it: {error}").into()),
                    Err(error) => this.error = Some(format!("Couldn't forward it: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for ForwardModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((message, _)) = self.message.clone() else { return div().into_any_element() };
        let c = cx.colors();
        let full = self.picked.len() >= MOST;
        let rows = self.places.iter().enumerate().map(|(ix, place)| {
            let picked = self.picked.contains(&place.channel);
            let icon = match place.kind {
                ChannelType::GuildAnnouncement => IconName::Megaphone,
                ChannelType::GuildVoice | ChannelType::GuildStageVoice => IconName::Volume2,
                _ => IconName::Hash,
            };
            let picture = match (&place.avatar_url, place.user) {
                (Some(url), Some(user)) => Avatar::new(url.clone(), place.name.clone(), user).size(px(32.)).into_any_element(),
                _ => div().size(px(32.)).flex().flex_none().items_center().justify_center().rounded_full().bg(c.sidebar).child(Icon::new(icon).size(px(18.)).text_color(c.text_muted)).into_any_element(),
            };
            div()
                .id(("forward-place", ix))
                .flex()
                .items_center()
                .gap_3()
                .px(px(10.))
                .py(px(6.))
                .rounded(px(8.))
                .cursor_pointer()
                .when(ix == self.cursor, |row| row.bg(c.hover))
                .hover(|style| style.bg(c.hover))
                .when(full && !picked, |row| row.opacity(0.5))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(ix, cx)))
                .child(picture)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().truncate().font_weight(FontWeight::MEDIUM).child(place.name.clone()))
                        .child(div().truncate().text_size(px(12.)).text_color(c.text_muted).child(place.server.clone().unwrap_or_else(|| "Direct Message".into()))),
                )
                .child(
                    div()
                        .size(px(20.))
                        .flex_none()
                        .rounded(px(5.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(picked, |this| this.bg(c.accent).child(Icon::new(IconName::Check).size(px(12.)).text_color(white())))
                        .when(!picked, |this| this.border_2().border_color(c.text_muted.opacity(0.5))),
                )
        });
        let empty = self.places.is_empty().then(|| div().px_2().py_4().text_color(c.text_muted).text_size(px(13.)).child("No channel or DM the bot can send in goes by that."));
        let preview = match &message.body {
            Body::Text(text) if !text.is_empty() => botcord_core::markdown::plain(text).split_whitespace().collect::<Vec<_>>().join(" "),
            _ if !message.attachments.is_empty() => format!("{} attachment{}", message.attachments.len(), if message.attachments.len() == 1 { "" } else { "s" }),
            _ if !message.embeds.is_empty() => "An embed".into(),
            _ => "A message".into(),
        };
        let can_send = !self.picked.is_empty() && !self.sending;
        let button = |id: &'static str, label: SharedString| div().id(id).h(px(38.)).px_4().flex().items_center().rounded(px(8.)).cursor_pointer().font_weight(FontWeight::MEDIUM).child(label);
        let dialog = div()
            .id("forward-dialog")
            .w(px(480.))
            .max_w_full()
            .rounded(px(12.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .p_4()
                    .pb_2()
                    .flex()
                    .items_start()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Forward To"))
                            .child(div().mt_1().text_size(px(13.)).text_color(c.text_muted).child(format!("Select where to share this message. Up to {MOST} places."))),
                    )
                    .child(
                        div()
                            .id("forward-close")
                            .flex_none()
                            .ml_3()
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(|style| style.text_color(c.text))
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                            .child(Icon::new(IconName::X).size(px(20.))),
                    ),
            )
            .child(
                div()
                    .px_4()
                    .py_2()
                    .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                        this.move_cursor(1, cx);
                        cx.stop_propagation();
                    }))
                    .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                        this.move_cursor(-1, cx);
                        cx.stop_propagation();
                    }))
                    .child(Input::new(&self.search).cleanable(true).prefix(Icon::new(IconName::Search).size(px(16.)).text_color(c.text_muted))),
            )
            .child(div().id("forward-places").px_3().pb_2().h(px(300.)).overflow_y_scroll().flex().flex_col().gap(px(2.)).children(rows).children(empty))
            .child(
                div()
                    .mx_4()
                    .mb_2()
                    .px_3()
                    .py_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(8.))
                    .bg(c.sidebar)
                    .text_size(px(13.))
                    .text_color(c.text_muted)
                    .child(div().w(px(3.)).h(px(18.)).rounded(px(2.)).bg(c.border))
                    .child(div().min_w_0().truncate().child(preview)),
            )
            .child(div().px_4().pb_2().child(Input::new(&self.note)))
            .children(self.error.clone().map(|error| div().px_4().pb_2().text_size(px(13.)).text_color(c.danger).child(error)))
            .child(
                div()
                    .p_4()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .bg(c.sidebar)
                    .child(button("forward-cancel", "Cancel".into()).hover(|this| this.underline()).on_click(cx.listener(|this, _, _, cx| this.close(cx))))
                    .child(
                        button("forward-send", if self.sending { "Sending…".into() } else if self.picked.len() > 1 { format!("Send ({})", self.picked.len()).into() } else { "Send".into() })
                            .bg(c.accent)
                            .text_color(white())
                            .when(!can_send, |this| this.opacity(0.5))
                            .when(can_send, |this| this.hover(|this| this.opacity(0.85)))
                            .on_click(cx.listener(|this, _, _, cx| this.send(cx))),
                    ),
            );
        div()
            .id("forward-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            .bg(hsla(0., 0., 0., 0.62))
            .flex()
            .items_center()
            .justify_center()
            .child(dialog)
            .into_any_element()
    }
}
