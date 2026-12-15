//! The message builder: a message with embeds, buttons and menus, put
//! together by hand with a live preview, sent from the message box's +
//! menu or used to edit one of the bot's own messages.

use std::{
    collections::{HashMap, HashSet},
    rc::Rc,
};

use botcord_core::{
    builder::{self as core, ButtonDraft, Draft, EmbedDraft, Field, OptionDraft, Row, SelectDraft, Style},
    messages::{Author, Body, ChatMessage},
    session,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState, Textarea, TextareaState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, MessageMarker},
};

use super::{
    chat,
    context_menu::{self, MenuItem},
    image_viewer::ImageViewer,
};
use crate::{
    messages::MessageStore,
    session::{SessionModel, Status},
    theme::ActiveColors,
};

mod layout;
mod send_as;

struct Modals(Entity<MessageBuilder>);

impl Global for Modals {}

/// Opens the builder for a new message in `channel`.
pub fn open(channel: Id<ChannelMarker>, store: Entity<MessageStore>, window: &mut Window, cx: &mut App) {
    if let Some(modal) = cx.try_global::<Modals>().map(|modal| modal.0.clone()) {
        modal.update(cx, |modal, cx| modal.start(channel, None, store, window, cx));
    }
}

/// Opens the builder on one of the bot's messages, to change it.
pub fn edit(channel: Id<ChannelMarker>, message: Id<MessageMarker>, store: Entity<MessageStore>, window: &mut Window, cx: &mut App) {
    if let Some(modal) = cx.try_global::<Modals>().map(|modal| modal.0.clone()) {
        modal.update(cx, |modal, cx| modal.start(channel, Some(message), store, window, cx));
    }
}

/// A box in the editor: what it belongs to, by uid, and which part.
type Key = (u64, &'static str);

/// The uid of the message text box.
const CONTENT: u64 = 0;

#[derive(Clone, PartialEq)]
enum Mode {
    Closed,
    /// Getting the message to edit from Discord.
    Loading,
    /// It couldn't be got, or the builder can't edit it.
    Failed(SharedString),
    Open,
}

/// Stable names for everything in the draft, beside it, so a text box
/// stays tied to its embed or button when others move or go.
#[derive(Default)]
struct Uids {
    embeds: Vec<u64>,
    fields: Vec<Vec<u64>>,
    rows: Vec<u64>,
    /// A row's buttons, or its menu's options.
    items: Vec<Vec<u64>>,
}

impl Uids {
    fn embed(&self, uid: u64) -> Option<usize> {
        self.embeds.iter().position(|u| *u == uid)
    }

    fn field(&self, uid: u64) -> Option<(usize, usize)> {
        find(&self.fields, uid)
    }

    fn row(&self, uid: u64) -> Option<usize> {
        self.rows.iter().position(|u| *u == uid)
    }

    fn item(&self, uid: u64) -> Option<(usize, usize)> {
        find(&self.items, uid)
    }

    fn all(&self) -> HashSet<u64> {
        let mut out: HashSet<u64> = self.embeds.iter().chain(&self.rows).copied().collect();
        out.extend(self.fields.iter().flatten().chain(self.items.iter().flatten()));
        out.insert(CONTENT);
        out
    }
}

fn find(lists: &[Vec<u64>], uid: u64) -> Option<(usize, usize)> {
    lists.iter().enumerate().find_map(|(outer, list)| list.iter().position(|u| *u == uid).map(|inner| (outer, inner)))
}

pub struct MessageBuilder {
    session: Entity<SessionModel>,
    viewer: Entity<ImageViewer>,
    mode: Mode,
    channel: Option<Id<ChannelMarker>>,
    /// The bot's message being edited, if it's not a new one.
    editing: Option<Id<MessageMarker>>,
    store: Option<Entity<MessageStore>>,
    draft: Draft,
    uids: Uids,
    next_uid: u64,
    lines: HashMap<Key, (Entity<InputState>, Subscription)>,
    areas: HashMap<Key, (Entity<TextareaState>, Subscription)>,
    /// Embeds folded up to their title.
    collapsed: HashSet<u64>,
    /// Showing the JSON instead of the preview.
    json: bool,
    error: Option<SharedString>,
    /// "Copied" and the like, beside the buttons for a moment.
    notice: Option<SharedString>,
    sending: bool,
    /// Counts loads, so an old one finishing late is dropped.
    loads: u64,
    /// The message being edited has text and embeds, so laying it out
    /// takes them away; once laid out it can't go back.
    first_layout: bool,
    /// Sending as one of the channel's webhooks instead.
    hooks: send_as::SendAsState,
    focus: FocusHandle,
}

impl MessageBuilder {
    pub fn new(session: Entity<SessionModel>, viewer: Entity<ImageViewer>, cx: &mut Context<Self>) -> Self {
        cx.set_global(Modals(cx.entity()));
        Self {
            session,
            viewer,
            mode: Mode::Closed,
            channel: None,
            editing: None,
            store: None,
            draft: Draft::default(),
            uids: Uids::default(),
            next_uid: CONTENT + 1,
            lines: HashMap::new(),
            areas: HashMap::new(),
            collapsed: HashSet::new(),
            json: false,
            error: None,
            notice: None,
            sending: false,
            loads: 0,
            first_layout: false,
            hooks: send_as::SendAsState::default(),
            focus: cx.focus_handle(),
        }
    }

    fn start(&mut self, channel: Id<ChannelMarker>, message: Option<Id<MessageMarker>>, store: Entity<MessageStore>, window: &mut Window, cx: &mut Context<Self>) {
        self.channel = Some(channel);
        self.editing = message;
        self.store = Some(store);
        self.json = false;
        self.sending = false;
        self.loads += 1;
        self.reset_hooks(cx);
        window.focus(&self.focus, cx);
        match message {
            None => {
                self.first_layout = false;
                self.load(Draft::starter());
                self.mode = Mode::Open;
            }
            Some(id) => {
                self.mode = Mode::Loading;
                self.fetch(channel, id, cx);
            }
        }
        cx.notify();
    }

    fn fetch(&mut self, channel: Id<ChannelMarker>, id: Id<MessageMarker>, cx: &mut Context<Self>) {
        let Some(api) = self.session.read(cx).api() else { return };
        let load = self.loads;
        let request = session::runtime().spawn(api.message(channel, id));
        cx.spawn(async move |this, cx| {
            let result = request.await.map_err(|error| error.to_string()).and_then(|result| result.map_err(|error| error.to_string()));
            this.update(cx, |this, cx| {
                if this.loads != load || this.mode != Mode::Loading {
                    return;
                }
                // Edits keep the name and picture it was sent with.
                let hook = result.as_ref().ok().and_then(|message| {
                    let id = message.webhook_id?;
                    let author = Author {
                        id: Id::new(message.author.id.get()),
                        name: message.author.name.clone(),
                        avatar_url: botcord_core::messages::avatar_url(message.author.id, message.author.avatar, 128),
                        bot: true,
                        verified: false,
                        flair: Default::default(),
                    };
                    Some((id.to_string(), author))
                });
                match result.map_err(|error| format!("Couldn't get the message: {error}")).and_then(|message| Draft::from_message(&message)) {
                    Ok(draft) => {
                        this.first_layout = draft.layout.is_none();
                        this.load(draft);
                        this.mode = Mode::Open;
                        if let Some((hook, author)) = hook {
                            this.want_hook(hook, author, cx);
                        }
                    }
                    Err(error) => this.mode = Mode::Failed(error.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Puts `draft` in the builder, with new boxes for all of it.
    fn load(&mut self, draft: Draft) {
        let mut uid = || {
            self.next_uid += 1;
            self.next_uid
        };
        let mut uids = Uids::default();
        for embed in &draft.embeds {
            uids.embeds.push(uid());
            uids.fields.push(embed.fields.iter().map(|_| uid()).collect());
        }
        for row in &draft.rows {
            uids.rows.push(uid());
            let count = match row {
                Row::Buttons(buttons) => buttons.len(),
                Row::Select(select) => select.options.len(),
                Row::Kept(_) => 0,
            };
            uids.items.push((0..count).map(|_| uid()).collect());
        }
        self.uids = uids;
        self.draft = draft;
        self.lines.clear();
        self.areas.clear();
        self.collapsed.clear();
        self.error = None;
        self.notice = None;
    }

    fn uid(&mut self) -> u64 {
        self.next_uid += 1;
        self.next_uid
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.mode != Mode::Closed {
            self.mode = Mode::Closed;
            self.lines.clear();
            self.areas.clear();
            cx.notify();
        }
    }

    /// Drops the boxes of things that are gone, after something's removed.
    fn changed(&mut self, cx: &mut Context<Self>) {
        let live = self.uids.all();
        self.lines.retain(|(uid, _), _| live.contains(uid));
        self.areas.retain(|(uid, _), _| live.contains(uid));
        self.error = None;
        cx.notify();
    }

    /// Takes in what was typed in a box.
    fn set_text(&mut self, uid: u64, key: &'static str, value: String, cx: &mut Context<Self>) {
        if let Some((path, item)) = layout::place(uid) {
            return self.set_layout_text(path, item, key, value, cx);
        }
        if uid == send_as::HOOK {
            return self.set_hook_text(key, value, cx);
        }
        let draft = &mut self.draft;
        if uid == CONTENT {
            draft.content = value;
        } else if let Some(e) = self.uids.embed(uid) {
            let embed = &mut draft.embeds[e];
            match key {
                "author" => embed.author = value,
                "author_url" => embed.author_url = value,
                "author_icon" => embed.author_icon = value,
                "title" => embed.title = value,
                "url" => embed.url = value,
                "description" => embed.description = value,
                "image" => embed.image = value,
                "thumbnail" => embed.thumbnail = value,
                "footer" => embed.footer = value,
                "footer_icon" => embed.footer_icon = value,
                "color" if value.trim().is_empty() => embed.color = None,
                "color" => embed.color = core::parse_color(&value).or(embed.color),
                _ => {}
            }
        } else if let Some((e, f)) = self.uids.field(uid) {
            let field = &mut draft.embeds[e].fields[f];
            match key {
                "name" => field.name = value,
                "value" => field.value = value,
                _ => {}
            }
        } else if let Some(r) = self.uids.row(uid) {
            if let Row::Select(select) = &mut draft.rows[r] {
                match key {
                    "custom_id" => select.custom_id = value,
                    "placeholder" => select.placeholder = value,
                    "min" => select.min = value.trim().parse().unwrap_or(select.min),
                    "max" => select.max = value.trim().parse().unwrap_or(select.max),
                    _ => {}
                }
            }
        } else if let Some((r, i)) = self.uids.item(uid) {
            match &mut draft.rows[r] {
                Row::Buttons(buttons) => {
                    let button = &mut buttons[i];
                    match key {
                        "label" => button.label = value,
                        "emoji" => button.emoji = value,
                        "target" => button.target = value,
                        _ => {}
                    }
                }
                Row::Select(select) => {
                    let option = &mut select.options[i];
                    match key {
                        "label" => option.label = value,
                        "value" => option.value = value,
                        "description" => option.description = value,
                        "emoji" => option.emoji = value,
                        _ => {}
                    }
                }
                Row::Kept(_) => {}
            }
        }
        self.error = None;
        cx.notify();
    }

    /// The one-line box for `key` of `uid`, made the first time it's drawn.
    fn line(&mut self, uid: u64, key: &'static str, value: &str, placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        if let Some((input, _)) = self.lines.get(&(uid, key)) {
            return input.clone();
        }
        let value = value.to_owned();
        let input = cx.new(|cx| {
            let mut input = InputState::new(window, cx).placeholder(placeholder);
            input.set_value(value, window, cx);
            input
        });
        let subscription = cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                this.set_text(uid, key, value, cx);
            }
        });
        self.lines.insert((uid, key), (input.clone(), subscription));
        input
    }

    /// A color's swatch, opening a picker that fills in the hex box beside it.
    fn color_swatch(&self, uid: u64, color: Option<u32>, input: &Entity<InputState>, cx: &mut Context<Self>) -> Stateful<Div> {
        let (this, input) = (cx.weak_entity(), input.clone());
        super::color_picker::swatch(ElementId::Name(format!("color-swatch-{uid}").into()), color, true, move |color, window, cx| {
            let hex = core::format_color(color);
            input.update(cx, |input, cx| input.set_value(hex.clone(), window, cx));
            this.update(cx, |this, cx| this.set_text(uid, "color", hex, cx)).ok();
        }, cx)
    }

    /// Like [`Self::line`], for text that can run over several lines.
    fn area(&mut self, uid: u64, key: &'static str, value: &str, placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Entity<TextareaState> {
        if let Some((input, _)) = self.areas.get(&(uid, key)) {
            return input.clone();
        }
        let value = value.to_owned();
        let input = cx.new(|cx| {
            let mut input = TextareaState::new(window, cx).auto_grow(2, 10).placeholder(placeholder);
            input.set_value(value, window, cx);
            input
        });
        let subscription = cx.subscribe_in(&input, window, move |this, input, event: &InputEvent, _, cx| {
            if matches!(event, InputEvent::Change) {
                let value = input.read(cx).value().to_string();
                this.set_text(uid, key, value, cx);
            }
        });
        self.areas.insert((uid, key), (input.clone(), subscription));
        input
    }

    // What the buttons in the editor do.

    fn add_embed(&mut self, cx: &mut Context<Self>) {
        if self.draft.embeds.len() < core::MAX_EMBEDS {
            self.draft.embeds.push(EmbedDraft { color: Some(0x5865f2), ..EmbedDraft::default() });
            let uid = self.uid();
            self.uids.embeds.push(uid);
            self.uids.fields.push(Vec::new());
            self.changed(cx);
        }
    }

    fn move_embed(&mut self, uid: u64, up: bool, cx: &mut Context<Self>) {
        let Some(e) = self.uids.embed(uid) else { return };
        let other = if up { e.checked_sub(1) } else { Some(e + 1).filter(|other| *other < self.draft.embeds.len()) };
        if let Some(other) = other {
            self.draft.embeds.swap(e, other);
            self.uids.embeds.swap(e, other);
            self.uids.fields.swap(e, other);
            cx.notify();
        }
    }

    fn duplicate_embed(&mut self, uid: u64, cx: &mut Context<Self>) {
        let Some(e) = self.uids.embed(uid) else { return };
        if self.draft.embeds.len() >= core::MAX_EMBEDS {
            return;
        }
        let copy = self.draft.embeds[e].clone();
        let fields = copy.fields.iter().map(|_| self.uid()).collect();
        let uid = self.uid();
        self.draft.embeds.insert(e + 1, copy);
        self.uids.embeds.insert(e + 1, uid);
        self.uids.fields.insert(e + 1, fields);
        self.changed(cx);
    }

    fn remove_embed(&mut self, uid: u64, cx: &mut Context<Self>) {
        let Some(e) = self.uids.embed(uid) else { return };
        self.draft.embeds.remove(e);
        self.uids.embeds.remove(e);
        self.uids.fields.remove(e);
        self.changed(cx);
    }

    fn add_field(&mut self, embed: u64, cx: &mut Context<Self>) {
        let Some(e) = self.uids.embed(embed) else { return };
        if self.draft.embeds[e].fields.len() < core::MAX_FIELDS {
            self.draft.embeds[e].fields.push(Field { inline: true, ..Field::default() });
            let uid = self.uid();
            self.uids.fields[e].push(uid);
            self.changed(cx);
        }
    }

    fn remove_field(&mut self, uid: u64, cx: &mut Context<Self>) {
        let Some((e, f)) = self.uids.field(uid) else { return };
        self.draft.embeds[e].fields.remove(f);
        self.uids.fields[e].remove(f);
        self.changed(cx);
    }

    fn toggle_inline(&mut self, uid: u64, cx: &mut Context<Self>) {
        if let Some((e, f)) = self.uids.field(uid) {
            let field = &mut self.draft.embeds[e].fields[f];
            field.inline = !field.inline;
            cx.notify();
        }
    }

    fn toggle_timestamp(&mut self, embed: u64, cx: &mut Context<Self>) {
        if let Some(e) = self.uids.embed(embed) {
            let embed = &mut self.draft.embeds[e];
            embed.timestamp = match embed.timestamp {
                Some(_) => None,
                None => Some(core::now_timestamp()),
            };
            cx.notify();
        }
    }

    fn add_button_row(&mut self, cx: &mut Context<Self>) {
        if self.draft.rows.len() < core::MAX_ROWS {
            let target = core::new_custom_id(&self.draft, "button");
            self.draft.rows.push(Row::Buttons(vec![ButtonDraft { label: "Button".into(), target, ..ButtonDraft::default() }]));
            let (row, item) = (self.uid(), self.uid());
            self.uids.rows.push(row);
            self.uids.items.push(vec![item]);
            self.changed(cx);
        }
    }

    fn add_select(&mut self, cx: &mut Context<Self>) {
        if self.draft.rows.len() < core::MAX_ROWS {
            let id = core::new_custom_id(&self.draft, "menu");
            self.draft.rows.push(Row::Select(SelectDraft::new(id)));
            let (row, item) = (self.uid(), self.uid());
            self.uids.rows.push(row);
            self.uids.items.push(vec![item]);
            self.changed(cx);
        }
    }

    fn move_row(&mut self, uid: u64, up: bool, cx: &mut Context<Self>) {
        let Some(r) = self.uids.row(uid) else { return };
        let other = if up { r.checked_sub(1) } else { Some(r + 1).filter(|other| *other < self.draft.rows.len()) };
        if let Some(other) = other {
            self.draft.rows.swap(r, other);
            self.uids.rows.swap(r, other);
            self.uids.items.swap(r, other);
            cx.notify();
        }
    }

    fn remove_row(&mut self, uid: u64, cx: &mut Context<Self>) {
        let Some(r) = self.uids.row(uid) else { return };
        self.draft.rows.remove(r);
        self.uids.rows.remove(r);
        self.uids.items.remove(r);
        self.changed(cx);
    }

    /// Adds a button, or an option to a menu.
    fn add_item(&mut self, row: u64, cx: &mut Context<Self>) {
        let Some(r) = self.uids.row(row) else { return };
        let target = core::new_custom_id(&self.draft, "button");
        match &mut self.draft.rows[r] {
            Row::Buttons(buttons) if buttons.len() < core::MAX_BUTTONS => {
                buttons.push(ButtonDraft { style: Style::Secondary, label: "Button".into(), target, ..ButtonDraft::default() });
            }
            Row::Select(select) if select.options.len() < core::MAX_OPTIONS => {
                let n = select.options.len() + 1;
                select.options.push(OptionDraft { label: format!("Option {n}"), value: format!("option-{n}"), ..OptionDraft::default() });
            }
            _ => return,
        }
        let uid = self.uid();
        self.uids.items[r].push(uid);
        self.changed(cx);
    }

    fn remove_item(&mut self, uid: u64, cx: &mut Context<Self>) {
        let Some((r, i)) = self.uids.item(uid) else { return };
        match &mut self.draft.rows[r] {
            Row::Buttons(buttons) => drop(buttons.remove(i)),
            Row::Select(select) => drop(select.options.remove(i)),
            Row::Kept(_) => return,
        }
        self.uids.items[r].remove(i);
        self.changed(cx);
    }

    fn set_style(&mut self, uid: u64, style: Style, cx: &mut Context<Self>) {
        let Some((r, i)) = self.uids.item(uid) else { return };
        let id = core::new_custom_id(&self.draft, "button");
        let Row::Buttons(buttons) = &mut self.draft.rows[r] else { return };
        let button = &mut buttons[i];
        let was_link = button.style == Style::Link;
        button.style = style;
        // A link button goes somewhere instead of telling the bot.
        if was_link != (style == Style::Link) {
            button.target = if style == Style::Link { "https://".into() } else { id };
            self.lines.remove(&(uid, "target"));
        }
        self.error = None;
        cx.notify();
    }

    fn toggle_disabled(&mut self, uid: u64, cx: &mut Context<Self>) {
        if let Some((r, i)) = self.uids.item(uid)
            && let Row::Buttons(buttons) = &mut self.draft.rows[r]
        {
            buttons[i].disabled = !buttons[i].disabled;
            cx.notify();
        }
    }

    fn clear(&mut self, cx: &mut Context<Self>) {
        let layout = self.draft.layout.is_some().then(Vec::new);
        self.load(Draft { layout, ..Draft::default() });
        cx.notify();
    }

    fn paste_json(&mut self, cx: &mut Context<Self>) {
        let text = cx.read_from_clipboard().and_then(|item| item.text()).unwrap_or_default();
        let parsed = serde_json::from_str(text.trim()).map_err(|_| "The clipboard doesn't hold JSON. Copy a message's JSON first.".to_owned()).and_then(|value| Draft::from_json(&value));
        match parsed {
            Ok(draft) => {
                self.load(draft);
                self.notice = Some("Pasted".into());
            }
            Err(error) => self.error = Some(error.into()),
        }
        cx.notify();
    }

    fn copy_json(&mut self, cx: &mut Context<Self>) {
        let text = serde_json::to_string_pretty(&self.draft.to_json()).unwrap_or_default();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.notice = Some("Copied".into());
        cx.notify();
    }

    fn submit(&mut self, cx: &mut Context<Self>) {
        if self.sending || self.mode != Mode::Open {
            return;
        }
        if let Some(problem) = self.all_problems().into_iter().next() {
            self.error = Some(problem.into());
            cx.notify();
            return;
        }
        let (Some(api), Some(channel)) = (self.session.read(cx).api(), self.channel) else { return };
        let first_layout = self.first_layout && self.draft.layout.is_some();
        let call = match (self.editing, self.send_as(cx)) {
            (Some(id), Some(hook)) => core::edit_as(&api, &hook, id, &self.draft, first_layout),
            (Some(id), None) => core::edit(&api, channel, id, &self.draft, first_layout),
            (None, Some(hook)) => core::send_as(&api, &hook, &self.draft),
            (None, None) => core::send(&api, channel, &self.draft),
        };
        let editing = self.editing.is_some();
        let request = session::runtime().spawn(call);
        self.sending = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = request.await.map_err(|error| error.to_string()).and_then(|result| result.map_err(|error| error.to_string()));
            this.update(cx, |this, cx| {
                this.sending = false;
                match result {
                    Ok(message) => {
                        if let Some(store) = this.store.clone() {
                            store.update(cx, |store, cx| store.put(&message, cx));
                        }
                        this.close(cx);
                    }
                    Err(error) => {
                        tracing::warn!(%error, "the message builder's message was refused");
                        let what = if editing { "save the changes" } else { "send it" };
                        this.error = Some(format!("Couldn't {what}: {error}").into());
                    }
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The draft as the bot's message, for the preview.
    fn preview_message(&self, cx: &App) -> Option<Rc<ChatMessage>> {
        let channel = self.channel?;
        let Status::Ready(user) = &self.session.read(cx).status else { return None };
        let author = self.hook_author().unwrap_or_else(|| Author { id: Id::new(user.id), name: user.name.clone(), avatar_url: user.avatar_url(128), bot: true, verified: user.verified, flair: Default::default() });
        let (embeds, components) = self.draft.preview();
        Some(Rc::new(ChatMessage {
            id: self.editing.unwrap_or(Id::new(1)),
            channel_id: channel,
            author,
            body: Body::Text(self.draft.content.clone()),
            timestamp: botcord_core::messages::now_micros(),
            edited: false,
            is_reply: false,
            reply: None,
            attachments: Vec::new(),
            embeds,
            stickers: Vec::new(),
            reactions: Vec::new(),
            mentions: Vec::new(),
            mention_everyone: false,
            mention_roles: Vec::new(),
            thread: None,
            pinned: false,
            poll: None,
            components,
            webhook: self.hooks.chosen.is_some(),
            system: Vec::new(),
            forward: None,
            command: None,
            flags: 0,
        }))
    }

    fn channel_name(&self, cx: &App) -> String {
        let model = self.session.read(cx);
        let channel = self.channel.and_then(|channel| model.cache().and_then(|cache| cache.channel(channel).and_then(|channel| channel.name.clone())));
        match channel {
            Some(name) => format!("#{name}"),
            None => "this conversation".into(),
        }
    }
}

// Drawing.

fn label(text: impl Into<SharedString>, cx: &App) -> Div {
    let c = cx.colors();
    div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child(text.into())
}

/// A small labeled box.
fn labeled(text: &'static str, input: impl IntoElement, cx: &App) -> Div {
    div().flex_1().min_w_0().flex().flex_col().gap(px(4.)).child(label(text, cx)).child(input)
}

fn line_input(input: &Entity<InputState>, name: &'static str) -> Input {
    Input::new(input).h(px(32.)).aria_label(name)
}

fn icon_button(id: impl Into<ElementId>, icon: IconName, danger: bool, cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id(id)
        .size(px(28.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .cursor_pointer()
        .text_color(c.text_muted)
        .hover(move |style| style.bg(c.hover).text_color(if danger { c.danger } else { c.text }))
        .child(Icon::new(icon).size(px(16.)))
}

fn chip(id: impl Into<ElementId>, text: impl Into<SharedString>, on: bool, cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id(id)
        .h(px(28.))
        .px(px(10.))
        .flex()
        .flex_none()
        .items_center()
        .gap(px(6.))
        .rounded(px(4.))
        .cursor_pointer()
        .text_size(px(12.))
        .font_weight(FontWeight::MEDIUM)
        .when(on, |this| this.bg(c.accent).text_color(white()))
        .when(!on, |this| this.bg(c.hover).text_color(c.text).hover(|style| style.bg(c.selected)))
        .child(text.into())
}

fn add_button(id: &'static str, text: impl Into<SharedString>, enabled: bool, cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id(id)
        .flex_1()
        .h(px(34.))
        .flex()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .rounded(px(6.))
        .border_1()
        .border_dashed()
        .border_color(c.border)
        .text_size(px(13.))
        .text_color(c.text_muted)
        .when(enabled, |this| this.cursor_pointer().hover(|style| style.text_color(c.text).border_color(c.text_muted)))
        .when(!enabled, |this| this.opacity(0.5))
        .child(Icon::new(IconName::Plus).size(px(14.)))
        .child(text.into())
}

fn card(cx: &App) -> Div {
    let c = cx.colors();
    div().flex().flex_col().gap(px(10.)).p(px(12.)).rounded(px(8.)).bg(c.sidebar).border_1().border_color(c.border)
}

fn style_color(style: Style) -> Rgba {
    match style {
        Style::Primary => rgb(0x5865f2),
        Style::Success => rgb(0x248046),
        Style::Danger => rgb(0xda373c),
        Style::Secondary | Style::Link => rgb(0x4e5058),
    }
}

impl MessageBuilder {
    /// Text and embeds, or the newer components.
    fn render_mode(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let laid_out = self.draft.layout.is_some();
        let locked = laid_out && self.editing.is_some() && !self.first_layout;
        let tab = |id: &'static str, text: &'static str, on: bool| {
            div()
                .id(id)
                .flex_1()
                .h(px(30.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .when(on, |this| this.bg(c.selected).text_color(c.text))
                .when(!on, |this| this.cursor_pointer().text_color(c.text_muted).hover(|style| style.text_color(c.text)))
                .child(text)
        };
        let note = if locked {
            "Discord can't take a message back out of components v2."
        } else if laid_out && self.editing.is_some() {
            "Saving lays the message out this way for good, and its text and embeds go."
        } else if laid_out {
            "Text, pictures and buttons in any order, in place of text and embeds."
        } else {
            ""
        };
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .p(px(3.))
                    .flex()
                    .gap(px(3.))
                    .rounded(px(6.))
                    .bg(c.input)
                    .child(tab("builder-mode-classic", "Text & Embeds", !laid_out).when(!locked, |this| this.on_click(cx.listener(|this, _, _, cx| this.set_layout(false, cx)))).when(locked, |this| this.opacity(0.5)))
                    .child(tab("builder-mode-layout", "Components V2", laid_out).on_click(cx.listener(|this, _, _, cx| this.set_layout(true, cx)))),
            )
            .when(!note.is_empty(), |this| this.child(div().text_size(px(12.)).text_color(c.text_muted).child(note)))
            .into_any_element()
    }

    fn render_editor(&mut self, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let mode = div().flex().flex_col().gap(px(14.)).child(self.render_send_as(window, cx)).child(self.render_mode(cx)).into_any_element();
        if self.draft.layout.is_some() {
            let parts = self.render_layout(window, cx);
            return div()
                .id("builder-editor")
                .w(px(580.))
                .flex_none()
                .h_full()
                .overflow_y_scroll()
                .bg(c.sidebar)
                .child(div().p(px(16.)).flex().flex_col().gap(px(14.)).child(mode).children(parts))
                .into_any_element();
        }
        let content = self.draft.content.clone();
        let length = content.chars().count();
        let text = self.area(CONTENT, "content", &content, "What the message says, with markdown", window, cx);
        let message = div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(
                div()
                    .flex()
                    .justify_between()
                    .child(label("MESSAGE", cx))
                    .child(div().text_size(px(12.)).text_color(if length > core::MAX_CONTENT { c.danger } else { c.text_muted }).child(format!("{length} / {}", core::MAX_CONTENT))),
            )
            .child(Textarea::new(&text));

        let embeds: Vec<AnyElement> = (0..self.draft.embeds.len()).map(|e| self.render_embed(e, window, cx)).collect();
        let rows: Vec<AnyElement> = (0..self.draft.rows.len()).map(|r| self.render_row(r, window, cx)).collect();
        let (embed_count, row_count) = (self.draft.embeds.len(), self.draft.rows.len());
        let adds = div()
            .flex()
            .gap(px(8.))
            .child(
                add_button("add-embed", format!("Embed ({embed_count}/{})", core::MAX_EMBEDS), embed_count < core::MAX_EMBEDS, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.add_embed(cx))),
            )
            .child(
                add_button("add-buttons", format!("Button Row ({row_count}/{})", core::MAX_ROWS), row_count < core::MAX_ROWS, cx)
                    .on_click(cx.listener(|this, _, _, cx| this.add_button_row(cx))),
            )
            .child(add_button("add-select", "Select Menu", row_count < core::MAX_ROWS, cx).on_click(cx.listener(|this, _, _, cx| this.add_select(cx))));

        div()
            .id("builder-editor")
            .w(px(580.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .bg(c.sidebar)
            .child(div().p(px(16.)).flex().flex_col().gap(px(14.)).child(mode).child(message).children(embeds).child(adds).children(rows))
            .into_any_element()
    }

    fn render_embed(&mut self, e: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let uid = self.uids.embeds[e];
        let embed = self.draft.embeds[e].clone();
        let count = self.draft.embeds.len();
        let collapsed = self.collapsed.contains(&uid);
        let bar = embed.color.map_or(c.border, |color| rgb(color).into());
        let summary = [&embed.title, &embed.author, &embed.description].into_iter().find(|text| !text.trim().is_empty()).cloned().unwrap_or_default();
        let header = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(
                div()
                    .id(("embed-fold", uid))
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if !this.collapsed.remove(&uid) {
                            this.collapsed.insert(uid);
                        }
                        cx.notify();
                    }))
                    .child(Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown }).size(px(14.)).text_color(c.text_muted))
                    .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(format!("Embed {}", e + 1)))
                    .child(div().min_w_0().truncate().text_size(px(13.)).text_color(c.text_muted).child(summary)),
            )
            .when(e > 0, |this| this.child(icon_button(("embed-up", uid), IconName::ChevronUp, false, cx).on_click(cx.listener(move |this, _, _, cx| this.move_embed(uid, true, cx)))))
            .when(e + 1 < count, |this| this.child(icon_button(("embed-down", uid), IconName::ChevronDown, false, cx).on_click(cx.listener(move |this, _, _, cx| this.move_embed(uid, false, cx)))))
            .when(count < core::MAX_EMBEDS, |this| this.child(icon_button(("embed-copy", uid), IconName::Copy, false, cx).on_click(cx.listener(move |this, _, _, cx| this.duplicate_embed(uid, cx)))))
            .child(icon_button(("embed-remove", uid), IconName::Trash, true, cx).on_click(cx.listener(move |this, _, _, cx| this.remove_embed(uid, cx))));

        let mut body = div().flex().flex_col().gap(px(10.));
        if !collapsed {
            let author = self.line(uid, "author", &embed.author, "Name", window, cx);
            let author_url = self.line(uid, "author_url", &embed.author_url, "https://", window, cx);
            let author_icon = self.line(uid, "author_icon", &embed.author_icon, "Picture link", window, cx);
            let title = self.line(uid, "title", &embed.title, "Title", window, cx);
            let url = self.line(uid, "url", &embed.url, "https://", window, cx);
            let color_text = embed.color.map(core::format_color).unwrap_or_default();
            let color = self.line(uid, "color", &color_text, "#5865F2", window, cx);
            let description = self.area(uid, "description", &embed.description, "Description, with markdown", window, cx);
            let image = self.line(uid, "image", &embed.image, "Picture link", window, cx);
            let thumbnail = self.line(uid, "thumbnail", &embed.thumbnail, "Picture link", window, cx);
            let footer = self.line(uid, "footer", &embed.footer, "Footer text", window, cx);
            let footer_icon = self.line(uid, "footer_icon", &embed.footer_icon, "Picture link", window, cx);
            let swatch = self.color_swatch(uid, embed.color, &color, cx);
            let fields: Vec<AnyElement> = (0..embed.fields.len()).map(|f| self.render_field(e, f, window, cx)).collect();
            let field_count = embed.fields.len();
            body = body
                .child(div().flex().gap(px(8.)).child(labeled("AUTHOR", line_input(&author, "Author"), cx)).child(labeled("AUTHOR LINK", line_input(&author_url, "Author link"), cx)).child(labeled("AUTHOR ICON", line_input(&author_icon, "Author icon"), cx)))
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(labeled("TITLE", line_input(&title, "Title"), cx))
                        .child(labeled("TITLE LINK", line_input(&url, "Title link"), cx))
                        .child(div().w(px(120.)).flex_none().flex().flex_col().gap(px(4.)).child(label("COLOR", cx)).child(div().flex().items_center().gap(px(6.)).child(swatch).child(div().flex_1().min_w_0().child(line_input(&color, "Color"))))),
                )
                .child(labeled("DESCRIPTION", Textarea::new(&description), cx))
                .child(div().flex().flex_col().gap(px(6.)).child(label(format!("FIELDS · {field_count}/{}", core::MAX_FIELDS), cx)).children(fields))
                .child(div().flex().gap(px(8.)).child(labeled("IMAGE", line_input(&image, "Image"), cx)).child(labeled("THUMBNAIL", line_input(&thumbnail, "Thumbnail"), cx)))
                .child(div().flex().gap(px(8.)).child(labeled("FOOTER", line_input(&footer, "Footer"), cx)).child(labeled("FOOTER ICON", line_input(&footer_icon, "Footer icon"), cx)))
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .when(field_count < core::MAX_FIELDS, |this| {
                            this.child(chip(("add-field", uid), "+ Field", false, cx).on_click(cx.listener(move |this, _, _, cx| this.add_field(uid, cx))))
                        })
                        .child(
                            chip(("timestamp", uid), if embed.timestamp.is_some() { "Timestamp ✓" } else { "Timestamp" }, embed.timestamp.is_some(), cx)
                                .on_click(cx.listener(move |this, _, _, cx| this.toggle_timestamp(uid, cx))),
                        ),
                );
        }

        div()
            .flex()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(c.chat)
            .border_1()
            .border_color(c.border)
            .child(div().w(px(4.)).flex_none().rounded_l(px(7.)).bg(bar))
            .child(div().flex_1().min_w_0().p(px(12.)).flex().flex_col().gap(px(10.)).child(header).when(!collapsed, |this| this.child(body)))
            .into_any_element()
    }

    fn render_field(&mut self, e: usize, f: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let uid = self.uids.fields[e][f];
        let field = self.draft.embeds[e].fields[f].clone();
        let name = self.line(uid, "name", &field.name, "Name", window, cx);
        let value = self.line(uid, "value", &field.value, "Value", window, cx);
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().w(px(150.)).flex_none().child(line_input(&name, "Field name")))
            .child(div().flex_1().min_w_0().child(line_input(&value, "Field value")))
            .child(chip(("inline", uid), "Inline", field.inline, cx).on_click(cx.listener(move |this, _, _, cx| this.toggle_inline(uid, cx))))
            .child(icon_button(("field-remove", uid), IconName::X, true, cx).on_click(cx.listener(move |this, _, _, cx| this.remove_field(uid, cx))))
            .into_any_element()
    }

    fn render_row(&mut self, r: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let uid = self.uids.rows[r];
        let row = self.draft.rows[r].clone();
        let count = self.draft.rows.len();
        let what = match &row {
            Row::Buttons(buttons) => format!("{} / {} buttons", buttons.len(), core::MAX_BUTTONS),
            Row::Select(select) => format!("Select menu · {} / {} options", select.options.len(), core::MAX_OPTIONS),
            Row::Kept(value) => Row::kept_summary(value),
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(format!("Row {}", r + 1)))
            .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).text_color(c.text_muted).child(what))
            .when(r > 0, |this| this.child(icon_button(("row-up", uid), IconName::ChevronUp, false, cx).on_click(cx.listener(move |this, _, _, cx| this.move_row(uid, true, cx)))))
            .when(r + 1 < count, |this| this.child(icon_button(("row-down", uid), IconName::ChevronDown, false, cx).on_click(cx.listener(move |this, _, _, cx| this.move_row(uid, false, cx)))))
            .child(icon_button(("row-remove", uid), IconName::Trash, true, cx).on_click(cx.listener(move |this, _, _, cx| this.remove_row(uid, cx))));
        let mut body = card(cx).child(header);
        match &row {
            Row::Buttons(buttons) => {
                let items: Vec<AnyElement> = (0..buttons.len()).map(|i| self.render_button(r, i, window, cx)).collect();
                body = body.children(items).when(buttons.len() < core::MAX_BUTTONS, |this| {
                    this.child(div().flex().child(chip(("add-button", uid), "+ Button", false, cx).on_click(cx.listener(move |this, _, _, cx| this.add_item(uid, cx)))))
                });
            }
            Row::Select(select) => {
                let custom_id = self.line(uid, "custom_id", &select.custom_id, "What the bot gets", window, cx);
                let placeholder = self.line(uid, "placeholder", &select.placeholder, "Make a selection", window, cx);
                let min = self.line(uid, "min", &select.min.to_string(), "1", window, cx);
                let max = self.line(uid, "max", &select.max.to_string(), "1", window, cx);
                let options: Vec<AnyElement> = (0..select.options.len()).map(|i| self.render_option(r, i, window, cx)).collect();
                body = body
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(labeled("CUSTOM ID", line_input(&custom_id, "Custom ID"), cx))
                            .child(labeled("PLACEHOLDER", line_input(&placeholder, "Placeholder"), cx))
                            .child(div().w(px(56.)).flex_none().child(labeled("MIN", line_input(&min, "Fewest picks"), cx)))
                            .child(div().w(px(56.)).flex_none().child(labeled("MAX", line_input(&max, "Most picks"), cx))),
                    )
                    .child(label("OPTIONS", cx))
                    .children(options)
                    .when(select.options.len() < core::MAX_OPTIONS, |this| {
                        this.child(div().flex().child(chip(("add-option", uid), "+ Option", false, cx).on_click(cx.listener(move |this, _, _, cx| this.add_item(uid, cx)))))
                    });
            }
            Row::Kept(_) => {
                body = body.child(div().text_size(px(13.)).text_color(c.text_muted).child("The builder can't change this row, so it's kept as it is."));
            }
        }
        body.into_any_element()
    }

    fn render_button(&mut self, r: usize, i: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let uid = self.uids.items[r][i];
        let Row::Buttons(buttons) = &self.draft.rows[r] else { return div().into_any_element() };
        let button = buttons[i].clone();
        let link = button.style == Style::Link;
        let label_input = self.line(uid, "label", &button.label, "Label", window, cx);
        let emoji = self.line(uid, "emoji", &button.emoji, "Emoji", window, cx);
        let target = self.line(uid, "target", &button.target, if link { "https://" } else { "Custom ID" }, window, cx);
        let this = cx.weak_entity();
        let style = div()
            .id(("button-style", uid))
            .w(px(118.))
            .flex_none()
            .h(px(32.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(4.))
            .bg(c.input)
            .border_1()
            .border_color(c.border)
            .cursor_pointer()
            .text_size(px(13.))
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let items = Style::ALL
                    .into_iter()
                    .map(|style| {
                        let this = this.clone();
                        MenuItem::action(style.name(), move |_, cx| {
                            this.update(cx, |this, cx| this.set_style(uid, style, cx)).ok();
                        })
                    })
                    .collect();
                context_menu::open(items, event.position, window, cx);
                cx.stop_propagation();
            })
            .child(div().size(px(12.)).flex_none().rounded(px(3.)).bg(style_color(button.style)))
            .child(div().flex_1().child(button.style.name()))
            .child(Icon::new(IconName::ChevronDown).size(px(12.)).text_color(c.text_muted));
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(style)
            .child(div().flex_1().min_w_0().child(line_input(&label_input, "Button label")))
            .child(div().w(px(64.)).flex_none().child(line_input(&emoji, "Button emoji")))
            .child(div().flex_1().min_w_0().child(line_input(&target, if link { "Button link" } else { "Button custom ID" })))
            .child(chip(("button-disabled", uid), "Off", button.disabled, cx).on_click(cx.listener(move |this, _, _, cx| this.toggle_disabled(uid, cx))))
            .child(icon_button(("button-remove", uid), IconName::X, true, cx).on_click(cx.listener(move |this, _, _, cx| this.remove_item(uid, cx))))
            .into_any_element()
    }

    fn render_option(&mut self, r: usize, i: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let uid = self.uids.items[r][i];
        let Row::Select(select) = &self.draft.rows[r] else { return div().into_any_element() };
        let option = select.options[i].clone();
        let label_input = self.line(uid, "label", &option.label, "Label", window, cx);
        let value = self.line(uid, "value", &option.value, "Value", window, cx);
        let description = self.line(uid, "description", &option.description, "Description", window, cx);
        let emoji = self.line(uid, "emoji", &option.emoji, "Emoji", window, cx);
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().w(px(56.)).flex_none().child(line_input(&emoji, "Option emoji")))
            .child(div().flex_1().min_w_0().child(line_input(&label_input, "Option label")))
            .child(div().flex_1().min_w_0().child(line_input(&value, "Option value")))
            .child(div().flex_1().min_w_0().child(line_input(&description, "Option description")))
            .child(icon_button(("option-remove", uid), IconName::X, true, cx).on_click(cx.listener(move |this, _, _, cx| this.remove_item(uid, cx))))
            .into_any_element()
    }

    fn render_preview(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let tab = |id: &'static str, text: &'static str, on: bool| {
            div()
                .id(id)
                .h_full()
                .flex()
                .items_center()
                .border_b_2()
                .cursor_pointer()
                .text_size(px(14.))
                .font_weight(FontWeight::MEDIUM)
                .when(on, |this| this.border_color(c.accent).text_color(c.text))
                .when(!on, |this| this.border_color(transparent_black()).text_color(c.text_muted).hover(|style| style.text_color(c.text)))
                .child(text)
        };
        let tabs = div()
            .h(px(44.))
            .flex_none()
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(20.))
            .border_b_1()
            .border_color(c.border)
            .child(tab("builder-tab-preview", "Preview", !self.json).on_click(cx.listener(|this, _, _, cx| {
                this.json = false;
                cx.notify();
            })))
            .child(tab("builder-tab-json", "JSON", self.json).on_click(cx.listener(|this, _, _, cx| {
                this.json = true;
                cx.notify();
            })))
            .child(div().flex_1())
            .child(div().text_size(px(12.)).text_color(c.text_muted).child("Buttons and menus tell your bot when they're used"));
        let body = if self.json {
            let text = serde_json::to_string_pretty(&self.draft.to_json()).unwrap_or_default();
            div().p(px(16.)).font_family("monospace").text_size(px(13.)).text_color(c.text).child(text).into_any_element()
        } else {
            match (self.preview_message(cx), self.store.clone()) {
                (Some(message), Some(store)) => {
                    div().pb(px(16.)).child(chat::preview_row(&message, self.session.clone(), store, self.viewer.clone(), cx)).into_any_element()
                }
                _ => div().into_any_element(),
            }
        };
        div()
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .flex_col()
            .bg(c.chat)
            .child(tabs)
            .child(div().id("builder-preview").flex_1().min_h_0().overflow_y_scroll().child(body))
            .into_any_element()
    }

    fn render_footer(&self, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let problems = self.all_problems();
        let status = if let Some(error) = &self.error {
            div().flex().items_center().gap(px(8.)).text_color(c.danger).child(Icon::new(IconName::CircleAlert).size(px(16.)).flex_none()).child(div().min_w_0().child(error.clone()))
        } else if let Some(problem) = problems.first() {
            let more = if problems.len() > 1 { format!(" (and {} more)", problems.len() - 1) } else { String::new() };
            div().flex().items_center().gap(px(8.)).text_color(c.text_muted).child(Icon::new(IconName::CircleAlert).size(px(16.)).flex_none().text_color(rgb(0xf0b232))).child(div().min_w_0().child(format!("{problem}{more}")))
        } else if let Some(parts) = &self.draft.layout {
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_color(c.text_muted)
                .child(Icon::new(IconName::Check).size(px(16.)).text_color(c.success))
                .child(format!("Fits Discord's limits · {} / {} components", core::layout_components(parts), core::MAX_COMPONENTS))
        } else {
            let total = self.draft.embed_characters();
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .text_color(c.text_muted)
                .child(Icon::new(IconName::Check).size(px(16.)).text_color(c.success))
                .child(format!("Fits Discord's limits · {total} / {} embed characters", core::MAX_EMBED_TOTAL))
        };
        let button = |id: &'static str, text: SharedString| {
            div().id(id).h(px(38.)).px(px(16.)).flex().flex_none().items_center().rounded(px(4.)).cursor_pointer().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(text)
        };
        let send_text: SharedString = match (self.sending, self.editing.is_some()) {
            (true, _) => "Sending…".into(),
            (false, true) => "Save Changes".into(),
            (false, false) => format!("Send to {}", self.channel_name(cx)).into(),
        };
        let ready = problems.is_empty() && !self.sending;
        div()
            .h(px(64.))
            .flex_none()
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(10.))
            .bg(c.sidebar)
            .border_t_1()
            .border_color(c.border)
            .child(div().flex_1().min_w_0().max_h(px(54.)).overflow_hidden().text_size(px(13.)).child(status))
            .child(button("builder-clear", "Clear".into()).hover(|style| style.underline()).on_click(cx.listener(|this, _, _, cx| this.clear(cx))))
            .child(
                button("builder-send", send_text)
                    .bg(c.accent)
                    .text_color(white())
                    .when(!ready, |this| this.opacity(0.5))
                    .when(ready, |this| this.hover(|style| style.opacity(0.85)))
                    .on_click(cx.listener(|this, _, _, cx| this.submit(cx))),
            )
            .into_any_element()
    }
}

impl Render for MessageBuilder {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if self.mode == Mode::Closed {
            return div().into_any_element();
        }
        let c = cx.colors();
        let title = if self.editing.is_some() { "Edit Message" } else { "Message Builder" };
        let header_button = |id: &'static str, icon: IconName, text: &'static str| {
            div()
                .id(id)
                .h(px(32.))
                .px(px(10.))
                .flex()
                .items_center()
                .gap(px(6.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(px(14.))
                .hover(|style| style.bg(c.hover))
                .child(Icon::new(icon).size(px(16.)))
                .child(text)
        };
        let open = self.mode == Mode::Open;
        let header = div()
            .h(px(56.))
            .flex_none()
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(10.))
            .border_b_1()
            .border_color(c.border)
            .child(Icon::new(IconName::LayoutDashboard).size(px(20.)).text_color(c.text_muted))
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(title))
            .child(div().text_size(px(13.)).text_color(c.text_muted).child(format!("in {}", self.channel_name(cx))))
            .child(div().flex_1())
            .children(self.notice.clone().map(|notice| div().text_size(px(13.)).text_color(c.success).child(notice)))
            .when(open, |this| {
                this.child(header_button("builder-paste", IconName::ClipboardPaste, "Paste JSON").on_click(cx.listener(|this, _, _, cx| this.paste_json(cx))))
                    .child(header_button("builder-copy", IconName::Copy, "Copy JSON").on_click(cx.listener(|this, _, _, cx| this.copy_json(cx))))
            })
            .child(icon_button("builder-close", IconName::X, false, cx).on_click(cx.listener(|this, _, _, cx| this.close(cx))));
        let body = match self.mode.clone() {
            Mode::Open => div().flex_1().min_h_0().flex().child(self.render_editor(window, cx)).child(self.render_preview(cx)).into_any_element(),
            Mode::Loading => div().flex_1().flex().items_center().justify_center().text_color(c.text_muted).child("Getting the message…").into_any_element(),
            Mode::Failed(error) => div().flex_1().p(px(32.)).flex().items_center().justify_center().text_color(c.danger).child(error).into_any_element(),
            Mode::Closed => div().into_any_element(),
        };
        let dialog = div()
            .id("builder-dialog")
            .w(px(1180.))
            .max_w(relative(0.96))
            .h(relative(0.92))
            .flex()
            .flex_col()
            .rounded(px(12.))
            .overflow_hidden()
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .child(body)
            .when(open, |this| this.child(self.render_footer(cx)));
        div()
            .id("builder-backdrop")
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
            .bg(hsla(0., 0., 0., 0.62))
            .flex()
            .items_center()
            .justify_center()
            .child(dialog)
            .into_any_element()
    }
}
