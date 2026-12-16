//! Searching the server's messages from the chat header, with Discord's
//! `from:`, `in:`, `has:`, `mentions:` and `pinned:` filters. Results open
//! under the box, a page at a time.

use std::rc::Rc;
use std::time::{Duration, Instant};

use botcord_core::{
    messages::ChatMessage,
    search::{self, Lookup, PAGE, Query, Searched},
    session::{self, ApiError, Cache},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Escape, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use twilight_model::id::{Id, marker::GuildMarker};

use super::{found::{self, Card}, scroll_list::ScrollList};
use crate::{session::SessionModel, theme::ActiveColors, zoom::px};

enum Results {
    Loading,
    /// Discord is still indexing the server.
    Indexing,
    Found { total: u64, messages: Vec<Rc<ChatMessage>> },
    Failed(SharedString),
}

pub struct SearchPanel {
    session: Entity<SessionModel>,
    pub input: Entity<InputState>,
    guild: Option<Id<GuildMarker>>,
    query: Option<Query>,
    offset: u32,
    results: Results,
    open: bool,
    /// Bumped on every search, so a late answer for an older one is dropped.
    generation: u64,
    closed_at: Option<Instant>,
    _subscriptions: Vec<Subscription>,
}

/// A member or channel by name, for `from:` and `in:`.
fn find(cache: &Cache, guild: Id<GuildMarker>, lookup: Lookup, name: &str) -> Option<u64> {
    let name = name.to_lowercase();
    match lookup {
        Lookup::Member => cache.guild_members(guild)?.iter().find_map(|user| {
            let member = cache.member(guild, *user);
            let account = cache.user(*user);
            let names = [member.as_ref().and_then(|member| member.nick().map(str::to_lowercase)), account.as_ref().map(|user| user.name.to_lowercase()), account.as_ref().and_then(|user| user.global_name.as_ref().map(|name| name.to_lowercase()))];
            names.iter().flatten().any(|found| *found == name).then_some(user.get())
        }),
        Lookup::Channel => cache.guild_channels(guild)?.iter().find(|channel| cache.channel(**channel).and_then(|channel| channel.name.clone()).is_some_and(|found| found.to_lowercase() == name)).map(|id| id.get()),
    }
}

impl SearchPanel {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("Search"));
        let subscriptions = vec![
            cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
                match event {
                    InputEvent::PressEnter { .. } => this.start(cx),
                    InputEvent::Focus => this.reopen(cx),
                    _ => {}
                }
            }),
            // Another server's channel clears it.
            cx.observe(&session, |this, session, cx| {
                let guild = session.read(cx).selected_guild;
                if this.guild.is_some() && guild != this.guild {
                    this.guild = None;
                    this.open = false;
                    cx.notify();
                }
            }),
        ];
        Self { session, input, guild: None, query: None, offset: 0, results: Results::Loading, open: false, generation: 0, closed_at: None, _subscriptions: subscriptions }
    }

    pub fn is_open(&self) -> bool {
        self.open
    }

    /// Searches for what's typed.
    fn start(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value().trim().to_owned();
        let model = self.session.read(cx);
        let (Some(guild), Some(cache)) = (model.selected_guild, model.cache().cloned()) else { return };
        if text.is_empty() {
            return;
        }
        let oldest_first = self.query.as_ref().is_some_and(|query| query.oldest_first);
        self.guild = Some(guild);
        self.open = true;
        match Query::parse(&text, |lookup, name| find(&cache, guild, lookup, name)) {
            Ok(query) => {
                self.query = Some(Query { oldest_first, ..query });
                self.offset = 0;
                self.fetch(cx);
            }
            Err(problem) => self.results = Results::Failed(problem.into()),
        }
        cx.notify();
    }

    fn fetch(&mut self, cx: &mut Context<Self>) {
        let (Some(guild), Some(query), Some(api)) = (self.guild, self.query.clone(), self.session.read(cx).api()) else { return };
        self.generation += 1;
        let generation = self.generation;
        if !matches!(self.results, Results::Indexing) {
            self.results = Results::Loading;
        }
        let request = session::runtime().spawn(search::search(&api, guild, &query, self.offset));
        cx.spawn(async move |this, cx| {
            let result = request.await.unwrap_or_else(|error| Err(ApiError::Network(error.to_string())));
            let retry = this
                .update(cx, |this, cx| {
                    if this.generation != generation {
                        return None;
                    }
                    let retry = match result {
                        Ok(Searched::Found(found)) => {
                            this.results = Results::Found { total: found.total, messages: found.messages.iter().map(|message| Rc::new(ChatMessage::from_message(message))).collect() };
                            None
                        }
                        Ok(Searched::Indexing(after)) => {
                            this.results = Results::Indexing;
                            Some(after)
                        }
                        Err(ApiError::Forbidden) => {
                            this.results = Results::Failed("The bot can't search this server. It needs Read Message History.".into());
                            None
                        }
                        Err(error) => {
                            this.results = Results::Failed(format!("Couldn't search: {error}").into());
                            None
                        }
                    };
                    cx.notify();
                    retry
                })
                .ok()
                .flatten();
            // Discord says when to ask again while it indexes.
            if let Some(after) = retry {
                cx.background_executor().timer(Duration::from_secs_f64(after)).await;
                this.update(cx, |this, cx| {
                    if this.generation == generation && this.open {
                        this.fetch(cx);
                    }
                })
                .ok();
            }
        })
        .detach();
        cx.notify();
    }

    fn page(&mut self, forward: bool, cx: &mut Context<Self>) {
        self.offset = if forward { self.offset + PAGE } else { self.offset.saturating_sub(PAGE) };
        self.fetch(cx);
    }

    fn sort(&mut self, oldest_first: bool, cx: &mut Context<Self>) {
        if let Some(query) = &mut self.query
            && query.oldest_first != oldest_first
        {
            query.oldest_first = oldest_first;
            self.offset = 0;
            self.fetch(cx);
        }
    }

    /// Shows the last results again when the box is clicked.
    fn reopen(&mut self, cx: &mut Context<Self>) {
        let fresh = self.closed_at.is_none_or(|at| at.elapsed() > Duration::from_millis(250));
        if !self.open && fresh && self.query.is_some() && self.guild == self.session.read(cx).selected_guild {
            self.open = true;
            cx.notify();
        }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            self.closed_at = Some(Instant::now());
            cx.notify();
        }
    }
}

impl Render for SearchPanel {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let c = cx.colors();
        let session = self.session.clone();
        let guild = self.guild;
        let entity = cx.entity();
        let oldest_first = self.query.as_ref().is_some_and(|query| query.oldest_first);
        let (title, rows, note): (String, Vec<AnyElement>, Option<SharedString>) = match &self.results {
            Results::Loading => ("Searching…".into(), Vec::new(), None),
            Results::Indexing => ("Searching…".into(), Vec::new(), Some("Discord is still getting this server ready to search. It tries again by itself in a moment.".into())),
            Results::Failed(problem) => ("Search".into(), Vec::new(), Some(problem.clone())),
            Results::Found { total, messages } => {
                let rows = messages
                    .iter()
                    .map(|message| {
                        let (channel, id) = (message.channel_id, message.id);
                        let jump: found::Action = Rc::new({
                            let (session, entity) = (session.clone(), entity.clone());
                            move |_, cx| {
                                entity.update(cx, |this, cx| this.close(cx));
                                session.update(cx, |session, cx| session.go_to(guild, channel, Some(id), cx));
                            }
                        });
                        Card { key: "found", message: message.clone(), guild, show_place: true, on_jump: jump, on_remove: None }.render(&session, cx)
                    })
                    .collect();
                let title = match total {
                    1 => "1 Result".to_owned(),
                    total => format!("{total} Results"),
                };
                (title, rows, (*total == 0).then(|| "Nothing matched. Try fewer words or filters.".into()))
            }
        };
        let total = match &self.results {
            Results::Found { total, .. } => *total,
            _ => 0,
        };
        let pages = total.div_ceil(u64::from(PAGE)).min(u64::from(search::MOST_OFFSET / PAGE + 1));
        let page = u64::from(self.offset / PAGE) + 1;
        let tab = |id: &'static str, label: &'static str, on: bool| {
            div()
                .id(id)
                .px_2()
                .py(px(2.))
                .rounded(px(4.))
                .text_size(px(13.))
                .cursor_pointer()
                .when(on, |this| this.bg(c.selected).text_color(c.text))
                .when(!on, |this| this.text_color(c.text_muted).hover(|style| style.text_color(c.text)))
                .child(label)
        };
        let pager_button = |id: &'static str, label: &'static str, enabled: bool| {
            div()
                .id(id)
                .h(px(30.))
                .px_3()
                .flex()
                .items_center()
                .rounded(px(6.))
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .bg(c.card)
                .border_1()
                .border_color(c.border)
                .when(enabled, |this| this.cursor_pointer().hover(|style| style.bg(c.hover)))
                .when(!enabled, |this| this.opacity(0.4))
                .child(label)
        };
        let header = div()
            .h(px(52.))
            .flex_none()
            .px_4()
            .flex()
            .items_center()
            .gap_2()
            .border_b_1()
            .border_color(c.border)
            .child(Icon::new(IconName::Search).size(px(18.)))
            .child(div().flex_1().font_weight(FontWeight::BOLD).child(title))
            .child(tab("search-newest", "Newest", !oldest_first).on_click(cx.listener(|this, _, _, cx| this.sort(false, cx))))
            .child(tab("search-oldest", "Oldest", oldest_first).on_click(cx.listener(|this, _, _, cx| this.sort(true, cx))))
            .child(
                div()
                    .id("close-search")
                    .ml_2()
                    .cursor_pointer()
                    .text_color(c.text_muted)
                    .hover(|style| style.text_color(c.text))
                    .child(Icon::new(IconName::X).size(px(18.)))
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx))),
            );
        let pager = (pages > 1).then(|| {
            div()
                .flex_none()
                .px_4()
                .py_2()
                .flex()
                .items_center()
                .justify_between()
                .border_t_1()
                .border_color(c.border)
                .child(pager_button("search-back", "Back", page > 1).when(page > 1, |this| this.on_click(cx.listener(|this, _, _, cx| this.page(false, cx)))))
                .child(div().text_size(px(13.)).text_color(c.text_muted).child(format!("Page {page} of {pages}")))
                .child(pager_button("search-next", "Next", page < pages).when(page < pages, |this| this.on_click(cx.listener(|this, _, _, cx| this.page(true, cx)))))
        });
        div()
            .id("search-results")
            .absolute()
            .top(px(52.))
            .right(px(12.))
            .w(px(480.))
            .bottom(px(16.))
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
                div().flex_1().min_h_0().child(ScrollList::new(
                    "search-rows",
                    div().pt_2().pb_3().px_2().flex().flex_col().gap_3().children(rows).when_some(note, |this, note| {
                        this.child(div().px_4().pt_6().pb_4().w_full().text_align(TextAlign::Center).text_color(c.text_muted).child(note))
                    }),
                )),
            )
            .children(pager)
            .into_any_element()
    }
}
