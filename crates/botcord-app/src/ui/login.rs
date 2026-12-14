use gpui_kit::component::button::{Button, ButtonVariants as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::DEVELOPER_PORTAL;
use super::rich_text::RichText;
use crate::{
    assets::LOGO,
    session::{SessionModel, Status},
    theme::ActiveColors,
};

/// Asks for a bot token. Shown whenever no bot is logged in.
pub struct LoginView {
    session: Entity<SessionModel>,
    token: Entity<InputState>,
    _subscriptions: Vec<Subscription>,
}

impl LoginView {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let token = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("Paste your bot token")
                .masked(true)
        });
        let subscriptions = vec![
            cx.subscribe_in(&token, window, |this, _, event: &InputEvent, window, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.submit(window, cx);
                }
            }),
            cx.observe(&session, |_, _, cx| cx.notify()),
        ];
        Self {
            session,
            token,
            _subscriptions: subscriptions,
        }
    }

    /// True until the person has typed or pasted anything.
    pub fn is_untouched(&self, cx: &App) -> bool {
        self.token.read(cx).value().is_empty()
    }

    fn submit(&mut self, _window: &mut Window, cx: &mut Context<Self>) {
        let token = self.token.read(cx).value();
        self.session
            .update(cx, |session, cx| session.log_in(&token, cx));
    }
}

impl Render for LoginView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let session = self.session.read(cx);
        let busy = session.is_busy();
        let error = match &session.status {
            Status::LoggedOut { error } => error.clone(),
            _ => None,
        };

        div()
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .w(px(440.))
                    .p_8()
                    .flex()
                    .flex_col()
                    .gap_4()
                    .rounded(px(12.))
                    .bg(c.sidebar)
                    .border_1()
                    .border_color(c.border)
                    .shadow_lg()
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap_2()
                            .child(svg().path(LOGO).w(px(64.)).h(px(49.)).text_color(c.text))
                            .child(
                                div()
                                    .text_size(px(24.))
                                    .font_weight(FontWeight::BOLD)
                                    .child("Log in to BotCord"),
                            )
                            .child(
                                div().text_color(c.text_muted).child(
                                    RichText::new("portal-hint")
                                        .text("Use the token from your bot's page in the ")
                                        .link("Discord Developer Portal", DEVELOPER_PORTAL)
                                        .text(".")
                                        .align(TextAlign::Center),
                                ),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap_2()
                            .child(
                                div()
                                    .text_size(px(12.))
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(c.text_muted)
                                    .child("BOT TOKEN"),
                            )
                            .child(Input::new(&self.token).mask_toggle())
                            .children(error.map(|error| {
                                div().text_size(px(13.)).text_color(c.danger).child(error)
                            })),
                    )
                    .child(
                        Button::new("log-in")
                            .primary()
                            .label("Log in")
                            .loading(busy)
                            .w_full()
                            .when(!busy, |button| button.cursor_pointer())
                            .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
                    ),
            )
    }
}

/// Shown while the gateway connects for a saved account.
#[derive(IntoElement)]
pub struct ConnectingScreen;

impl RenderOnce for ConnectingScreen {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();
        div()
            .size_full()
            .flex()
            .flex_col()
            .items_center()
            .justify_center()
            .gap_4()
            .child(svg().path(LOGO).w(px(72.)).h(px(55.)).text_color(c.text))
            .child(
                div()
                    .text_color(c.text_muted)
                    .child("Connecting to Discord…"),
            )
    }
}
