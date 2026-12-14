use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::*;

use crate::theme::ActiveColors;

/// The message area in the middle. Shows a welcome until a channel is open.
#[derive(IntoElement)]
pub struct Chat;

impl RenderOnce for Chat {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();

        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(c.chat)
            .border_t_1()
            .border_color(c.border)
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap_2()
                    .px_4()
                    .border_b_1()
                    .border_color(c.border)
                    .child(Icon::new(IconName::Hash).size(px(20.)).text_color(c.text_muted))
                    .child(div().text_color(c.text_muted).child("No channel selected")),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .justify_center()
                    .gap_2()
                    .child(
                        div()
                            .text_size(px(20.))
                            .font_weight(FontWeight::BOLD)
                            .child("Welcome to BotCord"),
                    )
                    .child(
                        div()
                            .text_color(c.text_muted)
                            .child("Pick a server and a channel to start chatting."),
                    ),
            )
            .child(
                div().flex_none().px_4().pb_4().child(
                    div()
                        .h(px(48.))
                        .px_3()
                        .flex()
                        .items_center()
                        .gap_3()
                        .rounded(px(10.))
                        .bg(c.input)
                        .text_color(c.text_muted)
                        .child(
                            div()
                                .size(px(28.))
                                .rounded_full()
                                .bg(c.selected)
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Icon::new(IconName::Plus).size(px(14.)).text_color(c.text)),
                        )
                        .child("Message"),
                ),
            )
    }
}
