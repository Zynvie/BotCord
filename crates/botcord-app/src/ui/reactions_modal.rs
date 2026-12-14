//! "Reactions": every reaction on a message, and who added each, as in
//! Discord. Opened from a message's menu or by right-clicking a reaction.

use botcord_core::{
    members,
    messages::{ReactionEmoji, avatar_url},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, GuildMarker, MessageMarker},
};

use super::{avatar::Avatar, chat::reaction_picture, member_list::app_tag};
use crate::{
    messages::{HistoryChanged, MessageStore},
    session::SessionModel,
    theme::ActiveColors,
};

struct Modals(Entity<ReactionsModal>);

impl Global for Modals {}

/// Opens the list for a message, on `emoji`, or its first reaction.
pub fn open(channel: Id<ChannelMarker>, message: Id<MessageMarker>, guild: Option<Id<GuildMarker>>, emoji: Option<ReactionEmoji>, window: &mut Window, cx: &mut App) {
    if let Some(modal) = cx.try_global::<Modals>().map(|modal| modal.0.clone()) {
        modal.update(cx, |modal, cx| modal.show(channel, message, guild, emoji, window, cx));
    }
}

struct Shown {
    channel: Id<ChannelMarker>,
    message: Id<MessageMarker>,
    guild: Option<Id<GuildMarker>>,
    emoji: Option<ReactionEmoji>,
}

pub struct ReactionsModal {
    session: Entity<SessionModel>,
    store: Entity<MessageStore>,
    shown: Option<Shown>,
    focus: FocusHandle,
    _watch: Subscription,
}

impl ReactionsModal {
    pub fn new(session: Entity<SessionModel>, store: Entity<MessageStore>, cx: &mut Context<Self>) -> Self {
        cx.set_global(Modals(cx.entity()));
        // Reactions coming and going drop what was fetched; fetch it again.
        let watch = cx.subscribe(&store, |this, _, changed: &HistoryChanged, cx| {
            if this.shown.as_ref().is_some_and(|shown| shown.channel == changed.0) {
                this.load(cx);
                cx.notify();
            }
        });
        Self { session, store, shown: None, focus: cx.focus_handle(), _watch: watch }
    }

    fn show(&mut self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, guild: Option<Id<GuildMarker>>, emoji: Option<ReactionEmoji>, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = Some(Shown { channel, message, guild, emoji });
        window.focus(&self.focus, cx);
        self.load(cx);
        cx.notify();
    }

    /// The reactions on the message now, with how many of each.
    fn reactions(&self, cx: &App) -> Vec<(ReactionEmoji, u64)> {
        let Some(shown) = &self.shown else { return Vec::new() };
        let store = self.store.read(cx);
        let Some(history) = store.history(shown.channel) else { return Vec::new() };
        let Ok(ix) = history.messages.binary_search_by_key(&shown.message, |m| m.id) else { return Vec::new() };
        history.messages[ix].reactions.iter().map(|reaction| (reaction.emoji.clone(), reaction.count)).collect()
    }

    /// The reaction picked, falling back to the first while it's there.
    fn picked(&self, reactions: &[(ReactionEmoji, u64)]) -> Option<ReactionEmoji> {
        let wanted = self.shown.as_ref()?.emoji.clone();
        wanted.filter(|emoji| reactions.iter().any(|(e, _)| e == emoji)).or_else(|| reactions.first().map(|(emoji, _)| emoji.clone()))
    }

    fn load(&mut self, cx: &mut Context<Self>) {
        let Some(shown) = &self.shown else { return };
        let reactions = self.reactions(cx);
        let Some(emoji) = self.picked(&reactions) else { return };
        let (channel, message) = (shown.channel, shown.message);
        self.store.update(cx, |store, cx| store.load_reactors(channel, message, emoji, true, cx));
    }

    fn pick(&mut self, emoji: ReactionEmoji, cx: &mut Context<Self>) {
        if let Some(shown) = &mut self.shown {
            shown.emoji = Some(emoji);
            self.load(cx);
            cx.notify();
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.shown.take().is_some() {
            cx.notify();
        }
    }
}

impl Render for ReactionsModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = &self.shown else { return div().into_any_element() };
        let c = cx.colors();
        let reactions = self.reactions(cx);
        let picked = self.picked(&reactions);
        let (message, guild) = (shown.message, shown.guild);

        let tabs = reactions.iter().enumerate().map(|(ix, (emoji, count))| {
            let on = picked.as_ref() == Some(emoji);
            let emoji = emoji.clone();
            div()
                .id(("reaction-tab", ix))
                .h(px(36.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(8.))
                .cursor_pointer()
                .font_weight(FontWeight::SEMIBOLD)
                .when(on, |this| this.bg(c.selected))
                .when(!on, |this| this.text_color(c.text_muted).hover(|style| style.bg(c.hover).text_color(c.text)))
                .child(reaction_picture(&emoji, px(22.)))
                .child(count.to_string())
                .on_click(cx.listener(move |this, _, _, cx| this.pick(emoji.clone(), cx)))
        });

        let store = self.store.read(cx);
        let reactors = picked.as_ref().and_then(|emoji| store.reactors(message, emoji));
        let session = self.session.read(cx);
        let cache = session.cache();
        let people = reactors.map(|reactors| {
            reactors.users.iter().map(|user| {
                let look = match (cache, guild) {
                    (Some(cache), Some(guild)) => members::author_look(cache, guild, user.id, 64),
                    _ => None,
                };
                let name = look.as_ref().and_then(|look| look.name.clone()).or_else(|| user.global_name.clone()).unwrap_or_else(|| user.name.clone());
                let avatar = look.as_ref().and_then(|look| look.avatar_url.clone()).unwrap_or_else(|| avatar_url(user.id, user.avatar, 64));
                let color = look.and_then(|look| look.color).map(|color| Hsla::from(rgb(color)));
                // Bots still have their four-digit tag.
                let username = match user.discriminator {
                    0 => user.name.clone(),
                    tag => format!("{}#{tag:04}", user.name),
                };
                div()
                    .px_2()
                    .py(px(6.))
                    .flex()
                    .items_center()
                    .gap_3()
                    .rounded(px(8.))
                    .hover(|style| style.bg(c.hover))
                    .child(Avatar::new(avatar, name.clone(), user.id.get()).size(px(36.)))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .min_w_0()
                            .child(div().font_weight(FontWeight::MEDIUM).truncate().when_some(color, |this, color| this.text_color(color)).child(name))
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap_1()
                                    .text_size(px(12.))
                                    .text_color(c.text_muted)
                                    .child(username)
                                    .when(user.bot, |this| this.child(app_tag(members::verified_bot(user), ("reactor-app-tag", user.id.get())))),
                            ),
                    )
            })
        });
        let status = match reactors {
            None => Some("Loading…".into()),
            Some(reactors) if reactors.users.is_empty() && reactors.loading => Some("Loading…".into()),
            Some(reactors) => reactors.error.clone(),
        };
        let more = reactors.is_some_and(|reactors| reactors.loading && !reactors.users.is_empty());

        let dialog = div()
            .id("reactions-dialog")
            .w(px(600.))
            .h(px(540.))
            .max_w_full()
            .max_h_full()
            .flex()
            .flex_col()
            .rounded(px(12.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .px_6()
                    .py_4()
                    .flex()
                    .items_center()
                    .border_b_1()
                    .border_color(c.border)
                    .child(div().flex_1().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Reactions"))
                    .child(
                        div()
                            .id("reactions-close")
                            .p_1()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(|style| style.text_color(c.text))
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                            .child(Icon::new(IconName::X).size(px(22.))),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .child(div().id("reaction-tabs").w(px(130.)).flex_none().p_3().flex().flex_col().gap_1().overflow_y_scroll().border_r_1().border_color(c.border).children(tabs))
                    .child(
                        div()
                            .id("reactors")
                            .flex_1()
                            .min_w_0()
                            .p_3()
                            .overflow_y_scroll()
                            .children(people.into_iter().flatten())
                            .when(more, |this| this.child(div().p_2().text_size(px(13.)).text_color(c.text_muted).child("Loading more…")))
                            .children(status.map(|status: SharedString| div().p_2().text_size(px(14.)).text_color(c.text_muted).child(status))),
                    ),
            );

        div()
            .id("reactions-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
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
