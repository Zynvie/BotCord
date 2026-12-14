use botcord_core::guilds::{self, SidebarChannel};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use twilight_model::{channel::ChannelType, id::Id};

use super::channel_sidebar::channel_icon;
use crate::{
    session::{SessionModel, Status},
    theme::ActiveColors,
};

/// The message area in the middle.
#[derive(IntoElement)]
pub struct Chat {
    pub session: Entity<SessionModel>,
}

impl RenderOnce for Chat {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();
        let channel = open_channel(self.session.read(cx));

        let header = match &channel {
            Some(channel) => div()
                .flex()
                .items_center()
                .gap_2()
                .min_w_0()
                .child(Icon::new(channel_icon(channel.kind)).size(px(20.)).text_color(c.text_muted))
                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(channel.name.clone()))
                .when_some(channel.topic.clone().filter(|topic| !topic.is_empty()), |header, topic| {
                    header
                        .child(div().flex_none().w(px(1.)).h(px(20.)).bg(c.border))
                        .child(div().min_w_0().truncate().text_size(px(13.)).text_color(c.text_muted).child(topic))
                }),
            None => div()
                .flex()
                .items_center()
                .gap_2()
                .child(Icon::new(IconName::Hash).size(px(20.)).text_color(c.text_muted))
                .child(div().text_color(c.text_muted).child("No channel selected")),
        };

        let body = match &channel {
            Some(channel) if channel.kind == ChannelType::GuildForum || channel.kind == ChannelType::GuildMedia => {
                empty_state("Forums aren't supported yet", "Posts in forum channels will show up in a later version.", cx)
            }
            Some(channel) => empty_state(
                format!("Welcome to #{}!", channel.name),
                format!("This is the start of the #{} channel.", channel.name),
                cx,
            ),
            None => empty_state("Welcome to BotCord", "Pick a server and a channel to start chatting.", cx),
        };

        let placeholder = match &channel {
            Some(channel) => format!("Message #{}", channel.name),
            None => "Message".into(),
        };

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
                    .px_4()
                    .border_b_1()
                    .border_color(c.border)
                    .child(header),
            )
            .child(body)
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
                        .child(placeholder),
                ),
            )
    }
}

fn open_channel(model: &SessionModel) -> Option<SidebarChannel> {
    let Status::Ready(user) = &model.status else {
        return None;
    };
    let cache = model.cache()?;
    let id = model.selected_channel()?;
    guilds::sidebar(cache, model.selected_guild?, Id::new(user.id))
        .into_iter()
        .flat_map(|group| group.channels)
        .find(|channel| channel.id == id)
}

fn empty_state(title: impl Into<SharedString>, text: impl Into<SharedString>, cx: &App) -> Div {
    let c = cx.colors();
    div()
        .flex_1()
        .min_h_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .gap_2()
        .child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).child(title.into()))
        .child(div().text_color(c.text_muted).child(text.into()))
}
