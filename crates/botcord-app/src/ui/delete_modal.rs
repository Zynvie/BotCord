//! "Delete Message": asks before a message is deleted, as Discord does.
//! Shift-clicking the delete button skips it.

use std::rc::Rc;

use botcord_core::messages::{self, Body, ChatMessage};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use jiff::tz::TimeZone;
use twilight_model::id::{Id, marker::MessageMarker};

use super::{avatar::Avatar, chat::Look};
use crate::{messages::MessageStore, theme::ActiveColors};

pub struct DeleteModal {
    store: Entity<MessageStore>,
    message: Option<(Rc<ChatMessage>, Look)>,
    /// For "Delete From Here": the message and all loaded after it.
    bulk: Vec<Id<MessageMarker>>,
    focus: FocusHandle,
    tz: TimeZone,
}

impl DeleteModal {
    pub fn new(store: Entity<MessageStore>, cx: &mut Context<Self>) -> Self {
        Self { store, message: None, bulk: Vec::new(), focus: cx.focus_handle(), tz: TimeZone::system() }
    }

    pub fn show(&mut self, message: Rc<ChatMessage>, look: Look, window: &mut Window, cx: &mut Context<Self>) {
        self.message = Some((message, look));
        self.bulk.clear();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn show_bulk(&mut self, message: Rc<ChatMessage>, look: Look, ids: Vec<Id<MessageMarker>>, window: &mut Window, cx: &mut Context<Self>) {
        self.show(message, look, window, cx);
        self.bulk = ids;
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.message.take().is_some() {
            cx.notify();
        }
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if let Some((message, _)) = self.message.take() {
            let bulk = std::mem::take(&mut self.bulk);
            if bulk.len() > 1 {
                self.store.update(cx, |store, cx| store.delete_many(message.channel_id, bulk, cx));
            } else {
                self.store.update(cx, |store, cx| store.delete(message.channel_id, message.id, cx));
            }
            cx.notify();
        }
    }
}

impl Render for DeleteModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some((message, look)) = self.message.clone() else {
            return div().into_any_element();
        };
        let c = cx.colors();
        let count = self.bulk.len();
        let (title, ask) = if count > 1 {
            ("Delete Messages", format!("Are you sure you want to delete this message and the {} after it?", count - 1))
        } else {
            ("Delete Message", "Are you sure you want to delete this message?".to_owned())
        };
        let text = match &message.body {
            Body::Text(text) => text.clone(),
            Body::System(text) => format!("{} {text}", message.author.name),
        };
        let preview = div()
            .mt_4()
            .p_3()
            .flex()
            .gap_3()
            .rounded(px(8.))
            .bg(c.chat)
            .border_1()
            .border_color(c.border)
            .shadow_sm()
            .child(Avatar::new(look.avatar_url.clone(), look.name.clone(), message.author.id.get()))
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
                            .child(
                                div()
                                    .font_weight(FontWeight::MEDIUM)
                                    .when_some(look.color, |this, color| this.text_color(color))
                                    .child(look.name.clone()),
                            )
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .text_color(c.text_muted)
                                    .child(messages::format_timestamp(message.timestamp, messages::now_micros(), &self.tz)),
                            ),
                    )
                    // A long message is cut short: the box only has to say which one it is.
                    .child(div().max_h(px(120.)).overflow_hidden().child(text))
                    .when(!message.attachments.is_empty(), |this| {
                        let count = message.attachments.len();
                        let text = if count == 1 { "1 attachment".to_owned() } else { format!("{count} attachments") };
                        this.child(div().text_size(px(13.)).text_color(c.text_muted).child(text))
                    }),
            );

        let button = |id: &'static str, label: &'static str| {
            div()
                .id(id)
                .h(px(38.))
                .px_4()
                .flex()
                .items_center()
                .rounded(px(8.))
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .text_size(px(14.))
                .child(label)
        };
        let dialog = div()
            .id("delete-dialog")
            .w(px(440.))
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
                    .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(title))
                    .child(div().mt_2().text_color(c.text_muted).child(ask))
                    .child(preview)
                    .when(count <= 1, |this| this.child(
                        div()
                            .mt_4()
                            .text_size(px(12.))
                            .text_color(c.text_muted)
                            .child(div().text_color(c.success).font_weight(FontWeight::BOLD).child("PROTIP:"))
                            .child("You can hold down shift when clicking delete message to bypass this confirmation entirely."),
                    )),
            )
            .child(
                div()
                    .p_4()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .bg(c.sidebar)
                    .child(
                        button("delete-cancel", "Cancel")
                            .hover(|this| this.underline())
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
                    )
                    .child(
                        button("delete-confirm", "Delete")
                            .bg(c.danger)
                            .text_color(gpui_kit::white())
                            .hover(|this| this.opacity(0.85))
                            .on_click(cx.listener(|this, _, _, cx| this.confirm(cx))),
                    ),
            );

        div()
            .id("delete-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| match event.keystroke.key.as_str() {
                "escape" => {
                    this.close(cx);
                    cx.stop_propagation();
                }
                "enter" => {
                    this.confirm(cx);
                    cx.stop_propagation();
                }
                _ => {}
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
