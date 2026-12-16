//! Onboarding and the Welcome Screen: what a Community server shows new
//! members before and after they join.

use botcord_core::{
    community::{self, Onboarding, Prompt, PromptOption, WelcomeChannel, WelcomeScreen},
    guilds, messages, server_settings,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::{
    channel::ChannelType,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker},
    },
};

use super::{ServerSettings, divider, label, switch_row};
use crate::{assets, settings::AppSettings, theme::ActiveColors, ui::{context_menu::MenuItem, emoji_picker}};

pub(super) struct CommunityPage {
    onboarding: Option<Onboarding>,
    onboarding_draft: Option<Onboarding>,
    question: Entity<InputState>,
    welcome: Option<(bool, WelcomeScreen)>,
    welcome_draft: Option<(bool, WelcomeScreen)>,
    description: Entity<InputState>,
    /// One per welcome channel, in the same order.
    channel_notes: Vec<Entity<InputState>>,
    /// Makes new IDs differ when made in the same millisecond.
    nonce: u64,
    /// What's open for editing, by ID so it stays put as things move.
    pub(super) editing: Option<Editing>,
    answer_title: Entity<InputState>,
    answer_note: Entity<InputState>,
    question_title: Entity<InputState>,
    pub(super) emoji_search: Entity<InputState>,
    /// The emoji choices are showing, for the answer being edited.
    pub(super) choosing_emoji: bool,
}

#[derive(Clone, PartialEq, Eq)]
pub(super) enum Editing {
    Answer { prompt: String, option: String },
    Question(String),
    /// Choosing the emoji of the welcome channel with this ID.
    WelcomeEmoji(String),
    /// Choosing a forum's default reaction.
    ForumReaction,
    /// Choosing the emoji of a forum's tag, by its place.
    ForumTag(usize),
}

/// An emoji as onboarding and the welcome screen keep it: a server emoji's
/// ID, its name, and whether it moves.
#[derive(Clone)]
pub(super) struct Chosen {
    pub(super) id: Option<String>,
    pub(super) name: String,
    pub(super) animated: bool,
}

/// Draws a chosen emoji: a server emoji's picture, or a Unicode one's.
pub(super) fn emoji_view(id: Option<&str>, name: Option<&str>, animated: bool, side: Pixels) -> Option<AnyElement> {
    let picture = match id.and_then(|id| id.parse::<u64>().ok()) {
        Some(id) => Some(messages::emoji_url(id, animated, 64).into()),
        None => assets::twemoji(name?),
    };
    Some(emoji_picker::picture(picture, name.unwrap_or_default().to_owned().into(), side, false))
}

/// What an answer's emoji is, whichever way Discord sent it.
fn option_emoji(option: &PromptOption) -> (Option<String>, Option<String>, bool) {
    match (&option.emoji_id, &option.emoji_name, &option.emoji) {
        (None, None, Some(emoji)) => (emoji.id.clone(), emoji.name.clone(), emoji.animated),
        (id, name, _) => (id.clone(), name.clone(), option.emoji_animated),
    }
}

fn watch(input: &Entity<InputState>, cx: &mut Context<ServerSettings>) {
    cx.subscribe(input, |_, _, event: &InputEvent, cx| {
        if let InputEvent::Change = event {
            cx.notify();
        }
    })
    .detach();
}

impl CommunityPage {
    pub fn new(window: &mut Window, cx: &mut Context<ServerSettings>) -> Self {
        let question = cx.new(|cx| InputState::new(window, cx).placeholder("Ask a question, like \"What brings you here?\""));
        let description = cx.new(|cx| InputState::new(window, cx).placeholder("What is this server about?"));
        let answer_title = cx.new(|cx| InputState::new(window, cx).placeholder("Answer title"));
        let answer_note = cx.new(|cx| InputState::new(window, cx).placeholder("Description (optional)"));
        let question_title = cx.new(|cx| InputState::new(window, cx).placeholder("Question"));
        let emoji_search = cx.new(|cx| InputState::new(window, cx).placeholder("Find an emoji"));
        watch(&question, cx);
        watch(&description, cx);
        watch(&emoji_search, cx);
        // What's typed goes straight into the draft, so saving takes it.
        for input in [&answer_title, &answer_note, &question_title] {
            cx.subscribe(input, |this, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    this.commit_typed(cx);
                }
            })
            .detach();
        }
        Self {
            onboarding: None,
            onboarding_draft: None,
            question,
            welcome: None,
            welcome_draft: None,
            description,
            channel_notes: Vec::new(),
            nonce: 0,
            editing: None,
            answer_title,
            answer_note,
            question_title,
            emoji_search,
            choosing_emoji: false,
        }
    }

    pub fn clear(&mut self) {
        self.onboarding = None;
        self.onboarding_draft = None;
        self.welcome = None;
        self.welcome_draft = None;
        self.channel_notes.clear();
        self.editing = None;
    }

    fn id(&mut self) -> String {
        self.nonce += 1;
        community::new_id(self.nonce)
    }

    pub fn onboarding_dirty(&self) -> bool {
        self.onboarding_draft.is_some() && self.onboarding_draft != self.onboarding
    }

    /// The welcome screen as the page shows it, with what's typed.
    fn welcome_typed(&self, cx: &App) -> Option<(bool, WelcomeScreen)> {
        let (enabled, mut screen) = self.welcome_draft.clone()?;
        let description = self.description.read(cx).value().trim().to_owned();
        screen.description = (!description.is_empty()).then_some(description);
        for (channel, note) in screen.welcome_channels.iter_mut().zip(&self.channel_notes) {
            channel.description = note.read(cx).value().trim().to_owned();
        }
        Some((enabled, screen))
    }

    pub fn welcome_dirty(&self, cx: &App) -> bool {
        let Some(typed) = self.welcome_typed(cx) else { return false };
        let Some((enabled, loaded)) = &self.welcome else { return false };
        let mut loaded = loaded.clone();
        // Discord sends no description as null or "": both are none.
        loaded.description = loaded.description.filter(|text| !text.trim().is_empty());
        typed != (*enabled, loaded)
    }

    fn note_input(window: &mut Window, text: &str, cx: &mut Context<ServerSettings>) -> Entity<InputState> {
        let text = text.to_owned();
        let input = cx.new(|cx| InputState::new(window, cx).placeholder("What's this channel for?"));
        input.update(cx, |input, cx| input.set_value(text, window, cx));
        watch(&input, cx);
        input
    }

    fn fill_welcome(&mut self, enabled: bool, screen: WelcomeScreen, window: &mut Window, cx: &mut Context<ServerSettings>) {
        let description = screen.description.clone().unwrap_or_default();
        self.description.update(cx, |input, cx| input.set_value(description, window, cx));
        self.channel_notes = screen.welcome_channels.iter().map(|channel| Self::note_input(window, &channel.description, cx)).collect();
        self.welcome = Some((enabled, screen.clone()));
        self.welcome_draft = Some((enabled, screen));
        if matches!(self.editing, Some(Editing::WelcomeEmoji(_))) {
            self.editing = None;
        }
    }
}

/// The server's channels a member could be pointed at, in sidebar order.
fn text_channels(this: &ServerSettings, guild: Id<GuildMarker>, cx: &App) -> Vec<(Id<ChannelMarker>, String)> {
    let model = this.session.read(cx);
    let (Some(cache), Some(viewer)) = (model.cache(), model.viewer()) else { return Vec::new() };
    guilds::sidebar(cache, guild, viewer)
        .into_iter()
        .flat_map(|group| group.channels)
        .filter(|channel| matches!(channel.kind, ChannelType::GuildText | ChannelType::GuildAnnouncement | ChannelType::GuildForum | ChannelType::GuildMedia))
        .map(|channel| (channel.id, channel.name))
        .collect()
}

/// A box to tick, with its text.
fn check(id: impl Into<ElementId>, text: impl Into<SharedString>, on: bool, enabled: bool, cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(10.))
        .py(px(7.))
        .rounded(px(6.))
        .text_size(px(15.))
        .when(enabled, |this| this.cursor_pointer().hover(move |style| style.bg(c.hover)))
        .when(!enabled, |this| this.opacity(0.5))
        .child(
            div()
                .size(px(20.))
                .flex_none()
                .rounded(px(5.))
                .border_2()
                .border_color(if on { c.accent } else { c.text_muted })
                .when(on, |this| this.bg(c.accent))
                .flex()
                .items_center()
                .justify_center()
                .when(on, |this| this.child(Icon::new(IconName::Check).size(px(14.)).text_color(gpui_kit::white()))),
        )
        .child(div().truncate().child(text.into()))
}

/// A small switch-like chip for a question's settings.
fn chip(id: impl Into<ElementId>, text: &'static str, on: bool, enabled: bool, cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id(id)
        .px(px(10.))
        .py(px(4.))
        .rounded_full()
        .text_size(px(13.))
        .border_1()
        .border_color(if on { c.accent } else { c.border })
        .text_color(if on { c.text } else { c.text_muted })
        .when(on, |this| this.bg(c.accent.opacity(0.2)))
        .when(enabled, |this| this.cursor_pointer())
        .child(text)
}

fn community_notice(what: &str, cx: &App) -> AnyElement {
    let c = cx.colors();
    div()
        .px(px(16.))
        .py(px(14.))
        .rounded(px(8.))
        .bg(c.sidebar)
        .flex()
        .items_center()
        .gap(px(10.))
        .text_size(px(14.))
        .text_color(c.text_muted)
        .child(Icon::new(IconName::Info).size(px(18.)))
        .child(format!("{what} is only for Community servers. Turn on Community for this server in Discord first."))
        .into_any_element()
}

impl ServerSettings {
    fn is_community(&self, guild: Id<GuildMarker>, cx: &App) -> bool {
        self.session.read(cx).cache().is_some_and(|cache| community::is_community(cache, guild))
    }

    pub(super) fn load_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        self.community.onboarding = None;
        self.community.onboarding_draft = None;
        if !self.is_community(guild, cx) || !self.allowed(super::Section::Onboarding, cx) {
            return;
        }
        self.run(community::onboarding(&api, guild), |this, onboarding, _, _| {
            this.community.onboarding = Some(onboarding.clone());
            this.community.onboarding_draft = Some(onboarding);
        }, window, cx);
    }

    pub(super) fn save_onboarding(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(guild), Some(draft)) = (self.guild, self.community.onboarding_draft.clone()) else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        if let Some(prompt) = draft.prompts.iter().find(|prompt| prompt.title.trim().is_empty()) {
            self.error = Some(format!("Question {} needs a title.", draft.prompts.iter().position(|other| other.id == prompt.id).unwrap_or_default() + 1).into());
            cx.notify();
            return;
        }
        if let Some(prompt) = draft.prompts.iter().find(|prompt| prompt.options.is_empty()) {
            self.error = Some(format!("\"{}\" needs at least one answer.", prompt.title).into());
            cx.notify();
            return;
        }
        if let Some(prompt) = draft.prompts.iter().find(|prompt| prompt.options.iter().any(|option| option.title.trim().is_empty())) {
            self.error = Some(format!("Every answer to \"{}\" needs a title.", prompt.title).into());
            cx.notify();
            return;
        }
        if let Some(option) = draft.prompts.iter().flat_map(|prompt| &prompt.options).find(|option| option.role_ids.is_empty() && option.channel_ids.is_empty()) {
            self.error = Some(format!("\"{}\" needs a role or a channel to give.", option.title).into());
            cx.notify();
            return;
        }
        let mut draft = draft;
        for prompt in &mut draft.prompts {
            prompt.title = prompt.title.trim().to_owned();
            for option in &mut prompt.options {
                option.title = option.title.trim().to_owned();
                option.description = option.description.take().map(|text| text.trim().to_owned()).filter(|text| !text.is_empty());
            }
        }
        self.saving = true;
        self.run(community::edit_onboarding(&api, guild, &draft), |this, onboarding, _, _| {
            this.nag = false;
            this.community.editing = None;
            this.community.onboarding = Some(onboarding.clone());
            this.community.onboarding_draft = Some(onboarding);
        }, window, cx);
    }

    pub(super) fn reset_onboarding(&mut self) {
        self.community.onboarding_draft = self.community.onboarding.clone();
        self.community.editing = None;
    }

    /// Opens an answer to edit, its title and description in the boxes.
    fn edit_answer(&mut self, prompt: String, option: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(found) = self.community.onboarding_draft.as_ref().and_then(|draft| draft.prompts.iter().find(|p| p.id == prompt)?.options.iter().find(|o| o.id == option)).cloned() else { return };
        // Set before the boxes, whose changes land in the answer.
        self.community.editing = None;
        self.community.answer_title.update(cx, |input, cx| input.set_value(found.title.clone(), window, cx));
        self.community.answer_note.update(cx, |input, cx| input.set_value(found.description.clone().unwrap_or_default(), window, cx));
        self.community.emoji_search.update(cx, |input, cx| input.set_value("", window, cx));
        self.community.editing = Some(Editing::Answer { prompt, option });
        self.community.choosing_emoji = false;
        self.community.answer_title.update(cx, |input, cx| input.focus(window, cx));
        cx.notify();
    }

    fn rename_question(&mut self, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(title) = self.community.onboarding_draft.as_ref().and_then(|draft| draft.prompts.iter().find(|p| p.id == prompt)).map(|prompt| prompt.title.clone()) else { return };
        self.community.editing = None;
        self.community.question_title.update(cx, |input, cx| {
            input.set_value(title, window, cx);
            input.focus(window, cx);
        });
        self.community.editing = Some(Editing::Question(prompt));
        cx.notify();
    }

    fn stop_editing(&mut self, cx: &mut Context<Self>) {
        self.community.editing = None;
        self.community.choosing_emoji = false;
        cx.notify();
    }

    /// Puts what's typed in the open answer or question into the draft.
    fn commit_typed(&mut self, cx: &mut Context<Self>) {
        match self.community.editing.clone() {
            Some(Editing::Answer { prompt, option }) => {
                let title = self.community.answer_title.read(cx).value().to_string();
                let note = self.community.answer_note.read(cx).value().to_string();
                self.edit_answer_with(&prompt, &option, cx, |option| {
                    option.title = title;
                    option.description = (!note.trim().is_empty()).then_some(note);
                });
            }
            Some(Editing::Question(prompt)) => {
                let title = self.community.question_title.read(cx).value().to_string();
                self.edit_onboarding(cx, |draft| {
                    if let Some(prompt) = draft.prompts.iter_mut().find(|p| p.id == prompt) {
                        prompt.title = title;
                    }
                });
            }
            _ => {}
        }
    }

    fn edit_answer_with(&mut self, prompt: &str, option: &str, cx: &mut Context<Self>, change: impl FnOnce(&mut PromptOption)) {
        self.edit_onboarding(cx, |draft| {
            if let Some(option) = draft.prompts.iter_mut().find(|p| p.id == prompt).and_then(|p| p.options.iter_mut().find(|o| o.id == option)) {
                change(option);
            }
        });
    }

    fn add_answer(&mut self, prompt: String, window: &mut Window, cx: &mut Context<Self>) {
        let id = self.community.id();
        let option = id.clone();
        self.edit_onboarding(cx, |draft| {
            if let Some(found) = draft.prompts.iter_mut().find(|p| p.id == prompt) {
                found.options.push(PromptOption { id, ..Default::default() });
            }
        });
        self.edit_answer(prompt, option, window, cx);
    }

    /// The emoji that can be chosen: this server's own and Unicode ones,
    /// those named like what's searched for.
    fn emoji_choices(&self, guild: Id<GuildMarker>, cx: &App) -> Vec<(emoji_picker::Item, Chosen)> {
        let model = self.session.read(cx);
        let (Some(cache), Some(viewer)) = (model.cache(), model.viewer()) else { return Vec::new() };
        let mut servers = guilds::server_emojis(cache, None, viewer, &[guild]);
        servers.retain(|server| server.guild.id == guild);
        for emoji in servers.iter_mut().flat_map(|server| server.emoji.iter_mut()) {
            emoji.usable = true;
        }
        let query = self.community.emoji_search.read(cx).value().trim().trim_matches(':').to_lowercase();
        let items = if query.is_empty() {
            emoji_picker::suggestions(&servers, "", AppSettings::skin_tone(cx), 40).into_iter().filter(|item| item.from.is_some()).collect()
        } else {
            emoji_picker::suggestions(&servers, &query, AppSettings::skin_tone(cx), 40)
        };
        items
            .into_iter()
            .map(|item| {
                // Server emoji are kept as `<:name:id>`, Unicode ones as themselves.
                let chosen = match item.key.strip_prefix('<').and_then(|code| code.strip_suffix('>')) {
                    Some(code) => {
                        let mut parts = code.split(':');
                        let animated = parts.next() == Some("a");
                        let name = parts.next().unwrap_or_default().to_owned();
                        Chosen { id: parts.next().map(str::to_owned), name, animated }
                    }
                    None => Chosen { id: None, name: item.text.to_string(), animated: false },
                };
                (item, chosen)
            })
            .collect()
    }

    /// Puts `chosen` on whatever's choosing an emoji, or takes it off with none.
    pub(super) fn choose_emoji(&mut self, chosen: Option<Chosen>, cx: &mut Context<Self>) {
        match self.community.editing.clone() {
            Some(Editing::Answer { prompt, option }) => {
                self.edit_answer_with(&prompt, &option, cx, |option| {
                    option.emoji = None;
                    option.emoji_id = chosen.as_ref().and_then(|chosen| chosen.id.clone());
                    option.emoji_name = chosen.as_ref().map(|chosen| chosen.name.clone());
                    option.emoji_animated = chosen.as_ref().is_some_and(|chosen| chosen.animated);
                });
                self.community.choosing_emoji = false;
            }
            Some(Editing::WelcomeEmoji(channel)) => {
                if let Some(found) = self.community.welcome_draft.as_mut().and_then(|draft| draft.1.welcome_channels.iter_mut().find(|found| found.channel_id == channel)) {
                    found.emoji_id = chosen.as_ref().and_then(|chosen| chosen.id.clone());
                    found.emoji_name = chosen.map(|chosen| chosen.name);
                }
                self.community.editing = None;
            }
            Some(Editing::ForumReaction) => {
                self.channel_values(cx, |values| values.set_reaction(chosen.as_ref()));
                self.community.editing = None;
            }
            Some(Editing::ForumTag(ix)) => {
                self.channel_values(cx, |values| values.set_tag_emoji(ix, chosen.as_ref()));
                self.community.choosing_emoji = false;
            }
            _ => {}
        }
        self.error = None;
        cx.notify();
    }

    /// The emoji search and its choices.
    pub(super) fn render_emoji_choices(&self, guild: Id<GuildMarker>, has_emoji: bool, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let choices = self.emoji_choices(guild, cx);
        let searched = !self.community.emoji_search.read(cx).value().trim().is_empty();
        let grid = div().flex().flex_wrap().gap(px(2.)).children(choices.into_iter().enumerate().map(|(ix, (item, chosen))| {
            div()
                .id(("onboarding-emoji", ix))
                .size(px(36.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .hover(move |style| style.bg(c.hover))
                .child(emoji_picker::picture(item.picture.clone(), item.text.clone(), px(24.), false))
                .on_click(cx.listener(move |this, _, _, cx| this.choose_emoji(Some(chosen.clone()), cx)))
        }));
        div()
            .p(px(10.))
            .rounded(px(8.))
            .bg(c.base)
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(div().flex_1().child(Input::new(&self.community.emoji_search).h(px(34.)).aria_label("Find an emoji")))
                    .when(has_emoji, |this| {
                        this.child(super::text_button("onboarding-emoji-none", "No Emoji", c.text_muted).on_click(cx.listener(|this, _, _, cx| this.choose_emoji(None, cx))))
                    }),
            )
            .child(grid)
            .when(!searched, |this| this.child(div().text_size(px(12.)).text_color(c.text_muted).child("This server's emoji. Search to find any emoji.")))
            .into_any_element()
    }

    /// The open answer: its emoji, title, description and what it gives.
    fn render_answer_editor(&self, guild: Id<GuildMarker>, prompt_id: &str, option: &PromptOption, roles: &[(String, String)], channels: &[(Id<ChannelMarker>, String)], cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let (emoji_id, emoji_name, animated) = option_emoji(option);
        let has_emoji = emoji_name.is_some() || emoji_id.is_some();
        let emoji_button = div()
            .id("onboarding-answer-emoji")
            .size(px(40.))
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(6.))
            .bg(c.base)
            .cursor_pointer()
            .hover(move |style| style.bg(c.hover))
            .child(emoji_view(emoji_id.as_deref(), emoji_name.as_deref(), animated, px(24.)).unwrap_or_else(|| Icon::new(IconName::FaceSlightlySmiling).size(px(20.)).text_color(c.text_muted).into_any_element()))
            .on_click(cx.listener(|this, _, window, cx| {
                this.community.choosing_emoji = !this.community.choosing_emoji;
                this.community.emoji_search.update(cx, |input, cx| input.focus(window, cx));
                cx.notify();
            }));
        let toggles = |kind: &'static str, items: Vec<(String, String)>, picked: &[String], cx: &mut Context<Self>| {
            let (prompt, id) = (prompt_id.to_owned(), option.id.clone());
            div().flex().flex_wrap().gap(px(6.)).children(items.into_iter().enumerate().map(move |(ix, (item, name))| {
                let on = picked.contains(&item);
                let (prompt, id) = (prompt.clone(), id.clone());
                div()
                    .id(SharedString::from(format!("onboarding-{kind}-{ix}")))
                    .px(px(10.))
                    .py(px(4.))
                    .rounded_full()
                    .text_size(px(13.))
                    .border_1()
                    .border_color(if on { c.accent } else { c.border })
                    .text_color(if on { c.text } else { c.text_muted })
                    .when(on, |this| this.bg(c.accent.opacity(0.2)))
                    .cursor_pointer()
                    .child(name)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        let item = item.clone();
                        this.edit_answer_with(&prompt, &id, cx, |option| {
                            let list = if kind == "role" { &mut option.role_ids } else { &mut option.channel_ids };
                            if let Some(at) = list.iter().position(|picked| *picked == item) {
                                list.remove(at);
                            } else {
                                list.push(item);
                            }
                        });
                    }))
            }))
        };
        let role_items: Vec<(String, String)> = roles.iter().map(|(id, name)| (id.clone(), format!("@{name}"))).collect();
        let channel_items: Vec<(String, String)> = channels.iter().map(|(id, name)| (id.to_string(), format!("#{name}"))).collect();
        let section = |text: &'static str| div().mt(px(4.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text_muted).child(text);
        div()
            .p(px(12.))
            .rounded(px(8.))
            .border_1()
            .border_color(c.accent)
            .bg(c.base.opacity(0.5))
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(emoji_button)
                    .child(div().flex_1().child(Input::new(&self.community.answer_title).h(px(40.)).aria_label("Answer title"))),
            )
            .when(self.community.choosing_emoji, |this| this.child(self.render_emoji_choices(guild, has_emoji, cx)))
            .child(Input::new(&self.community.answer_note).h(px(36.)).aria_label("Answer description"))
            .child(section("ROLES IT GIVES"))
            .child(if role_items.is_empty() { div().text_size(px(13.)).text_color(c.text_muted).child("No roles the bot can give.").into_any_element() } else { toggles("role", role_items, &option.role_ids, cx).into_any_element() })
            .child(section("CHANNELS IT SHOWS"))
            .child(toggles("channel", channel_items, &option.channel_ids, cx))
            .child(div().mt(px(4.)).flex().justify_end().child(super::solid_button("onboarding-answer-done", "Done", c.accent).px(px(16.)).on_click(cx.listener(|this, _, _, cx| this.stop_editing(cx)))))
            .into_any_element()
    }

    fn edit_onboarding(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Onboarding)) {
        if let Some(draft) = self.community.onboarding_draft.as_mut() {
            change(draft);
            self.error = None;
            cx.notify();
        }
    }

    fn add_question(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let title = self.community.question.read(cx).value().trim().to_owned();
        if title.is_empty() || self.community.onboarding_draft.is_none() {
            return;
        }
        let id = self.community.id();
        self.edit_onboarding(cx, |draft| draft.prompts.push(Prompt { id, title, in_onboarding: true, ..Default::default() }));
        self.community.question.update(cx, |input, cx| input.set_value("", window, cx));
    }

    pub(super) fn load_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        self.community.welcome = None;
        self.community.welcome_draft = None;
        if !self.is_community(guild, cx) || !self.allowed(super::Section::WelcomeScreen, cx) {
            return;
        }
        let enabled = self.session.read(cx).cache().is_some_and(|cache| community::welcome_enabled(cache, guild));
        self.run(community::welcome_screen(&api, guild), move |this, screen, window, cx| this.community.fill_welcome(enabled, screen, window, cx), window, cx);
    }

    pub(super) fn save_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(guild), Some((enabled, screen))) = (self.guild, self.community.welcome_typed(cx)) else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        if let Some(channel) = screen.welcome_channels.iter().find(|channel| channel.description.is_empty()) {
            let name = self.session.read(cx).cache().and_then(|cache| channel.channel_id.parse().ok().and_then(|id: u64| cache.channel(Id::new(id)).and_then(|channel| channel.name.clone()))).unwrap_or_default();
            self.error = Some(format!("#{name} needs a description.").into());
            cx.notify();
            return;
        }
        self.saving = true;
        self.run(community::edit_welcome_screen(&api, guild, enabled, &screen), move |this, screen, window, cx| {
            this.nag = false;
            this.community.fill_welcome(enabled, screen, window, cx);
        }, window, cx);
    }

    pub(super) fn reset_welcome(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if let Some((enabled, screen)) = self.community.welcome.clone() {
            self.community.fill_welcome(enabled, screen, window, cx);
        }
    }

    pub(super) fn render_onboarding(&self, guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let title = div().mb(px(8.)).text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Onboarding");
        let intro = div().mb(px(20.)).text_size(px(14.)).text_color(c.text_muted).line_height(px(19.)).child("Pick the channels new members start with, and ask questions that give them roles and channels.");
        if !self.is_community(guild, cx) {
            return div().flex().flex_col().child(title).child(intro).child(community_notice("Onboarding", cx)).into_any_element();
        }
        let Some(draft) = self.community.onboarding_draft.clone() else {
            return div().flex().flex_col().child(title).child(intro).into_any_element();
        };
        let entity = cx.entity().downgrade();
        let channels = text_channels(self, guild, cx);
        let model = self.session.read(cx);
        let roles: Vec<(String, String)> = model
            .cache()
            .map(|cache| server_settings::roles(cache, guild).into_iter().filter(|role| role.id.get() != guild.get() && !role.managed).map(|role| (role.id.to_string(), role.name.clone())).collect())
            .unwrap_or_default();
        let name_of_channel = |id: &str| channels.iter().find(|(channel, _)| channel.to_string() == id).map(|(_, name)| format!("#{name}"));
        let name_of_role = |id: &str| roles.iter().find(|(role, _)| role == id).map(|(_, name)| format!("@{name}"));

        // The answer being edited, drawn here while `cx` is free.
        let mut editor = match &self.community.editing {
            Some(Editing::Answer { prompt, option }) => draft
                .prompts
                .iter()
                .find(|found| found.id == *prompt)
                .and_then(|found| found.options.iter().find(|found| found.id == *option))
                .map(|found| self.render_answer_editor(guild, prompt, found, &roles, &channels, cx)),
            _ => None,
        };
        let enabled = {
            let entity = entity.clone();
            switch_row(
                "onboarding-enabled",
                "Enable Onboarding",
                Some("New members answer the questions and land in the default channels."),
                draft.enabled,
                allowed,
                move |on, _, cx| {
                    entity.update(cx, |this, cx| this.edit_onboarding(cx, |draft| draft.enabled = on)).ok();
                },
                cx,
            )
        };
        let mode_entity = entity.clone();
        let mode = self.select(
            "onboarding-mode",
            if draft.mode == 0 { "Default channels only" } else { "Default channels and questions" },
            move |_| {
                [(0u8, "Default channels only"), (1, "Default channels and questions")]
                    .into_iter()
                    .map(|(mode, name)| {
                        let entity = mode_entity.clone();
                        MenuItem::action(name, move |_, cx| {
                            entity.update(cx, |this, cx| this.edit_onboarding(cx, |draft| draft.mode = mode)).ok();
                        })
                    })
                    .collect()
            },
            allowed,
            cx,
        );

        let picked = draft.default_channel_ids.len();
        let defaults = div().flex().flex_col().gap(px(2.)).children(channels.iter().map(|(channel, name)| {
            let id = channel.to_string();
            let on = draft.default_channel_ids.contains(&id);
            check(SharedString::from(format!("onboarding-default-{channel}")), format!("#{name}"), on, allowed, cx).when(allowed, |this| {
                this.on_click(cx.listener(move |this, _, _, cx| {
                    let id = id.clone();
                    this.edit_onboarding(cx, |draft| {
                        if let Some(at) = draft.default_channel_ids.iter().position(|channel| *channel == id) {
                            draft.default_channel_ids.remove(at);
                        } else {
                            draft.default_channel_ids.push(id);
                        }
                    });
                }))
            })
        }));

        let questions = draft.prompts.iter().enumerate().map(|(index, prompt)| {
            let toggle = |key: &'static str, text: &'static str, on: bool, set: fn(&mut Prompt, bool)| {
                chip(SharedString::from(format!("onboarding-{key}-{index}")), text, on, allowed, cx).when(allowed, |this| {
                    this.on_click(cx.listener(move |this, _, _, cx| {
                        this.edit_onboarding(cx, |draft| {
                            if let Some(prompt) = draft.prompts.get_mut(index) {
                                set(prompt, !on);
                            }
                        });
                    }))
                })
            };
            let prompt_id = prompt.id.clone();
            let answers: Vec<AnyElement> = prompt.options.iter().enumerate().map(|(at, option)| {
                if self.community.editing == Some(Editing::Answer { prompt: prompt_id.clone(), option: option.id.clone() })
                    && let Some(editor) = editor.take()
                {
                    return editor;
                }
                let gives: Vec<String> = option.role_ids.iter().filter_map(|id| name_of_role(id)).chain(option.channel_ids.iter().filter_map(|id| name_of_channel(id))).collect();
                let (emoji_id, emoji_name, animated) = option_emoji(option);
                let (open_prompt, open_option) = (prompt_id.clone(), option.id.clone());
                div()
                    .id(SharedString::from(format!("onboarding-answer-{index}-{at}")))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(c.base)
                    .text_size(px(14.))
                    .when(allowed, |this| this.cursor_pointer().hover(move |style| style.bg(c.hover)).on_click(cx.listener(move |this, _, window, cx| this.edit_answer(open_prompt.clone(), open_option.clone(), window, cx))))
                    .children(emoji_view(emoji_id.as_deref(), emoji_name.as_deref(), animated, px(20.)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(div().flex_none().font_weight(FontWeight::MEDIUM).child(if option.title.trim().is_empty() { "Untitled answer".to_owned() } else { option.title.clone() }))
                                    .child(div().flex_1().min_w_0().truncate().text_color(c.text_muted).child(gives.join(", "))),
                            )
                            .children(option.description.clone().filter(|text| !text.is_empty()).map(|text| div().truncate().text_size(px(12.)).text_color(c.text_muted).child(text))),
                    )
                    .when(allowed, |this| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("onboarding-answer-remove-{index}-{at}")))
                                .cursor_pointer()
                                .text_color(c.text_muted)
                                .hover(move |style| style.text_color(c.danger))
                                .child(Icon::new(IconName::Close).size(px(14.)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.edit_onboarding(cx, |draft| {
                                        if let Some(prompt) = draft.prompts.get_mut(index) {
                                            prompt.options.remove(at);
                                        }
                                    });
                                })),
                        )
                    })
                    .into_any_element()
            }).collect();
            let add_prompt = prompt.id.clone();
            let add = super::text_button(SharedString::from(format!("onboarding-add-answer-{index}")), "+ Add Answer", c.accent)
                .when(allowed && prompt.options.len() < 50, |this| this.on_click(cx.listener(move |this, _, window, cx| this.add_answer(add_prompt.clone(), window, cx))))
                .when(!(allowed && prompt.options.len() < 50), |this| this.opacity(0.5));
            let renaming = self.community.editing == Some(Editing::Question(prompt.id.clone()));
            let rename_prompt = prompt.id.clone();
            div()
                .p(px(16.))
                .rounded(px(8.))
                .bg(c.sidebar)
                .flex()
                .flex_col()
                .gap(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .when(!renaming, |this| this.child(div().flex_1().min_w_0().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).truncate().child(prompt.title.clone())))
                        .when(renaming, |this| this.child(div().flex_1().child(Input::new(&self.community.question_title).h(px(36.)).aria_label("Question"))))
                        .when(allowed, |this| {
                            this.child(if renaming {
                                super::solid_button(SharedString::from(format!("onboarding-rename-done-{index}")), "Done", c.accent).px(px(14.)).on_click(cx.listener(|this, _, _, cx| this.stop_editing(cx)))
                            } else {
                                super::text_button(SharedString::from(format!("onboarding-rename-{index}")), "Rename", c.text_muted).on_click(cx.listener(move |this, _, window, cx| this.rename_question(rename_prompt.clone(), window, cx)))
                            })
                        })
                        .when(allowed, |this| {
                            this.child(super::text_button(SharedString::from(format!("onboarding-delete-{index}")), "Delete", c.danger).on_click(cx.listener(move |this, _, _, cx| {
                                this.edit_onboarding(cx, |draft| {
                                    draft.prompts.remove(index);
                                });
                            })))
                        }),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(6.))
                        .child(toggle("required", "Required", prompt.required, |prompt, on| prompt.required = on))
                        .child(toggle("single", "One answer only", prompt.single_select, |prompt, on| prompt.single_select = on))
                        .child(toggle("pre-join", "Ask before joining", prompt.in_onboarding, |prompt, on| prompt.in_onboarding = on))
                        .child(toggle("dropdown", "Dropdown", prompt.kind == 1, |prompt, on| prompt.kind = u8::from(on))),
                )
                .child(div().flex().flex_col().gap(px(4.)).children(answers))
                .child(div().child(add))
        });

        div()
            .flex()
            .flex_col()
            // Room for the save bar.
            .pb(px(72.))
            .child(title)
            .child(intro)
            .child(enabled)
            .child(divider(cx))
            .child(label("WHAT COUNTS TOWARD DISCORD'S MINIMUMS", cx))
            .child(mode)
            .child(divider(cx))
            .child(label("DEFAULT CHANNELS", cx))
            .child(div().mb(px(8.)).text_size(px(14.)).text_color(c.text_muted).child(format!("{picked} picked. Discord asks for at least 7, and 5 that everyone can talk in.")))
            .child(defaults)
            .child(divider(cx))
            .child(label("QUESTIONS", cx))
            .child(div().flex().flex_col().gap(px(12.)).children(questions))
            .when(allowed && draft.prompts.len() < 15, |this| {
                this.child(
                    div()
                        .mt(px(12.))
                        .flex()
                        .gap(px(8.))
                        .child(div().flex_1().child(Input::new(&self.community.question).h(px(40.)).aria_label("New question")))
                        .child(super::solid_button("onboarding-add-question", "Add Question", c.accent).px(px(16.)).on_click(cx.listener(|this, _, window, cx| this.add_question(window, cx)))),
                )
            })
            .into_any_element()
    }

    pub(super) fn render_welcome(&self, guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let title = div().mb(px(8.)).text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Welcome Screen");
        let intro = div().mb(px(20.)).text_size(px(14.)).text_color(c.text_muted).line_height(px(19.)).child("Greet new members with what the server is about and the channels to start in.");
        if !self.is_community(guild, cx) {
            return div().flex().flex_col().child(title).child(intro).child(community_notice("The Welcome Screen", cx)).into_any_element();
        }
        let Some((enabled, screen)) = self.community.welcome_draft.clone() else {
            return div().flex().flex_col().child(title).child(intro).into_any_element();
        };
        let entity = cx.entity().downgrade();
        let channels = text_channels(self, guild, cx);
        let choosing = match &self.community.editing {
            Some(Editing::WelcomeEmoji(channel)) => screen.welcome_channels.iter().find(|found| found.channel_id == *channel).map(|found| found.emoji_name.is_some() || found.emoji_id.is_some()),
            _ => None,
        };
        let emoji_choices = choosing.map(|has_emoji| self.render_emoji_choices(guild, has_emoji, cx));
        let toggle_entity = entity.clone();
        let switch = switch_row(
            "welcome-enabled",
            "Enable Welcome Screen",
            Some("Shown to new members when they join."),
            enabled,
            allowed,
            move |on, _, cx| {
                toggle_entity
                    .update(cx, |this, cx| {
                        if let Some(draft) = this.community.welcome_draft.as_mut() {
                            draft.0 = on;
                        }
                        cx.notify();
                    })
                    .ok();
            },
            cx,
        );
        let rows = screen.welcome_channels.iter().zip(&self.community.channel_notes).enumerate().map(|(index, (channel, note))| {
            let name = channels.iter().find(|(id, _)| id.to_string() == channel.channel_id).map(|(_, name)| format!("#{name}")).unwrap_or_else(|| "#deleted-channel".into());
            div()
                .flex()
                .items_center()
                .gap(px(10.))
                .p(px(10.))
                .rounded(px(8.))
                .bg(c.sidebar)
                .child({
                    let choosing = self.community.editing == Some(Editing::WelcomeEmoji(channel.channel_id.clone()));
                    let channel_id = channel.channel_id.clone();
                    div()
                        .id(SharedString::from(format!("welcome-emoji-{index}")))
                        .size(px(48.))
                        .flex_none()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(6.))
                        .when(choosing, |this| this.bg(c.selected))
                        .when(allowed, |this| this.cursor_pointer().hover(move |style| style.bg(c.hover)))
                        .child(emoji_view(channel.emoji_id.as_deref(), channel.emoji_name.as_deref(), false, px(26.)).unwrap_or_else(|| Icon::new(IconName::FaceSlightlySmiling).size(px(22.)).text_color(c.text_muted).into_any_element()))
                        .when(allowed, |this| {
                            this.on_click(cx.listener(move |this, _, window, cx| {
                                let editing = Editing::WelcomeEmoji(channel_id.clone());
                                this.community.editing = if this.community.editing.as_ref() == Some(&editing) { None } else { Some(editing) };
                                this.community.emoji_search.update(cx, |input, cx| {
                                    input.set_value("", window, cx);
                                    input.focus(window, cx);
                                });
                                cx.notify();
                            }))
                        })
                })
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .flex_col()
                        .gap(px(4.))
                        .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child(name))
                        .child(Input::new(note).h(px(34.)).disabled(!allowed).aria_label("Channel description")),
                )
                .when(allowed, |this| {
                    this.child(
                        div()
                            .id(SharedString::from(format!("welcome-remove-{index}")))
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(move |style| style.text_color(c.danger))
                            .child(Icon::new(IconName::Close).size(px(16.)))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if let Some(draft) = this.community.welcome_draft.as_mut()
                                    && index < draft.1.welcome_channels.len()
                                {
                                    draft.1.welcome_channels.remove(index);
                                    this.community.channel_notes.remove(index);
                                }
                                cx.notify();
                            })),
                    )
                })
        });
        let rows: Vec<_> = rows.collect();
        let taken: Vec<String> = screen.welcome_channels.iter().map(|channel| channel.channel_id.clone()).collect();
        let free: Vec<(Id<ChannelMarker>, String)> = channels.iter().filter(|(id, _)| !taken.contains(&id.to_string())).cloned().collect();
        let add_entity = entity.clone();
        let add = self.select(
            "welcome-add-channel",
            "Add a channel…",
            move |_| {
                free.iter()
                    .map(|(id, name)| {
                        let (id, entity) = (*id, add_entity.clone());
                        MenuItem::action(format!("#{name}"), move |window, cx| {
                            entity
                                .update(cx, |this, cx| {
                                    let note = CommunityPage::note_input(window, "", cx);
                                    if let Some(draft) = this.community.welcome_draft.as_mut() {
                                        draft.1.welcome_channels.push(WelcomeChannel { channel_id: id.to_string(), ..Default::default() });
                                        this.community.channel_notes.push(note);
                                    }
                                    cx.notify();
                                })
                                .ok();
                        })
                    })
                    .collect()
            },
            allowed && screen.welcome_channels.len() < community::WELCOME_CHANNELS,
            cx,
        );

        div()
            .flex()
            .flex_col()
            // Room for the save bar.
            .pb(px(72.))
            .child(title)
            .child(intro)
            .child(switch)
            .child(divider(cx))
            .child(label("SERVER DESCRIPTION", cx))
            .child(Input::new(&self.community.description).h(px(40.)).disabled(!allowed).aria_label("Server description"))
            .child(divider(cx))
            .child(label("WELCOME CHANNELS", cx))
            .child(div().mb(px(8.)).text_size(px(14.)).text_color(c.text_muted).child(format!("Up to {} channels, each with a short description.", community::WELCOME_CHANNELS)))
            .child(div().flex().flex_col().gap(px(8.)).children(rows))
            .children(emoji_choices.map(|choices| div().mt(px(8.)).child(choices)))
            .child(div().mt(px(10.)).child(add))
            .into_any_element()
    }
}
