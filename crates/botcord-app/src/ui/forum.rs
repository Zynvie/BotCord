//! A forum channel: its posts as cards, with search, sorting and tag
//! filters, like Discord. A post opens beside the list.

use botcord_core::{
    messages::{self, Body},
    threads::{self, PostOrder, Tag, Thread},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use jiff::tz::TimeZone;
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, MessageMarker, TagMarker},
};

use super::{
    chat::{look, reaction_picture, tag_chip, tag_color, written_out},
    scroll_list::ScrollList,
};
use crate::{
    session::{Archived, SessionModel},
    theme::ActiveColors,
};

pub struct ForumView {
    session: Entity<SessionModel>,
    search: Entity<InputState>,
    order: PostOrder,
    tag: Option<Id<TagMarker>>,
    /// The forum shown, to start over when another opens.
    forum: Option<Id<ChannelMarker>>,
    _subscriptions: Vec<Subscription>,
}

impl ForumView {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search or create a post…"));
        let subscriptions = vec![
            cx.observe(&session, |this, _, cx| this.follow_selection(cx)),
            cx.subscribe(&search, |this, _, event: &InputEvent, cx| match event {
                // Enter starts a post with what was typed as its title.
                InputEvent::PressEnter { .. } => this.new_post(cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
            // Previews of first messages arrive through the store.
            cx.observe(&session.read(cx).messages.clone(), |_, _, cx| cx.notify()),
        ];
        Self { session, search, order: PostOrder::default(), tag: None, forum: None, _subscriptions: subscriptions }
    }

    /// The forum open in the main pane, if one is.
    fn open_forum(&self, cx: &App) -> Option<Id<ChannelMarker>> {
        let model = self.session.read(cx);
        if model.home {
            return None;
        }
        let channel = model.selected_channel()?;
        let kind = model.cache()?.channel(channel)?.kind;
        threads::is_forum(kind).then_some(channel)
    }

    fn follow_selection(&mut self, cx: &mut Context<Self>) {
        let forum = self.open_forum(cx);
        if forum == self.forum {
            return;
        }
        self.forum = forum;
        self.tag = None;
        if let Some(forum) = forum {
            // Older posts are archived threads, which only the API has.
            self.session.update(cx, |session, cx| session.load_archived(forum, cx));
        }
        cx.notify();
    }

    fn new_post(&mut self, cx: &mut Context<Self>) {
        let Some(forum) = self.forum else { return };
        let title = self.search.read(cx).value().trim().to_owned();
        self.session.update(cx, |session, cx| session.start_new_thread(forum, None, title, cx));
    }

    /// The forum's posts: active ones from the cache, then archived ones.
    fn posts(&self, forum: Id<ChannelMarker>, cx: &App) -> (Vec<Thread>, bool) {
        let model = self.session.read(cx);
        let mut posts = match (model.cache(), model.selected_guild) {
            (Some(cache), Some(guild)) => threads::active_threads(cache, guild, forum),
            _ => Vec::new(),
        };
        let loading = match model.archived.get(&forum) {
            Some(Archived::Loaded(archived)) => {
                posts.extend(archived.iter().filter(|post| !posts.iter().any(|known| known.id == post.id)).cloned().collect::<Vec<_>>());
                false
            }
            Some(Archived::Loading) | None => true,
            Some(Archived::Failed(_)) => false,
        };
        (posts, loading)
    }
}

impl Render for ForumView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let Some(forum) = self.forum else { return div().flex_1().into_any_element() };
        let query = self.search.read(cx).value().to_string();
        let (posts, loading) = self.posts(forum, cx);
        let total = posts.len();
        let posts = threads::list_posts(posts, &query, self.tag, self.order);
        let tags = self.session.read(cx).cache().map(|cache| threads::forum_tags(cache, forum)).unwrap_or_default();

        // Each card shows its post's first message, which has the post's id.
        let store = self.session.read(cx).messages.clone();
        let previews: Vec<_> = posts
            .iter()
            .map(|post| store.update(cx, |store, cx| store.preview(post.id, post.id.cast::<MessageMarker>(), cx)))
            .collect();

        let toolbar = div()
            .flex()
            .items_center()
            .gap_3()
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .child(Input::new(&self.search).prefix(Icon::new(IconName::Search).size(px(16.)).text_color(c.text_muted)).cleanable(true)),
            )
            .child(
                div()
                    .id("new-post")
                    .flex_none()
                    .h(px(36.))
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(8.))
                    .bg(c.accent)
                    .text_color(white())
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .hover(|style| style.opacity(0.9))
                    .child(Icon::new(IconName::MessageSquarePlus).size(px(18.)))
                    .child("New Post")
                    .on_click(cx.listener(|this, _, _, cx| this.new_post(cx))),
            );

        let order = self.order;
        let filters = div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap_2()
            .child(
                div()
                    .id("post-order")
                    .h(px(28.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .rounded(px(6.))
                    .bg(c.card)
                    .text_size(px(13.))
                    .font_weight(FontWeight::MEDIUM)
                    .cursor_pointer()
                    .hover(|style| style.bg(c.hover))
                    .child(Icon::new(IconName::ArrowDownUp).size(px(14.)).text_color(c.text_muted))
                    .child(order.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.order = order.other();
                        cx.notify();
                    })),
            )
            .when(!tags.is_empty(), |this| {
                this.child(div().w(px(1.)).h(px(20.)).bg(c.border))
                    .child(Icon::new(IconName::Tag).size(px(16.)).text_color(c.text_muted))
                    .child(self.filter_chip(None, "All".into(), cx))
                    .children(tags.iter().map(|tag| self.filter_chip(Some(tag.id), tag.name.clone().into(), cx)))
            });

        let open = self.session.read(cx).open_thread;
        let cards: Vec<_> = posts
            .iter()
            .zip(previews)
            .map(|(post, preview)| self.post_card(post, preview, &tags, open == Some(post.id), cx).into_any_element())
            .collect();
        let empty = cards.is_empty().then(|| {
            let text = if loading {
                "Loading posts…"
            } else if total == 0 {
                "No posts yet. Start the first one!"
            } else {
                "No posts match."
            };
            div().py_8().flex().justify_center().text_color(c.text_muted).child(text)
        });
        let footer = (loading && !cards.is_empty())
            .then(|| div().py_3().flex().justify_center().text_size(px(13.)).text_color(c.text_muted).child("Loading older posts…"));

        div()
            .flex_1()
            .min_h_0()
            .child(ScrollList::new(
                "forum-posts",
                div()
                    .w_full()
                    .flex()
                    .justify_center()
                    .child(
                        div()
                            .w_full()
                            .max_w(px(900.))
                            .px_4()
                            .py_4()
                            .flex()
                            .flex_col()
                            .gap_3()
                            .child(toolbar)
                            .child(filters)
                            .children(cards)
                            .children(empty)
                            .children(footer),
                    ),
            ))
            .into_any_element()
    }
}

impl ForumView {
    fn filter_chip(&self, tag: Option<Id<TagMarker>>, name: SharedString, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let picked = self.tag == tag;
        let id = tag.map_or(0, |tag| tag.get());
        div()
            .id(("forum-tag", id))
            .h(px(24.))
            .px_2()
            .flex()
            .items_center()
            .rounded(px(12.))
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .cursor_pointer()
            .map(|this| match (picked, tag) {
                (true, Some(tag)) => this.bg(tag_color(tag).opacity(0.3)).text_color(tag_color(tag)),
                (true, None) => this.bg(c.accent).text_color(white()),
                (false, Some(tag)) => this.bg(tag_color(tag).opacity(0.12)).text_color(tag_color(tag)).hover(move |style| style.bg(tag_color(tag).opacity(0.2))),
                (false, None) => this.bg(c.card).hover(|style| style.bg(c.hover)),
            })
            .child(name)
            .on_click(cx.listener(move |this, _, _, cx| {
                // Clicking the picked tag again shows everything.
                this.tag = if this.tag == tag { None } else { tag };
                cx.notify();
            }))
    }

    fn post_card(
        &self,
        post: &Thread,
        preview: Option<std::rc::Rc<botcord_core::messages::ChatMessage>>,
        tags: &[Tag],
        selected: bool,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let c = cx.colors();
        let model = self.session.read(cx);
        let unread = model.unread.is_unread(post.id.get());
        let guild = model.selected_guild;
        let now = messages::now_micros();
        let post_tags: Vec<_> = tags.iter().filter(|tag| post.tags.contains(&tag.id)).collect();
        let first = preview.as_ref().map(|message| {
            let look = look(&message.author, guild, &self.session, cx);
            let text = match &message.body {
                Body::Text(text) if !text.trim().is_empty() => {
                    written_out(&botcord_core::markdown::plain(text), &message.mentions, guild, &self.session, now, &TimeZone::system(), cx)
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                }
                Body::Text(_) if !message.attachments.is_empty() => "Sent an attachment".into(),
                Body::Text(_) => String::new(),
                Body::System(text) => text.clone(),
            };
            div()
                .flex()
                .gap_1()
                .min_w_0()
                .text_size(px(14.))
                .child(div().flex_none().font_weight(FontWeight::MEDIUM).text_color(look.color.unwrap_or(c.text)).child(format!("{}:", look.name)))
                .child(div().min_w_0().truncate().text_color(c.text_muted).child(text))
        });
        let reactions = preview.as_ref().map(|message| message.reactions.clone()).unwrap_or_default();
        let top = reactions.iter().max_by_key(|reaction| reaction.count).cloned();
        let count: u64 = reactions.iter().map(|reaction| reaction.count).sum();
        let meta = div()
            .flex()
            .items_center()
            .gap_3()
            .text_size(px(13.))
            .text_color(c.text_muted)
            .child(div().flex().items_center().gap_1().child(Icon::new(IconName::MessageCircle).size(px(14.))).child(post.message_count.to_string()))
            .child(messages::format_ago(post.active_at(), now))
            .when_some(top, |this, top| {
                this.child(
                    div()
                        .h(px(22.))
                        .px_2()
                        .flex()
                        .items_center()
                        .gap_1()
                        .rounded(px(6.))
                        .border_1()
                        .border_color(c.border)
                        .child(reaction_picture(&top.emoji, px(14.)))
                        .child(count.to_string()),
                )
            });
        let (session, id) = (self.session.clone(), post.id);
        div()
            .id(("post", post.id.get()))
            .p_4()
            .flex()
            .flex_col()
            .gap_2()
            .rounded(px(10.))
            .bg(c.card)
            .border_1()
            .border_color(if selected { c.accent } else { c.border })
            .cursor_pointer()
            .hover(|style| style.bg(c.hover))
            .when(post.archived, |this| this.opacity(0.75))
            .on_click(move |_, _, cx| session.update(cx, |session, cx| session.open_thread(id, cx)))
            .when(post.pinned || !post_tags.is_empty() || unread || post.archived, |this| {
                this.child(
                    div()
                        .flex()
                        .flex_wrap()
                        .items_center()
                        .gap_1()
                        .when(post.pinned, |this| this.child(Icon::new(IconName::Pin).size(px(14.)).text_color(c.text_muted)))
                        .children(post_tags.iter().map(|tag| tag_chip(tag, cx)))
                        .when(unread && !post.archived, |this| {
                            this.child(div().h(px(18.)).px_1().flex().items_center().rounded(px(4.)).bg(c.danger).text_color(white()).text_size(px(11.)).font_weight(FontWeight::BOLD).child("NEW"))
                        })
                        .when(post.archived, |this| {
                            this.child(div().h(px(18.)).px_1().flex().items_center().rounded(px(4.)).border_1().border_color(c.border).text_color(c.text_muted).text_size(px(11.)).font_weight(FontWeight::BOLD).child("ARCHIVED"))
                        }),
                )
            })
            .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(post.name.clone()))
            .children(first)
            .child(meta)
    }
}
