//! The inbox, under the chat header's inbox button: messages that mentioned
//! the bot, newest first, each with a button to jump to it and one to take
//! it off the list.

use std::rc::Rc;
use std::time::{Duration, Instant};

use botcord_core::messages::ChatMessage;
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::Escape;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{
    found::{self, Card},
    scroll_list::ScrollList,
    tooltip::{Tooltip, TooltipExt as _},
};
use crate::{session::SessionModel, theme::ActiveColors, zoom::px};

pub struct InboxPanel {
    session: Entity<SessionModel>,
    open: bool,
    /// When a click outside closed it, so the same click on the button
    /// doesn't open it again.
    closed_at: Option<Instant>,
    _subscription: Subscription,
}

impl InboxPanel {
    pub fn new(session: Entity<SessionModel>, cx: &mut Context<Self>) -> Self {
        let subscription = cx.observe(&session, |this, _, cx| {
            if this.open {
                cx.notify();
            }
        });
        Self { session, open: false, closed_at: None, _subscription: subscription }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    pub fn toggle(&mut self, cx: &mut Context<Self>) {
        let just_closed = self.closed_at.is_some_and(|at| at.elapsed() < Duration::from_millis(250));
        if self.open || just_closed {
            self.close(cx);
            return;
        }
        self.open = true;
        self.session.update(cx, |session, cx| {
            session.inbox.new = 0;
            cx.notify();
        });
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            self.closed_at = Some(Instant::now());
            cx.notify();
        }
    }

    fn remove(session: &Entity<SessionModel>, id: twilight_model::id::Id<twilight_model::id::marker::MessageMarker>, cx: &mut App) {
        session.update(cx, |session, cx| {
            if session.inbox.remove(id) {
                session.save_inbox(cx);
                cx.notify();
            }
        });
    }
}

impl Render for InboxPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let c = cx.colors();
        let session = self.session.clone();
        let messages: Vec<_> = session.read(cx).inbox.messages.iter().map(|message| (message.guild_id, Rc::new(ChatMessage::from_message(message)))).collect();
        let entity = cx.entity();
        let rows: Vec<AnyElement> = messages
            .into_iter()
            .map(|(guild, message)| {
                let (channel, id) = (message.channel_id, message.id);
                let jump: found::Action = Rc::new({
                    let (session, entity) = (session.clone(), entity.clone());
                    move |_, cx| {
                        entity.update(cx, |this, cx| this.close(cx));
                        session.update(cx, |session, cx| session.go_to(guild, channel, Some(id), cx));
                    }
                });
                let remove: found::Action = Rc::new({
                    let session = session.clone();
                    move |_, cx| Self::remove(&session, id, cx)
                });
                Card { key: "inbox", message, guild, show_place: true, on_jump: jump, on_remove: Some(remove) }.render(&session, cx)
            })
            .collect();
        let empty = rows.is_empty();
        let header = div()
            .h(px(52.))
            .flex_none()
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(c.border)
            .child(Icon::new(IconName::Inbox).size(px(20.)))
            .child(div().flex_1().font_weight(FontWeight::BOLD).child("Inbox"))
            .when(!empty, |this| {
                this.child(
                    div()
                        .id("clear-inbox")
                        .text_size(px(13.))
                        .text_color(c.link)
                        .cursor_pointer()
                        .hover(|style| style.underline())
                        .child("Clear All")
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.session.update(cx, |session, cx| {
                                session.inbox.messages.clear();
                                session.save_inbox(cx);
                                cx.notify();
                            });
                        })),
                )
            })
            .child(
                div()
                    .id("close-inbox")
                    .flex_none()
                    .cursor_pointer()
                    .text_color(c.text_muted)
                    .hover(|style| style.text_color(c.text))
                    .child(Icon::new(IconName::X).size(px(18.)))
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                    .with_tooltip("close-inbox-tip", Tooltip::text("Close")),
            );
        div()
            .id("inbox")
            .absolute()
            .top(px(52.))
            .right(px(12.))
            .w(px(480.))
            .max_h(px(600.))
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
                    "inbox-rows",
                    div().pt_2().pb_3().px_2().flex().flex_col().gap_3().children(rows).when(empty, |this| {
                        this.child(
                            div()
                                .px_4()
                                .pt_6()
                                .pb_4()
                                .flex()
                                .flex_col()
                                .items_center()
                                .gap_2()
                                .text_align(TextAlign::Center)
                                .text_color(c.text_muted)
                                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(c.text).child("You're all caught up"))
                                .child("Messages that mention the bot show up here, kept even after it restarts."),
                        )
                    }),
                )),
            )
            .into_any_element()
    }
}
