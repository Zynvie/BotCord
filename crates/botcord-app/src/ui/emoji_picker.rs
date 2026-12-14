//! The emoji picker by the message box, laid out like Discord's: a search
//! box and skin tone at the top, servers and categories down the left, the
//! emoji in a grid, and the one under the pointer named at the bottom.

use std::{cell::Cell, collections::HashMap, rc::Rc};

use botcord_core::{
    emoji::{self, Category},
    guilds::{self, GuildSummary, ServerEmoji, ServerEmojis},
    messages::{self, ReactionEmoji, Sticker},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, MessageMarker},
};

use crate::{
    assets,
    session::{SessionModel, Status},
    settings::AppSettings,
    theme::ActiveColors,
    ui::stickers::StickerView,
    ui::tooltip::{Side, Tooltip, TooltipExt as _},
};

const WIDTH: f32 = 498.;
const HEIGHT: f32 = 444.;
const COLUMNS: usize = 9;
const CELL: f32 = 48.;
const PICTURE: f32 = 32.;
const HEADER: f32 = 32.;
/// The raised hand, shown in the skin tone picked.
const TONE_HAND: &str = "\u{270b}";

/// What the picker tells the message box.
pub enum PickerEvent {
    /// Put `text` in the message box. `close` is false while Shift is held,
    /// for picking several.
    Picked { text: SharedString, close: bool },
    /// Send this sticker now, with what's in the message box.
    Sticker(Sticker),
    /// React to a message with this emoji.
    React { channel: Id<ChannelMarker>, message: Id<MessageMarker>, emoji: ReactionEmoji },
    Closed,
}

/// The picker's tabs, in Discord's order.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Tab {
    Stickers,
    Emoji,
}

const STICKER_COLUMNS: usize = 4;
const STICKER_CELL: f32 = 108.;
const STICKER_PICTURE: f32 = 96.;

/// One emoji in the grid.
#[derive(Clone)]
pub(super) struct Item {
    /// What goes in the message box.
    pub text: SharedString,
    /// How it's kept in the recent emoji: a Unicode emoji without its skin
    /// tone, or a custom emoji written out.
    pub key: SharedString,
    /// Its picture, or `None` to draw the text.
    pub picture: Option<SharedString>,
    /// The picture moving, for animated custom emoji under the pointer.
    moving: Option<SharedString>,
    pub name: SharedString,
    /// The server a custom emoji is from.
    pub from: Option<SharedString>,
    usable: bool,
}

enum SectionIcon {
    Icon(IconName),
    Server(GuildSummary),
}

struct Section {
    label: SharedString,
    icon: SectionIcon,
    items: Vec<Item>,
}

#[derive(Clone, Copy)]
enum Row {
    Header(usize),
    /// Up to a row's worth of a section's items, from `start`.
    Emoji { section: usize, start: usize },
    Nothing,
}

pub struct EmojiPicker {
    session: Entity<SessionModel>,
    open: bool,
    channel: Option<Id<ChannelMarker>>,
    search: Entity<InputState>,
    focus: FocusHandle,
    /// The sections without a search, kept to search in.
    sections: Rc<Vec<Section>>,
    /// What the grid shows: the sections, or one with what was searched for.
    shown: Rc<Vec<Section>>,
    rows: Rc<Vec<Row>>,
    list: ListState,
    hovered: Option<Item>,
    choosing_tone: bool,
    list_hovered: bool,
    /// Where the emoji button is, to hang above it.
    button: Rc<Cell<Option<Bounds<Pixels>>>>,
    sticker_button: Rc<Cell<Option<Bounds<Pixels>>>>,
    tab: Tab,
    /// The open server and its stickers, or `None` outside servers.
    stickers: Option<(GuildSummary, Vec<Sticker>)>,
    /// Views for the stickers shown, dropped when it closes so they stop.
    sticker_views: HashMap<u64, Entity<StickerView>>,
    hovered_sticker: Option<Sticker>,
    /// The message being reacted to, and where the picker opened for it,
    /// or `None` when picking for the message box.
    reacting: Option<(Id<ChannelMarker>, Id<MessageMarker>, Point<Pixels>)>,
    _subscriptions: Vec<Subscription>,
}

impl EventEmitter<PickerEvent> for EmojiPicker {}

impl EmojiPicker {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Find the perfect emoji"));
        let subscriptions = vec![cx.subscribe_in(&search, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::Change => this.show_search(cx),
            InputEvent::PressEnter { .. } if this.tab == Tab::Stickers => {
                if let Some(sticker) = this.shown_stickers(cx).into_iter().next() {
                    this.send_sticker(sticker, cx);
                }
            }
            InputEvent::PressEnter { .. } => {
                let first = this.shown.iter().flat_map(|section| &section.items).find(|item| item.usable).cloned();
                if let Some(item) = first {
                    this.pick(&item, !window.modifiers().shift, window, cx);
                }
            }
            _ => {}
        })];
        Self {
            session,
            open: false,
            channel: None,
            search,
            focus: cx.focus_handle(),
            sections: Rc::default(),
            shown: Rc::default(),
            rows: Rc::default(),
            list: ListState::new(0, ListAlignment::Top, px(200.)),
            hovered: None,
            choosing_tone: false,
            list_hovered: false,
            button: Rc::default(),
            sticker_button: Rc::default(),
            tab: Tab::Emoji,
            stickers: None,
            sticker_views: HashMap::new(),
            hovered_sticker: None,
            reacting: None,
            _subscriptions: subscriptions,
        }
    }

    /// The tab showing, if it's open.
    pub fn open_tab(&self) -> Option<Tab> {
        self.open.then_some(self.tab)
    }

    /// Records where the emoji and sticker buttons are, from the message
    /// box's layout.
    pub fn button_bounds(&self, tab: Tab) -> Rc<Cell<Option<Bounds<Pixels>>>> {
        match tab {
            Tab::Emoji => self.button.clone(),
            Tab::Stickers => self.sticker_button.clone(),
        }
    }

    /// Opens it on `tab`, switches to `tab`, or closes it if `tab` is open.
    pub fn toggle(&mut self, channel: Option<Id<ChannelMarker>>, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.open && self.tab == tab && self.reacting.is_none() {
            self.close(cx);
            return;
        }
        self.reacting = None;
        self.tab = tab;
        self.open = true;
        self.channel = channel;
        self.choosing_tone = false;
        self.search.update(cx, |search, cx| {
            search.set_value("", window, cx);
            search.set_placeholder(placeholder(tab), window, cx);
            search.focus(window, cx);
        });
        self.build(cx);
        self.list.scroll_to(ListOffset::default());
        cx.notify();
    }

    /// Opens it at `at` to pick an emoji to react to a message with.
    pub fn react_to(&mut self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        self.open = false;
        self.toggle(Some(channel), Tab::Emoji, window, cx);
        self.reacting = Some((channel, message, at));
    }

    pub fn close(&mut self, cx: &mut Context<Self>) {
        if self.open {
            self.open = false;
            self.hovered = None;
            self.hovered_sticker = None;
            self.sticker_views.clear();
            cx.emit(PickerEvent::Closed);
            cx.notify();
        }
    }

    /// Gathers every emoji, in Discord's order: the recent ones, each
    /// server's, then the Unicode categories.
    fn build(&mut self, cx: &mut Context<Self>) {
        let tone = AppSettings::skin_tone(cx);
        let servers = self.servers(cx);
        let names = custom_names(&servers);
        let mut by_code: HashMap<String, Item> = HashMap::new();
        let mut sections = Vec::new();
        let mut server_sections = Vec::new();
        for server in &servers {
            let from: SharedString = server.guild.name.clone().into();
            let items: Vec<Item> = server
                .emoji
                .iter()
                .map(|emoji| {
                    let item = custom_item(emoji, &from, &names);
                    by_code.insert(emoji.code(), item.clone());
                    item
                })
                .collect();
            server_sections.push(Section { label: from, icon: SectionIcon::Server(server.guild.clone()), items });
        }

        let recent: Vec<Item> = AppSettings::recent_emoji(cx)
            .iter()
            .filter_map(|key| match emoji::entry(key) {
                Some(entry) => Some(unicode_item(entry, tone)),
                None => by_code.get(key).cloned(),
            })
            .collect();
        if !recent.is_empty() {
            sections.push(Section { label: "Frequently Used".into(), icon: SectionIcon::Icon(IconName::Clock), items: recent });
        }
        sections.extend(server_sections);
        for category in Category::ALL {
            // Ones too new for Twemoji are left out, as Discord does.
            let items = emoji::all().iter().filter(|entry| entry.category == category).map(|entry| unicode_item(entry, tone)).filter(|item| item.picture.is_some()).collect();
            sections.push(Section { label: category.label().into(), icon: SectionIcon::Icon(category_icon(category)), items });
        }
        self.sections = Rc::new(sections);
        self.stickers = self.channel.and_then(|channel| {
            let model = self.session.read(cx);
            guilds::server_stickers(model.cache()?, channel)
        });
        self.show_search(cx);
    }

    /// The open server's stickers whose names match the search.
    fn shown_stickers(&self, cx: &App) -> Vec<Sticker> {
        let query = self.search.read(cx).value().trim().to_lowercase();
        let Some((_, stickers)) = &self.stickers else { return Vec::new() };
        stickers.iter().filter(|sticker| sticker.name.to_lowercase().contains(&query)).cloned().collect()
    }

    fn send_sticker(&mut self, sticker: Sticker, cx: &mut Context<Self>) {
        cx.emit(PickerEvent::Sticker(sticker));
        self.close(cx);
    }

    fn set_tab(&mut self, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.tab != tab {
            self.tab = tab;
            self.search.update(cx, |search, cx| search.set_placeholder(placeholder(tab), window, cx));
            self.choosing_tone = false;
            self.search.update(cx, |search, cx| search.set_value("", window, cx));
            self.show_search(cx);
            self.list.scroll_to(ListOffset::default());
        }
        self.search.update(cx, |search, cx| search.focus(window, cx));
    }

    fn servers(&self, cx: &App) -> Vec<ServerEmojis> {
        let model = self.session.read(cx);
        let (Some(cache), Status::Ready(user)) = (model.cache(), &model.status) else { return Vec::new() };
        guilds::server_emojis(cache, self.channel, Id::new(user.id), &model.guild_order)
    }

    /// Shows what matches the search, or every section without one.
    fn show_search(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().trim_matches(':').to_lowercase();
        self.shown = if query.is_empty() {
            self.sections.clone()
        } else {
            let tone = AppSettings::skin_tone(cx);
            // Server emoji first, the ones that can be used before the rest.
            let mut custom: Vec<Item> = self
                .sections
                .iter()
                .filter(|section| matches!(section.icon, SectionIcon::Server(_)))
                .flat_map(|section| &section.items)
                .filter(|item| item.name.to_lowercase().contains(&query))
                .cloned()
                .collect();
            custom.sort_by_key(|item| !item.usable);
            let unicode = emoji::search(&query, 200).into_iter().map(|entry| unicode_item(entry, tone)).filter(|item| item.picture.is_some());
            let items = custom.into_iter().chain(unicode).collect();
            Rc::new(vec![Section { label: "Search Results".into(), icon: SectionIcon::Icon(IconName::Search), items }])
        };
        let searching = !query.is_empty();
        let mut rows = Vec::new();
        for (ix, section) in self.shown.iter().enumerate() {
            if !searching {
                rows.push(Row::Header(ix));
            }
            rows.extend((0..section.items.len()).step_by(COLUMNS).map(|start| Row::Emoji { section: ix, start }));
        }
        if rows.is_empty() {
            rows.push(Row::Nothing);
        }
        self.rows = Rc::new(rows);
        self.list.reset(self.rows.len());
        self.hovered = self.shown.first().and_then(|section| section.items.first()).cloned();
        cx.notify();
    }

    fn pick(&mut self, item: &Item, close: bool, window: &mut Window, cx: &mut Context<Self>) {
        if !item.usable {
            return;
        }
        AppSettings::used_emoji(&item.key, cx);
        if let Some((channel, message, _)) = self.reacting {
            // A server emoji's key is it written out, a Unicode one's text
            // has the skin tone in it.
            let emoji = if item.key.starts_with('<') { &item.key } else { &item.text };
            if let Some(emoji) = ReactionEmoji::parse(emoji) {
                cx.emit(PickerEvent::React { channel, message, emoji });
            }
        } else {
            cx.emit(PickerEvent::Picked { text: item.text.clone(), close });
        }
        if close {
            self.close(cx);
        } else {
            // Shift-picking keeps the search box typed in.
            self.search.update(cx, |search, cx| search.focus(window, cx));
        }
    }

    fn set_tone(&mut self, tone: u8, window: &mut Window, cx: &mut Context<Self>) {
        self.choosing_tone = false;
        self.search.update(cx, |search, cx| search.focus(window, cx));
        AppSettings::set_skin_tone(tone, cx);
        let top = self.list.logical_scroll_top();
        self.build(cx);
        self.list.scroll_to(top);
    }

    /// The section the top of the grid is in, lit up in the rail.
    fn current_section(&self) -> Option<usize> {
        let mut ix = self.list.logical_scroll_top().item_ix.min(self.rows.len().saturating_sub(1));
        loop {
            match self.rows.get(ix)? {
                Row::Header(section) | Row::Emoji { section, .. } => return Some(*section),
                Row::Nothing => ix = ix.checked_sub(1)?,
            }
        }
    }

    fn jump_to(&mut self, section: usize, cx: &mut Context<Self>) {
        if let Some(row) = self.rows.iter().position(|row| matches!(row, Row::Header(ix) if *ix == section)) {
            self.list.scroll_to(ListOffset { item_ix: row, offset_in_item: px(0.) });
            cx.notify();
        }
    }
}

impl Render for EmojiPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let c = cx.colors();
        let button = self.button.get().unwrap_or_default();
        let buttons = [self.button.clone(), self.sticker_button.clone()];

        let panel = div()
            .id("emoji-picker")
            .occlude()
            .track_focus(&self.focus)
            .w(px(WIDTH))
            .h(px(HEIGHT))
            .flex()
            .flex_col()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(c.sidebar)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                // The buttons close it themselves.
                if !buttons.iter().any(|button| button.get().is_some_and(|bounds| bounds.contains(&event.position))) {
                    this.close(cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    if this.choosing_tone {
                        this.choosing_tone = false;
                        cx.notify();
                    } else {
                        this.close(cx);
                    }
                    cx.stop_propagation();
                }
            }))
            .relative()
            .when(self.reacting.is_none(), |this| this.child(self.render_tabs(cx)))
            .child(self.render_top(cx))
            .when(self.tab == Tab::Emoji, |this| {
                this.child(div().flex_1().min_h_0().flex().child(self.render_rail(cx)).child(self.render_grid(cx)))
                    .child(self.render_preview(cx))
                    .children(self.render_tones(cx))
            })
            .when(self.tab == Tab::Stickers, |this| this.child(self.render_stickers(cx)).child(self.render_sticker_preview(cx)));

        // Above the button, its right edge level with the message box's,
        // or by the message when reacting.
        let place = match self.reacting {
            Some((_, _, at)) => anchored().position(at).anchor(Anchor::TopRight).offset(point(px(-8.), px(0.))),
            None => anchored().attach(button, Anchor::TopRight).anchor(Anchor::BottomRight).offset(point(px(16.), px(-24.))),
        };
        deferred(place.snap_to_window_with_margin(px(8.)).child(panel))
        .with_priority(4)
        .into_any_element()
    }
}

impl EmojiPicker {
    fn render_tabs(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let tab = |id: Tab, label: &'static str| {
            let on = self.tab == id;
            div()
                .id(label)
                .px_2()
                .py(px(2.))
                .rounded(px(4.))
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .text_color(if on { c.text } else { c.text_muted })
                .when(on, |this| this.bg(c.selected))
                .when(!on, |this| this.hover(|style| style.text_color(c.text).bg(c.hover)))
                .on_click(cx.listener(move |this, _, window, cx| this.set_tab(id, window, cx)))
                .child(label)
        };
        div()
            .flex_none()
            .px_4()
            .pt_3()
            .flex()
            .gap_2()
            .child(tab(Tab::Stickers, "Stickers"))
            .child(tab(Tab::Emoji, "Emoji"))
    }

    fn render_stickers(&mut self, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let notice = |text: &'static str| {
            div()
                .flex_1()
                .min_h_0()
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap_2()
                .text_color(c.text_muted)
                .child(Icon::new(IconName::Sticker).size(px(40.)))
                .child(text)
                .into_any_element()
        };
        let Some((guild, _)) = self.stickers.clone() else { return notice("Stickers can only be sent in servers.") };
        let shown = self.shown_stickers(cx);
        if shown.is_empty() {
            let searching = !self.search.read(cx).value().trim().is_empty();
            return notice(if searching { "No stickers match that search." } else { "This server has no stickers yet." });
        }
        let cells: Vec<AnyElement> = shown
            .into_iter()
            .map(|sticker| {
                let view = self
                    .sticker_views
                    .entry(sticker.id)
                    .or_insert_with(|| cx.new(|cx| StickerView::new(sticker.clone(), px(STICKER_PICTURE), cx)))
                    .clone();
                let (hover, click) = (sticker.clone(), sticker.clone());
                div()
                    .id(("sticker-pick", sticker.id as usize))
                    .flex_none()
                    .size(px(STICKER_CELL))
                    .p(px(6.))
                    .child(
                        div()
                            .size_full()
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(8.))
                            .cursor_pointer()
                            .hover(|style| style.bg(c.hover))
                            .child(view),
                    )
                    .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                        if *hovered {
                            this.hovered_sticker = Some(hover.clone());
                            cx.notify();
                        }
                    }))
                    .on_click(cx.listener(move |this, _, _, cx| this.send_sticker(click.clone(), cx)))
                    .into_any_element()
            })
            .collect();
        div()
            .flex_1()
            .min_h_0()
            .flex()
            .child(
                div().flex_none().w(px(48.)).h_full().py_2().flex().flex_col().items_center().bg(c.base).child(
                    div().size(px(32.)).rounded(px(4.)).bg(c.selected).flex().items_center().justify_center().child(server_icon(&guild, cx)),
                ),
            )
            .child(
                div()
                    .id("sticker-grid")
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .overflow_y_scroll()
                    .pl_2()
                    .pb_2()
                    .child(
                        div()
                            .h(px(HEADER))
                            .px_1()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(c.text_muted)
                            .child(div().size(px(16.)).child(server_icon(&guild, cx)))
                            .child(guild.name.to_uppercase()),
                    )
                    .child(div().w(px(STICKER_CELL * STICKER_COLUMNS as f32)).flex().flex_wrap().children(cells)),
            )
            .into_any_element()
    }

    fn render_sticker_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let from = self.stickers.as_ref().map(|(guild, _)| guild.name.clone()).unwrap_or_default();
        div().flex_none().h(px(48.)).px_4().flex().items_center().bg(c.base).when_some(self.hovered_sticker.clone(), |this, sticker| {
            this.child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(sticker.name))
                    .child(div().truncate().text_size(px(12.)).text_color(c.text_muted).child(format!("from {from}"))),
            )
        })
    }

    /// The skin tones to pick from, hanging over the grid from the button.
    fn render_tones(&self, cx: &mut Context<Self>) -> Option<impl IntoElement> {
        let c = cx.colors();
        let tone = AppSettings::skin_tone(cx);
        self.choosing_tone.then(|| {
            div()
                .id("skin-tones")
                .absolute()
                .top(px(44.))
                .right(px(8.))
                .p_1()
                .flex()
                .flex_col()
                .gap_1()
                .rounded(px(8.))
                .bg(c.tooltip)
                .border_1()
                .border_color(c.border)
                .shadow_lg()
                .children((0..=5u8).map(|option| {
                    let hand = hand(option);
                    div()
                        .id(("skin-tone", option as usize))
                        .size(px(32.))
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .cursor_pointer()
                        .when(option == tone, |this| this.bg(c.selected))
                        .hover(|style| style.bg(c.hover))
                        .on_click(cx.listener(move |this, _, window, cx| this.set_tone(option, window, cx)))
                        .child(picture(hand.picture.clone(), hand.text.clone(), px(24.), false))
                }))
        })
    }

    fn render_top(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let current = hand(AppSettings::skin_tone(cx));
        div()
            .relative()
            .flex_none()
            .h(px(52.))
            .px_4()
            .flex()
            .items_center()
            .gap_3()
            .border_b_1()
            .border_color(c.border)
            .child(div().flex_1().min_w_0().child(Input::new(&self.search).cleanable(true).prefix(Icon::new(IconName::Search).size(px(16.)).text_color(c.text_muted))))
            .when(self.tab == Tab::Emoji, |this| this.child(
                div()
                    .id("skin-tone-button")
                    .size(px(32.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|style| style.bg(c.hover))
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.choosing_tone = !this.choosing_tone;
                        cx.notify();
                    }))
                    .child(picture(current.picture, current.text, px(24.), false))
                    .with_tooltip("skin-tone-tip", Tooltip::text("Default Skin Tone").side(Side::Top)),
            ))
    }

    fn render_rail(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let current = self.current_section();
        let searching = !self.search.read(cx).value().trim().is_empty();
        let buttons = self.sections.iter().enumerate().map(|(ix, section)| {
            let lit = !searching && current == Some(ix);
            let inner = match &section.icon {
                SectionIcon::Icon(icon) => Icon::new(*icon).size(px(20.)).into_any_element(),
                SectionIcon::Server(guild) => server_icon(guild, cx).into_any_element(),
            };
            div()
                .id(("emoji-section", ix))
                .flex_none()
                .size(px(32.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .text_color(if lit { c.text } else { c.text_muted })
                .when(lit, |this| this.bg(c.selected))
                .hover(|style| style.bg(c.hover).text_color(c.text))
                .on_click(cx.listener(move |this, _, window, cx| {
                    if searching {
                        this.search.update(cx, |search, cx| search.set_value("", window, cx));
                        this.show_search(cx);
                    }
                    this.jump_to(ix, cx);
                }))
                .child(inner)
                .with_tooltip(("emoji-section-tip", ix), Tooltip::text(section.label.clone()).side(Side::Right))
        });
        div()
            .id("emoji-rail")
            .flex_none()
            .w(px(48.))
            .h_full()
            .py_2()
            .flex()
            .flex_col()
            .items_center()
            .gap_1()
            .overflow_y_scroll()
            .bg(c.base)
            .children(buttons)
    }

    fn render_grid(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let rows = self.rows.clone();
        let shown = self.shown.clone();
        let this = cx.entity().downgrade();
        let list = list(self.list.clone(), move |ix, _, cx| {
            let c = cx.colors();
            match rows.get(ix).copied() {
                Some(Row::Header(section)) => {
                    let section = &shown[section];
                    div()
                        .h(px(HEADER))
                        .px_1()
                        .flex()
                        .items_center()
                        .gap_2()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.text_muted)
                        .when_some(match &section.icon {
                            SectionIcon::Icon(icon) => Some(*icon),
                            SectionIcon::Server(_) => None,
                        }, |this, icon| this.child(Icon::new(icon).size(px(14.))))
                        .when_some(match &section.icon {
                            SectionIcon::Server(guild) => Some(guild.clone()),
                            SectionIcon::Icon(_) => None,
                        }, |this, guild| this.child(div().size(px(16.)).child(server_icon(&guild, cx))))
                        .child(section.label.to_uppercase())
                        .into_any_element()
                }
                Some(Row::Emoji { section, start }) => {
                    let items = &shown[section].items;
                    let end = (start + COLUMNS).min(items.len());
                    div()
                        .flex()
                        .children(items[start..end].iter().enumerate().map(|(column, item)| emoji_cell(item, (section, start + column), this.clone(), cx)))
                        .into_any_element()
                }
                Some(Row::Nothing) => div()
                    .pt(px(80.))
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_2()
                    .text_color(c.text_muted)
                    .child(Icon::new(IconName::Search).size(px(40.)))
                    .child("No emoji match that search.")
                    .into_any_element(),
                None => div().into_any_element(),
            }
        })
        .size_full()
        .pl_2()
        .pr(px(10.))
        .pb_2();
        let mode = if self.list_hovered { ScrollbarMode::Always } else { ScrollbarMode::Scrolling };
        div()
            .id("emoji-grid")
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c.sidebar)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| {
                this.list_hovered = *hovered;
                cx.notify();
            }))
            .on_scroll(cx.listener(|_, _, _, cx| cx.notify()))
            .child(list)
            .child(div().absolute().inset_0().child(Scrollbar::vertical(&self.list).id("emoji-grid-bar").mode(mode)))
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let bar = div().flex_none().h(px(48.)).px_4().flex().items_center().gap_2().bg(c.base);
        let Some(item) = self.hovered.clone() else { return bar };
        let big = item.moving.clone().or(item.picture.clone());
        bar.child(div().flex_none().child(picture(big, item.text.clone(), px(28.), false)))
            .child(
                div()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(item.name.clone()))
                    .when_some(item.from.clone(), |this, from| {
                        let note = if item.usable { format!("from {from}") } else { format!("from {from}, can't be used here") };
                        this.child(div().truncate().text_size(px(12.)).text_color(c.text_muted).child(note))
                    }),
            )
    }
}

fn emoji_cell(item: &Item, at: (usize, usize), picker: WeakEntity<EmojiPicker>, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let (hover_item, click_item) = (item.clone(), item.clone());
    let hover_picker = picker.clone();
    div()
        .id(("emoji", at.0 * 100_000 + at.1))
        .flex_none()
        .size(px(CELL))
        .p(px(4.))
        .child(
            div()
                .size_full()
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .when(item.usable, |this| this.cursor_pointer().hover(|style| style.bg(c.hover)))
                .when(!item.usable, |this| this.opacity(0.35))
                .child(picture(item.picture.clone(), item.text.clone(), px(PICTURE), !item.usable)),
        )
        .on_hover(move |hovered, _, cx| {
            if *hovered {
                let item = hover_item.clone();
                hover_picker
                    .update(cx, |picker, cx| {
                        picker.hovered = Some(item);
                        cx.notify();
                    })
                    .ok();
            }
        })
        .on_click(move |event, window, cx| {
            let close = !event.modifiers().shift;
            picker.update(cx, |picker, cx| picker.pick(&click_item, close, window, cx)).ok();
        })
}

/// An emoji's picture, or its text if there isn't one; gray if it can't
/// be used.
pub(super) fn picture(picture: Option<SharedString>, text: SharedString, side: Pixels, gray: bool) -> AnyElement {
    match picture {
        Some(picture) => img(picture).size(side).flex_none().object_fit(ObjectFit::Contain).grayscale(gray).into_any_element(),
        None => div().text_size(side * 0.8).child(text).into_any_element(),
    }
}

fn server_icon(guild: &GuildSummary, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let base = div().size_full().min_w(px(16.)).min_h(px(16.)).rounded_full().overflow_hidden();
    match &guild.icon_url {
        Some(url) => base.child(img(SharedString::from(url.clone())).size_full().object_fit(ObjectFit::Cover)),
        None => base
            .size(px(24.))
            .flex()
            .items_center()
            .justify_center()
            .bg(c.selected)
            .text_size(px(9.))
            .text_color(c.text)
            .child(guilds::initials(&guild.name)),
    }
}

fn custom_item(emoji: &ServerEmoji, from: &SharedString, names: &HashMap<String, String>) -> Item {
    let code = emoji.code();
    // `:name:` if that's the one it turns into when sent.
    let text = if names.get(&emoji.name) == Some(&code) { format!(":{}:", emoji.name) } else { code.clone() };
    Item {
        text: text.into(),
        key: code.into(),
        picture: Some(messages::emoji_url(emoji.id, false, 64).into()),
        moving: emoji.animated.then(|| messages::emoji_url(emoji.id, true, 64).into()),
        name: format!(":{}:", emoji.name).into(),
        from: Some(from.clone()),
        usable: emoji.usable,
    }
}

/// Emoji named like `query`, for the suggestions over the message box:
/// server emoji that can be used, then Unicode ones, names starting with it
/// before names containing it.
pub(super) fn suggestions(servers: &[ServerEmojis], query: &str, tone: u8, limit: usize) -> Vec<Item> {
    let query = query.to_lowercase();
    let names = custom_names(servers);
    let mut custom: Vec<(bool, Item)> = servers
        .iter()
        .flat_map(|server| {
            let from: SharedString = server.guild.name.clone().into();
            let names = &names;
            let query = &query;
            server.emoji.iter().filter(|emoji| emoji.usable).filter_map(move |emoji| {
                let name = emoji.name.to_lowercase();
                name.contains(query.as_str()).then(|| (!name.starts_with(query.as_str()), custom_item(emoji, &from, names)))
            })
        })
        .collect();
    custom.sort_by_key(|(later, _)| *later);
    let unicode = emoji::search(&query, limit).into_iter().map(|entry| unicode_item(entry, tone)).filter(|item| item.picture.is_some());
    custom.into_iter().map(|(_, item)| item).chain(unicode).take(limit).collect()
}

fn unicode_item(entry: &emoji::Emoji, tone: u8) -> Item {
    let text = entry.with_skin(tone);
    let name = match tone {
        1..=5 if text != entry.emoji => format!(":{}_tone{tone}:", entry.name()),
        _ => format!(":{}:", entry.name()),
    };
    Item {
        text: text.into(),
        key: entry.emoji.into(),
        picture: assets::twemoji(text),
        moving: None,
        name: name.into(),
        from: None,
        usable: true,
    }
}

fn hand(tone: u8) -> Item {
    match emoji::entry(TONE_HAND) {
        Some(entry) => unicode_item(entry, tone),
        None => Item {
            text: TONE_HAND.into(),
            key: TONE_HAND.into(),
            picture: None,
            moving: None,
            name: ":raised_hand:".into(),
            from: None,
            usable: true,
        },
    }
}

fn placeholder(tab: Tab) -> &'static str {
    match tab {
        Tab::Stickers => "Find stickers",
        Tab::Emoji => "Find the perfect emoji",
    }
}

fn category_icon(category: Category) -> IconName {
    match category {
        Category::People => IconName::FaceSlightlySmiling,
        Category::Nature => IconName::Leaf,
        Category::Food => IconName::Apple,
        Category::Activities => IconName::Gamepad2,
        Category::Travel => IconName::Car,
        Category::Objects => IconName::Lightbulb,
        Category::Symbols => IconName::Heart,
        Category::Flags => IconName::Flag,
    }
}

/// Each server emoji name that can be used, and which emoji `:name:` turns
/// into when sent: the first that can be used, the open server's first.
pub fn custom_names(servers: &[ServerEmojis]) -> HashMap<String, String> {
    let mut names = HashMap::new();
    for emoji in servers.iter().flat_map(|server| &server.emoji).filter(|emoji| emoji.usable) {
        names.entry(emoji.name.clone()).or_insert_with(|| emoji.code());
    }
    names
}
