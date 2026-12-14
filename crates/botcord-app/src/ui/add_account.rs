//! "Add an Account": logs in as another bot over the app, keeping the
//! current one until the new token works. The full login screen is only for
//! when no bot is saved.

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use super::{DEVELOPER_PORTAL, rich_text::RichText};
use crate::{session::SessionModel, theme::ActiveColors};

struct AddAccounts(Entity<AddAccountModal>);

impl Global for AddAccounts {}

/// Opens the popup. Anything in the app can.
pub fn open(window: &mut Window, cx: &mut App) {
    if let Some(modal) = cx.try_global::<AddAccounts>().map(|modal| modal.0.clone()) {
        modal.update(cx, |modal, cx| modal.show(window, cx));
    }
}

pub struct AddAccountModal {
    session: Entity<SessionModel>,
    token: Entity<InputState>,
    shown: bool,
    busy: bool,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl AddAccountModal {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(AddAccounts(cx.entity()));
        let token = cx.new(|cx| InputState::new(window, cx).placeholder("Paste the bot's token").masked(true));
        let subscriptions = vec![cx.subscribe_in(&token, window, |this, _, event: &InputEvent, window, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.submit(window, cx);
            }
        })];
        Self { session, token, shown: false, busy: false, error: None, _subscriptions: subscriptions }
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = true;
        self.busy = false;
        self.error = None;
        self.token.update(cx, |token, cx| {
            token.set_value("", window, cx);
            token.focus(window, cx);
        });
        cx.notify();
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.shown = false;
        // The token isn't kept around once the popup is gone.
        self.token.update(cx, |token, cx| token.set_value("", window, cx));
        cx.notify();
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let token = self.token.read(cx).value().to_string();
        self.busy = true;
        self.error = None;
        cx.notify();
        let task = self.session.update(cx, |session, cx| session.add_account(&token, cx));
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.busy = false;
                match result {
                    Ok(()) => this.close(window, cx),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

impl Render for AddAccountModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.shown {
            return div().into_any_element();
        }
        let c = cx.colors();
        let button = |id: &'static str, label: &'static str| {
            div().id(id).h(px(38.)).px_4().flex().items_center().rounded(px(8.)).cursor_pointer().font_weight(FontWeight::MEDIUM).child(label)
        };
        let dialog = div()
            .id("add-account-dialog")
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
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .child(div().flex_1().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Add an Account"))
                            .child(
                                div()
                                    .id("add-account-close")
                                    .cursor_pointer()
                                    .text_color(c.text_muted)
                                    .hover(|style| style.text_color(c.text))
                                    .on_click(cx.listener(|this, _, window, cx| this.close(window, cx)))
                                    .child(Icon::new(IconName::X).size(px(20.))),
                            ),
                    )
                    .child(
                        div().mt_1().text_size(px(13.)).text_color(c.text_muted).child(
                            RichText::new("add-account-hint")
                                .text("Log in as another bot with the token from its page in the ")
                                .link("Discord Developer Portal", DEVELOPER_PORTAL)
                                .text(". It's saved here so you can switch back and forth."),
                        ),
                    )
                    .child(div().mt_4().mb_2().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child("BOT TOKEN"))
                    .child(Input::new(&self.token).mask_toggle())
                    .children(self.error.clone().map(|error| div().mt_2().text_size(px(13.)).text_color(c.danger).child(error))),
            )
            .child(
                div()
                    .p_4()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .bg(c.sidebar)
                    .child(button("add-account-cancel", "Cancel").hover(|this| this.underline()).on_click(cx.listener(|this, _, window, cx| this.close(window, cx))))
                    .child(
                        button("add-account-log-in", if self.busy { "Checking…" } else { "Log In" })
                            .bg(c.accent)
                            .text_color(white())
                            .when(self.busy, |this| this.opacity(0.5))
                            .when(!self.busy, |this| this.hover(|this| this.opacity(0.85)))
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            );

        div()
            .id("add-account-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| {
                if event.keystroke.key == "escape" {
                    this.close(window, cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, window, cx| this.close(window, cx)))
            .bg(hsla(0., 0., 0., 0.62))
            .flex()
            .items_center()
            .justify_center()
            .child(dialog)
            .into_any_element()
    }
}
