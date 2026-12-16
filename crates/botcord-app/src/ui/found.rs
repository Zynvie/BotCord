//! A message found somewhere, as the inbox and search results show it: who
//! sent it and when, a few lines of it, and where it is, with buttons to
//! jump to it and, if given, to take it off the list.

use std::rc::Rc;

use botcord_core::messages::{self, Body, ChatMessage};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use jiff::tz::TimeZone;
use twilight_model::id::{Id, marker::GuildMarker};

use super::{
    avatar::Avatar,
    chat::{look, written_out},
    tooltip::{Tooltip, TooltipExt as _},
};
use crate::{session::SessionModel, theme::ActiveColors, zoom::px};

/// The message as plain text, or what it holds when it has no text.
pub fn preview(message: &ChatMessage, guild: Option<Id<GuildMarker>>, session: &Entity<SessionModel>, cx: &App) -> String {
    let tz = TimeZone::system();
    let now = messages::now_micros();
    let mut text = match &message.body {
        Body::Text(text) => written_out(&botcord_core::markdown::plain(text), &message.mentions, guild, session, now, &tz, cx),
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
    text
}

/// Where a message is, like "#general · Zync Dev".
pub fn place(message: &ChatMessage, guild: Option<Id<GuildMarker>>, session: &Entity<SessionModel>, cx: &App) -> SharedString {
    let model = session.read(cx);
    let Some(cache) = model.cache() else { return SharedString::default() };
    let channel = cache.channel(message.channel_id).and_then(|channel| channel.name.clone()).unwrap_or_else(|| "unknown-channel".into());
    match guild.and_then(|guild| botcord_core::guilds::guild(cache, guild)) {
        Some(guild) => format!("#{channel} · {}", guild.name).into(),
        None => format!("#{channel}").into(),
    }
}

/// What a button on a card does.
pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;

pub struct Card {
    pub key: &'static str,
    pub message: Rc<ChatMessage>,
    pub guild: Option<Id<GuildMarker>>,
    /// Shows where it is above it.
    pub show_place: bool,
    pub on_jump: Action,
    pub on_remove: Option<Action>,
}

impl Card {
    pub fn render(self, session: &Entity<SessionModel>, cx: &App) -> AnyElement {
        let c = cx.colors();
        let tz = TimeZone::system();
        let now = messages::now_micros();
        let message = &self.message;
        let look = look(&message.author, self.guild, session, cx);
        let text = preview(message, self.guild, session, cx);
        let id = message.id.get();
        let group: SharedString = format!("{}-{id}", self.key).into();
        let button = |key: &'static str, label: &'static str| {
            div()
                .id(SharedString::from(format!("{}-{key}-{id}", self.key)))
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
        let jump = self.on_jump.clone();
        div()
            .flex()
            .flex_col()
            .gap_1()
            .when(self.show_place, |this| {
                this.child(
                    div()
                        .px_1()
                        .flex()
                        .items_center()
                        .gap_1()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.text_muted)
                        .child(Icon::new(IconName::Hash).size(px(12.)))
                        .child(div().truncate().child(place(message, self.guild, session, cx).trim_start_matches('#').to_owned())),
                )
            })
            .child(
                div()
                    .id(SharedString::from(format!("{}-card-{id}", self.key)))
                    .group(group.clone())
                    .relative()
                    .p_3()
                    .flex()
                    .gap_3()
                    .rounded(px(8.))
                    .bg(c.card)
                    .border_1()
                    .border_color(c.border)
                    .cursor_pointer()
                    .hover(|style| style.border_color(c.text_muted.opacity(0.5)))
                    .on_click(move |_, window, cx| jump(window, cx))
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
                            .child(button("jump", "Jump").on_click({
                                let jump = self.on_jump.clone();
                                move |_, window, cx| {
                                    cx.stop_propagation();
                                    jump(window, cx);
                                }
                            }))
                            .when_some(self.on_remove, |this, remove| {
                                this.child(
                                    button("remove", "")
                                        .px_1()
                                        .child(Icon::new(IconName::X).size(px(14.)))
                                        .on_click(move |_, window, cx| {
                                            cx.stop_propagation();
                                            remove(window, cx);
                                        })
                                        .with_tooltip(SharedString::from(format!("{}-remove-tip-{id}", self.key)), Tooltip::text("Remove")),
                                )
                            }),
                    ),
            )
            .into_any_element()
    }
}
