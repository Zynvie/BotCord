//! Cards for invite links in messages, as Discord shows them: the server's
//! picture and name, how many are online and in it, and a button.

use std::collections::HashMap;

use botcord_core::{
    invites::{self, InviteCard},
    messages::{Body, ChatMessage},
    session,
};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use super::avatar::Avatar;
use super::chat::RowContext;
use crate::theme::ActiveColors;

/// What's known of each invite code seen: `None` while it's being looked
/// up, then the card, or nothing for an invite that doesn't work.
#[derive(Default)]
pub struct InviteCards(HashMap<String, Option<Option<InviteCard>>>);

struct Cards(Entity<InviteCards>);

impl Global for Cards {}

/// The cards, made the first time they're needed. The message list
/// watches them so it redraws when one is looked up.
pub fn cards(cx: &mut App) -> Entity<InviteCards> {
    if let Some(cards) = cx.try_global::<Cards>() {
        return cards.0.clone();
    }
    let cards = cx.new(|_| InviteCards::default());
    cx.set_global(Cards(cards.clone()));
    cards
}

fn codes(message: &ChatMessage) -> Vec<String> {
    match &message.body {
        Body::Text(text) => invites::codes(text),
        Body::System(_) => Vec::new(),
    }
}

/// Looks up the invites a message links that haven't been yet.
pub fn prepare(message: &ChatMessage, context: &RowContext, cx: &mut App) {
    let codes = codes(message);
    if codes.is_empty() {
        return;
    }
    let cards = cards(cx);
    let Some(api) = context.session().read(cx).api() else { return };
    for code in codes {
        if cards.read(cx).0.contains_key(&code) {
            continue;
        }
        cards.update(cx, |cards, _| cards.0.insert(code.clone(), None));
        let request = session::runtime().spawn(invites::fetch(&api, &code));
        let cards = cards.clone();
        cx.spawn(async move |cx| {
            let found = match request.await {
                Ok(Ok(value)) => InviteCard::from_json(&code, &value),
                _ => None,
            };
            cards.update(cx, |cards, cx| {
                cards.0.insert(code, Some(found));
                cx.notify();
            });
        })
        .detach();
    }
}

/// A card under the message for each invite it links.
pub fn invite_cards(message: &ChatMessage, context: &RowContext, cx: &App) -> Vec<AnyElement> {
    let codes = codes(message);
    if codes.is_empty() {
        return Vec::new();
    }
    let Some(cards) = cx.try_global::<Cards>().map(|cards| cards.0.read(cx)) else { return Vec::new() };
    let c = cx.colors();
    let model = context.session().read(cx);
    codes
        .iter()
        .enumerate()
        .map(|(ix, code)| {
            let state = cards.0.get(code).cloned().flatten();
            let loading = state.is_none();
            let state = state.flatten();
            let frame = div()
                .id(SharedString::from(format!("invite-{}-{ix}", message.id)))
                .w(px(432.))
                .max_w_full()
                .p_4()
                .rounded(px(8.))
                .bg(c.sidebar)
                .border_1()
                .border_color(c.border)
                .child(div().mb_3().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child("YOU'VE BEEN INVITED TO JOIN A SERVER"));
            let row = div().flex().items_center().gap_4();
            match state {
                None if loading => frame
                    .child(row.child(div().size(px(50.)).rounded(px(16.)).bg(c.hover)).child(div().w(px(160.)).h(px(14.)).rounded_full().bg(c.hover)))
                    .into_any_element(),
                None => frame
                    .child(
                        row.child(div().size(px(50.)).rounded(px(16.)).bg(c.hover).flex().items_center().justify_center().text_color(c.danger).text_size(px(22.)).child("?"))
                            .child(
                                div()
                                    .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(c.danger).child("Invalid Invite"))
                                    .child(div().text_size(px(13.)).text_color(c.text_muted).child("Try asking for a new invite!")),
                            ),
                    )
                    .into_any_element(),
                Some(card) => {
                    let joined = card.guild.filter(|guild| model.cache().is_some_and(|cache| cache.guild(*guild).is_some()));
                    let counts = div()
                        .flex()
                        .items_center()
                        .gap_3()
                        .text_size(px(13.))
                        .text_color(c.text_muted)
                        .children(card.online.map(|online| div().flex().items_center().gap_1().child(div().size(px(8.)).rounded_full().bg(c.success)).child(format!("{online} Online"))))
                        .children(card.members.map(|members| div().flex().items_center().gap_1().child(div().size(px(8.)).rounded_full().bg(c.text_muted)).child(format!("{members} Members"))));
                    let session = context.session().clone();
                    let button = div()
                        .id(SharedString::from(format!("invite-join-{}-{ix}", message.id)))
                        .flex_none()
                        .h(px(40.))
                        .px_4()
                        .flex()
                        .items_center()
                        .rounded(px(8.))
                        .font_weight(FontWeight::MEDIUM)
                        .text_size(px(14.))
                        .map(|this| match joined {
                            Some(guild) => this
                                .bg(c.success)
                                .text_color(white())
                                .cursor_pointer()
                                .hover(|style| style.opacity(0.85))
                                .on_click(move |_, _, cx| session.update(cx, |session, cx| session.select_guild(guild, cx)))
                                .child("Joined"),
                            // Bots join servers when someone adds them, not by invite.
                            None => this.bg(c.hover).text_color(c.text_muted).child("Join"),
                        });
                    let picture = match &card.icon_url {
                        Some(url) => Avatar::new(url.clone(), card.name.clone(), card.guild.map_or(0, |guild| guild.get())).size(px(50.)).into_any_element(),
                        None => div()
                            .size(px(50.))
                            .rounded(px(16.))
                            .bg(c.hover)
                            .flex()
                            .items_center()
                            .justify_center()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(botcord_core::guilds::initials(&card.name))
                            .into_any_element(),
                    };
                    frame
                        .child(
                            row.child(picture)
                                .child(div().flex_1().min_w_0().child(div().truncate().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(card.name.clone())).child(counts))
                                .child(button),
                        )
                        .into_any_element()
                }
            }
        })
        .collect()
}
