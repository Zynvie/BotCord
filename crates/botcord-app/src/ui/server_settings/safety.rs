//! Safety Setup (who can talk, which images get filtered) and AutoMod.

use botcord_core::{
    automod::{self, Draft, Rule, Trigger, PRESETS, TIMEOUTS},
    guilds, server_settings,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::{
    channel::ChannelType,
    guild::MfaLevel,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker},
    },
};

use super::{ServerSettings, divider, label, solid_button, switch_row, text_button};
use crate::{theme::ActiveColors, ui::context_menu::MenuItem};

const VERIFICATION: &[(u8, &str, &str)] = &[
    (0, "None", "Unrestricted"),
    (1, "Low", "Must have a verified email on their Discord account."),
    (2, "Medium", "Must also be registered on Discord for longer than 5 minutes."),
    (3, "High", "Must also be a member of this server for longer than 10 minutes."),
    (4, "Highest", "Must have a verified phone on their Discord account."),
];

const CONTENT_FILTER: &[(u8, &str, &str)] = &[
    (0, "Don't filter", "Images from anyone are shown as they are."),
    (1, "Filter messages from members without roles", "Recommended for servers that give roles to people they trust."),
    (2, "Filter messages from all members", "Recommended for servers that want the strictest setting."),
];

/// The AutoMod kinds, in Discord's order, with what each is for.
const KINDS: &[(Trigger, &str)] = &[
    (Trigger::MentionSpam, "Stops messages that mention a lot of people at once."),
    (Trigger::Spam, "Stops messages that Discord's spam detection flags."),
    (Trigger::Preset, "Stops messages with words from Discord's lists."),
    (Trigger::Keyword, "Stops messages with words you pick. A server can have up to 6 of these."),
    (Trigger::Profile, "Keeps people with these words in their names or bios from talking."),
];

type Toggle = Box<dyn Fn(&mut Window, &mut App)>;

/// A rule being made or changed.
struct Editor {
    /// The rule's ID, or None for a new one.
    rule: Option<String>,
    enabled: bool,
    draft: Draft,
}

pub(super) struct SafetyPage {
    /// The verification level and image filter, as Discord has them and as the page shows them.
    base: Option<(u8, u8)>,
    draft: Option<(u8, u8)>,
    rules: Option<Vec<Rule>>,
    editor: Option<Editor>,
    name: Entity<InputState>,
    words: Entity<InputState>,
    allow: Entity<InputState>,
    limit: Entity<InputState>,
}

impl SafetyPage {
    pub fn new(window: &mut Window, cx: &mut Context<ServerSettings>) -> Self {
        let input = |placeholder: &'static str, window: &mut Window, cx: &mut Context<ServerSettings>| {
            let input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            cx.subscribe_in(&input, window, |this, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::PressEnter { .. } => this.save_rule(window, cx),
                    InputEvent::Change if this.error.is_some() => {
                        this.error = None;
                        cx.notify();
                    }
                    _ => {}
                }
            })
            .detach();
            input
        };
        Self {
            base: None,
            draft: None,
            rules: None,
            editor: None,
            name: input("Rule name", window, cx),
            words: input("cat, *dog*, bird*", window, cx),
            allow: input("Words this rule lets through", window, cx),
            limit: input("20", window, cx),
        }
    }

    pub fn clear(&mut self) {
        self.base = None;
        self.draft = None;
        self.rules = None;
        self.editor = None;
    }

    pub fn dirty(&self) -> bool {
        self.draft != self.base
    }
}

/// The server's text channels, for picking one.
pub(super) fn text_channels(this: &ServerSettings, guild: Id<GuildMarker>, cx: &App) -> Vec<(Id<ChannelMarker>, String)> {
    let model = this.session.read(cx);
    let (Some(cache), Some(viewer)) = (model.cache(), model.viewer()) else { return Vec::new() };
    guilds::sidebar(cache, guild, viewer)
        .into_iter()
        .flat_map(|group| group.channels)
        .filter(|channel| matches!(channel.kind, ChannelType::GuildText | ChannelType::GuildAnnouncement))
        .map(|channel| (channel.id, channel.name))
        .collect()
}

/// A round button that shows which of a list is picked.
fn radio(on: bool, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .flex_none()
        .size(px(20.))
        .rounded_full()
        .border_2()
        .border_color(if on { c.accent } else { c.text_muted })
        .flex()
        .items_center()
        .justify_center()
        .when(on, |this| this.child(div().size(px(10.)).rounded_full().bg(c.accent)))
}

fn checkbox(on: bool, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .flex_none()
        .size(px(20.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(4.))
        .border_1()
        .border_color(if on { c.accent } else { c.text_muted })
        .when(on, |this| this.bg(c.accent).child(Icon::new(IconName::Check).size(px(14.)).text_color(white())))
}

impl ServerSettings {
    pub(super) fn load_safety(&mut self, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let now = self.session.read(cx).cache().and_then(|cache| cache.guild(guild).map(|guild| (u8::from(guild.verification_level()), u8::from(guild.explicit_content_filter()))));
        self.safety.base = now;
        self.safety.draft = now;
    }

    pub(super) fn save_safety(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(guild), Some((level, filter))) = (self.guild, self.safety.draft) else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        self.saving = true;
        self.run(server_settings::edit_guild(&api, guild, serde_json::json!({"verification_level": level, "explicit_content_filter": filter})), move |this, _, _, _| {
            this.nag = false;
            this.safety.base = Some((level, filter));
        }, window, cx);
    }

    pub(super) fn reset_safety(&mut self) {
        self.safety.draft = self.safety.base;
    }

    fn choice_list(&self, id: &'static str, options: &'static [(u8, &'static str, &'static str)], picked: Option<u8>, enabled: bool, pick: fn(&mut (u8, u8), u8), cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        div().flex().flex_col().gap(px(8.)).children(options.iter().map(|&(value, title, note)| {
            let on = picked == Some(value);
            div()
                .id(SharedString::from(format!("{id}-{value}")))
                .px(px(12.))
                .py(px(10.))
                .rounded(px(8.))
                .bg(if on { c.hover } else { c.sidebar })
                .flex()
                .items_center()
                .gap(px(12.))
                .when(!enabled, |this| this.opacity(0.5))
                .when(enabled, |this| {
                    this.cursor_pointer().hover(move |style| style.bg(c.hover)).on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(draft) = this.safety.draft.as_mut() {
                            pick(draft, value);
                        }
                        cx.notify();
                    }))
                })
                .child(radio(on, cx))
                .child(div().flex().flex_col().gap(px(2.)).child(div().text_size(px(15.)).font_weight(FontWeight::MEDIUM).child(title)).child(div().text_size(px(13.)).text_color(c.text_muted).child(note)))
        }))
    }

    pub(super) fn render_safety(&self, guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let ready = allowed && self.safety.draft.is_some();
        let (level, filter) = self.safety.draft.unzip();
        let two_factor = self.session.read(cx).cache().and_then(|cache| cache.guild(guild).map(|guild| guild.mfa_level() == MfaLevel::Elevated)).unwrap_or(false);
        let levels = self.choice_list("verification", VERIFICATION, level, ready, |draft, value| draft.0 = value, cx);
        let filters = self.choice_list("content-filter", CONTENT_FILTER, filter, ready, |draft, value| draft.1 = value, cx);
        let mfa = switch_row("safety-2fa", "Require 2FA for moderator actions", Some("Moderators need two-factor authentication on their account to kick, ban or delete messages. Only the server owner can change this, so a bot can't."), two_factor, false, |_, _, _| {}, cx).into_any_element();
        div()
            .flex()
            .flex_col()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).mb(px(8.)).child("Safety Setup"))
            .child(div().text_size(px(14.)).text_color(c.text_muted).mb(px(24.)).child("Who can talk here, and which images Discord hides. For rules that block messages, see AutoMod."))
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).mb(px(4.)).child("Verification Level"))
            .child(div().text_size(px(14.)).text_color(c.text_muted).mb(px(12.)).child("Members of the server must meet these rules before they can send messages or DM members. This doesn't apply to members with a role."))
            .child(levels)
            .child(divider(cx))
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).mb(px(4.)).child("Sensitive Content Filter"))
            .child(div().text_size(px(14.)).text_color(c.text_muted).mb(px(12.)).child("Discord scans images sent here and blocks explicit ones."))
            .child(filters)
            .child(divider(cx))
            .child(mfa)
            .into_any_element()
    }

    // AutoMod.

    pub(super) fn safety_editing(&self) -> bool {
        self.safety.editor.is_some()
    }

    pub(super) fn load_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(guild), Some(api)) = (self.guild, self.session.read(cx).api()) else { return };
        self.safety.rules = None;
        self.safety.editor = None;
        self.run(automod::rules(&api, guild), |this, rules, _, _| this.safety.rules = Some(rules), window, cx);
    }

    fn open_editor(&mut self, rule: Option<&Rule>, trigger: Trigger, window: &mut Window, cx: &mut Context<Self>) {
        let draft = rule.map(Rule::draft).unwrap_or_else(|| Draft::new(trigger));
        let set = |input: &Entity<InputState>, text: String, window: &mut Window, cx: &mut Context<Self>| input.update(cx, |input, cx| input.set_value(text, window, cx));
        set(&self.safety.name.clone(), draft.name.clone(), window, cx);
        set(&self.safety.words.clone(), draft.words.join(", "), window, cx);
        set(&self.safety.allow.clone(), draft.allow.join(", "), window, cx);
        set(&self.safety.limit.clone(), draft.mention_limit.to_string(), window, cx);
        self.safety.editor = Some(Editor { rule: rule.map(|rule| rule.id.clone()), enabled: rule.is_none_or(|rule| rule.enabled), draft });
        self.error = None;
        cx.notify();
    }

    /// The editor's rule, with what's typed in its inputs.
    fn typed_draft(&self, cx: &App) -> Option<Draft> {
        let mut draft = self.safety.editor.as_ref()?.draft.clone();
        draft.name = self.safety.name.read(cx).value().trim().to_owned();
        draft.words = automod::word_list(&self.safety.words.read(cx).value());
        draft.allow = automod::word_list(&self.safety.allow.read(cx).value());
        draft.mention_limit = self.safety.limit.read(cx).value().trim().parse().unwrap_or(0);
        Some(draft)
    }

    fn save_rule(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(guild), Some(api)) = (self.guild, self.session.read(cx).api()) else { return };
        let (Some(draft), Some(editor)) = (self.typed_draft(cx), self.safety.editor.as_ref()) else { return };
        if self.saving {
            return;
        }
        let problem = draft.problem().or_else(|| (draft.trigger == Trigger::MentionSpam && !(1..=50).contains(&draft.mention_limit)).then_some("The mention limit is a number from 1 to 50."));
        if let Some(problem) = problem {
            self.error = Some(problem.into());
            cx.notify();
            return;
        }
        let call = match &editor.rule {
            Some(id) => automod::edit_rule(&api, guild, id, &draft, editor.enabled),
            None => automod::create_rule(&api, guild, &draft),
        };
        self.saving = true;
        self.error = None;
        self.run(call, |this, rule, _, _| {
            this.safety.editor = None;
            if let Some(rules) = this.safety.rules.as_mut() {
                match rules.iter_mut().find(|known| known.id == rule.id) {
                    Some(known) => *known = rule,
                    None => rules.push(rule),
                }
            }
        }, window, cx);
        cx.notify();
    }

    fn toggle_rule(&mut self, id: String, on: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(guild), Some(api)) = (self.guild, self.session.read(cx).api()) else { return };
        if let Some(rule) = self.safety.rules.as_mut().and_then(|rules| rules.iter_mut().find(|rule| rule.id == id)) {
            rule.enabled = on;
        }
        self.run(automod::set_enabled(&api, guild, &id, on), |this, rule, _, _| {
            if let Some(known) = this.safety.rules.as_mut().and_then(|rules| rules.iter_mut().find(|known| known.id == rule.id)) {
                *known = rule;
            }
        }, window, cx);
        cx.notify();
    }

    fn delete_rule(&mut self, id: String, name: String) {
        let Some(guild) = self.guild else { return };
        self.ask("Delete Rule", format!("Are you sure you want to delete '{name}'? Discord stops enforcing it right away."), "Delete", move |this, window, cx| {
            let Some(api) = this.session.read(cx).api() else { return };
            let id = id.clone();
            this.run(automod::delete_rule(&api, guild, &id), move |this, _, _, _| {
                if let Some(rules) = this.safety.rules.as_mut() {
                    rules.retain(|rule| rule.id != id);
                }
                if this.safety.editor.as_ref().is_some_and(|editor| editor.rule.as_deref() == Some(&id)) {
                    this.safety.editor = None;
                }
            }, window, cx);
        });
    }

    pub(super) fn render_automod(&self, guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let channels = text_channels(self, guild, cx);
        let Some(rules) = self.safety.rules.clone() else {
            return div()
                .flex()
                .flex_col()
                .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).mb(px(8.)).child("AutoMod"))
                .child(div().py(px(20.)).text_size(px(14.)).text_color(c.text_muted).child(if self.error.is_some() { "Couldn't load the rules." } else { "Loading…" }))
                .into_any_element();
        };
        let mut cards: Vec<AnyElement> = Vec::new();
        for &(trigger, about) in KINDS {
            let of_kind: Vec<&Rule> = rules.iter().filter(|rule| rule.trigger() == trigger).collect();
            cards.push(self.automod_card(trigger, about, &of_kind, &channels, allowed, cx).into_any_element());
        }
        let other: Vec<&Rule> = rules.iter().filter(|rule| matches!(rule.trigger(), Trigger::Other(_))).collect();
        if !other.is_empty() {
            cards.push(self.automod_card(Trigger::Other(0), "Rules of a kind BotCord can't change yet.", &other, &channels, false, cx).into_any_element());
        }
        div()
            .flex()
            .flex_col()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).mb(px(8.)).child("AutoMod"))
            .child(div().text_size(px(14.)).text_color(c.text_muted).mb(px(20.)).child("Discord stops messages these rules catch before anyone sees them. Rules keep working when the bot is offline."))
            .child(div().flex().flex_col().gap(px(16.)).children(cards))
            .into_any_element()
    }

    fn automod_card(&self, trigger: Trigger, about: &'static str, rules: &[&Rule], channels: &[(Id<ChannelMarker>, String)], allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let editing_new = self.safety.editor.as_ref().is_some_and(|editor| editor.rule.is_none() && editor.draft.trigger == trigger);
        let can_add = allowed && !matches!(trigger, Trigger::Other(_)) && rules.len() < trigger.limit() && self.safety.editor.is_none();
        let title = if matches!(trigger, Trigger::Other(_)) { "Other Rules" } else { trigger.default_name() };
        let channel_name = |id: &str| channels.iter().find(|(channel, _)| channel.to_string() == id).map(|(_, name)| name.clone());
        let mut rows: Vec<AnyElement> = Vec::new();
        for rule in rules {
            let editing = self.safety.editor.as_ref().is_some_and(|editor| editor.rule.as_deref() == Some(rule.id.as_str()));
            if editing {
                rows.push(self.rule_editor(channels, cx).into_any_element());
                continue;
            }
            let group = SharedString::from(format!("rule-{}", rule.id));
            let (id, name) = (rule.id.clone(), rule.name.clone());
            let toggle_entity = cx.entity().downgrade();
            let toggle_id = rule.id.clone();
            let editable = allowed && !matches!(trigger, Trigger::Other(_)) && self.safety.editor.is_none();
            let switch = {
                use gpui_kit::component::{Disableable as _, switch::Switch};
                Switch::new(SharedString::from(format!("rule-on-{}", rule.id)))
                    .checked(rule.enabled)
                    .disabled(!allowed)
                    .color(c.success)
                    .accessibility_label(SharedString::from(format!("{} on", rule.name)))
                    .on_click(move |on, window, cx| {
                        toggle_entity.update(cx, |this, cx| this.toggle_rule(toggle_id.clone(), *on, window, cx)).ok();
                    })
            };
            let rule_for_edit = (*rule).clone();
            rows.push(
                div()
                    .id(SharedString::from(format!("rule-row-{}", rule.id)))
                    .group(group.clone())
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .bg(c.base)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .when(editable, |this| {
                        this.cursor_pointer().hover(move |style| style.bg(c.hover)).on_click(cx.listener(move |this, _, window, cx| this.open_editor(Some(&rule_for_edit), trigger, window, cx)))
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().text_size(px(15.)).font_weight(FontWeight::MEDIUM).truncate().child(rule.name.clone()))
                            .child(div().text_size(px(13.)).text_color(c.text_muted).child(format!("{} — {}", rule.catches(), rule.responses(channel_name)))),
                    )
                    .when(allowed, |this| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("rule-delete-{}", rule.id)))
                                .invisible()
                                .group_hover(group.clone(), |style| style.visible())
                                .size(px(28.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .cursor_pointer()
                                .text_color(c.text_muted)
                                .hover(|style| style.bg(rgb(0xda373c)).text_color(rgb(0xffffff)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    cx.stop_propagation();
                                    this.delete_rule(id.clone(), name.clone());
                                    cx.notify();
                                }))
                                .child(Icon::new(IconName::Trash).size(px(16.))),
                        )
                    })
                    .child(div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(switch))
                    .into_any_element(),
            );
        }
        if editing_new {
            rows.push(self.rule_editor(channels, cx).into_any_element());
        }
        div()
            .p(px(16.))
            .rounded(px(8.))
            .bg(c.sidebar)
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(16.))
                    .child(div().flex_1().flex().flex_col().gap(px(2.)).child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(title)).child(div().text_size(px(14.)).text_color(c.text_muted).child(about)))
                    .when(!matches!(trigger, Trigger::Other(_)) && !editing_new && rules.len() < trigger.limit(), |this| {
                        this.child(
                            solid_button(SharedString::from(format!("rule-create-{}", trigger.number())), "Create", c.accent)
                                .when(!can_add, |this| this.opacity(0.5))
                                .when(can_add, |this| this.on_click(cx.listener(move |this, _, window, cx| this.open_editor(None, trigger, window, cx)))),
                        )
                    }),
            )
            .children(rows)
    }

    fn rule_editor(&self, channels: &[(Id<ChannelMarker>, String)], cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let Some(editor) = self.safety.editor.as_ref() else { return div().into_any_element() };
        let draft = &editor.draft;
        let trigger = draft.trigger;
        let entity = cx.entity().downgrade();
        let edit = move |change: fn(&mut Draft, Option<u64>), value: Option<u64>| {
            let entity = entity.clone();
            move |_: &mut Window, cx: &mut App| {
                entity
                    .update(cx, |this, cx| {
                        if let Some(editor) = this.safety.editor.as_mut() {
                            change(&mut editor.draft, value);
                        }
                        cx.notify();
                    })
                    .ok();
            }
        };
        let check_row = |id: SharedString, text: &'static str, on: bool, toggle: Toggle| {
            div()
                .id(id)
                .flex()
                .items_center()
                .gap(px(10.))
                .cursor_pointer()
                .text_size(px(14.))
                .on_click(move |_, window, cx| toggle(window, cx))
                .child(checkbox(on, cx))
                .child(text)
        };
        let mut form = div().p(px(16.)).rounded(px(8.)).bg(c.base).border_1().border_color(c.border).flex().flex_col().gap(px(8.));
        form = form.child(label("RULE NAME", cx)).child(Input::new(&self.safety.name).aria_label("Rule name"));
        if matches!(trigger, Trigger::Keyword | Trigger::Profile) {
            form = form
                .child(div().h(px(8.)))
                .child(label("WORDS TO BLOCK", cx))
                .child(Input::new(&self.safety.words).aria_label("Words to block"))
                .child(div().text_size(px(13.)).text_color(c.text_muted).child("Separate words with commas. Use * to match part of a word: cat* catches catch, *cat* catches concatenate."));
        }
        if trigger == Trigger::Preset {
            form = form.child(div().h(px(8.))).child(label("LISTS", cx));
            for &(preset, name) in PRESETS {
                let on = draft.presets.contains(&preset);
                let entity = cx.entity().downgrade();
                form = form.child(check_row(
                    SharedString::from(format!("rule-preset-{preset}")),
                    name,
                    on,
                    Box::new(move |_, cx| {
                        entity
                            .update(cx, |this, cx| {
                                if let Some(editor) = this.safety.editor.as_mut() {
                                    let presets = &mut editor.draft.presets;
                                    if let Some(at) = presets.iter().position(|known| *known == preset) {
                                        presets.remove(at);
                                    } else {
                                        presets.push(preset);
                                        presets.sort_unstable();
                                    }
                                }
                                cx.notify();
                            })
                            .ok();
                    }),
                ));
            }
        }
        if matches!(trigger, Trigger::Keyword | Trigger::Preset) {
            form = form.child(div().h(px(8.))).child(label("ALLOWED WORDS", cx)).child(Input::new(&self.safety.allow).aria_label("Allowed words"));
        }
        if trigger == Trigger::MentionSpam {
            form = form
                .child(div().h(px(8.)))
                .child(label("MENTION LIMIT", cx))
                .child(div().w(px(120.)).child(Input::new(&self.safety.limit).aria_label("Mention limit")))
                .child(div().text_size(px(13.)).text_color(c.text_muted).child("Messages with more unique user and role mentions than this are stopped. 1 to 50."));
        }
        form = form.child(div().h(px(8.))).child(label("RESPONSES", cx));
        let block_text = if trigger == Trigger::Profile { "Block member from talking" } else { "Block message" };
        form = form.child(check_row("rule-block".into(), block_text, draft.block, Box::new(edit(|draft, _| draft.block = !draft.block, None))));
        let alert_on = draft.alert.is_some();
        let first_channel = channels.first().map(|(id, _)| id.get());
        form = form.child(check_row("rule-alert".into(), "Send an alert to a channel", alert_on, Box::new(edit(|draft, first| draft.alert = if draft.alert.is_some() { None } else { first.map(|id| id.to_string()) }, first_channel))));
        if let Some(alert) = &draft.alert {
            let shown = channels.iter().find(|(id, _)| id.to_string() == *alert).map(|(_, name)| format!("#{name}")).unwrap_or_else(|| "Pick a channel".into());
            let options: Vec<(u64, String)> = channels.iter().map(|(id, name)| (id.get(), format!("#{name}"))).collect();
            let entity = cx.entity().downgrade();
            form = form.child(
                div().pl(px(30.)).w(px(330.)).child(self.select(
                    "rule-alert-channel",
                    shown,
                    move |_| {
                        options
                            .iter()
                            .map(|(id, name)| {
                                let (id, entity) = (*id, entity.clone());
                                MenuItem::action(name.clone(), move |_, cx| {
                                    entity
                                        .update(cx, |this, cx| {
                                            if let Some(editor) = this.safety.editor.as_mut() {
                                                editor.draft.alert = Some(id.to_string());
                                            }
                                            cx.notify();
                                        })
                                        .ok();
                                })
                            })
                            .collect()
                    },
                    true,
                    cx,
                )),
            );
        }
        if trigger.can_time_out() {
            let timeout_on = draft.timeout.is_some();
            form = form.child(check_row("rule-timeout".into(), "Time out the member", timeout_on, Box::new(edit(|draft, _| draft.timeout = if draft.timeout.is_some() { None } else { Some(60) }, None))));
            if let Some(seconds) = draft.timeout {
                let shown = TIMEOUTS.iter().find(|(s, _)| *s == seconds).map(|(_, name)| (*name).to_owned()).unwrap_or_else(|| format!("{seconds} seconds"));
                let entity = cx.entity().downgrade();
                form = form.child(
                    div().pl(px(30.)).w(px(330.)).child(self.select(
                        "rule-timeout-length",
                        shown,
                        move |_| {
                            TIMEOUTS
                                .iter()
                                .map(|&(seconds, name)| {
                                    let entity = entity.clone();
                                    MenuItem::action(name, move |_, cx| {
                                        entity
                                            .update(cx, |this, cx| {
                                                if let Some(editor) = this.safety.editor.as_mut() {
                                                    editor.draft.timeout = Some(seconds);
                                                }
                                                cx.notify();
                                            })
                                            .ok();
                                    })
                                })
                                .collect()
                        },
                        true,
                        cx,
                    )),
                );
            }
        }
        let saving = self.saving;
        let is_new = editor.rule.is_none();
        let error = self.error.clone();
        form.children(error.map(|error| div().mt(px(8.)).text_size(px(14.)).text_color(c.danger).child(error))).child(
            div()
                .mt(px(8.))
                .flex()
                .justify_end()
                .gap(px(8.))
                .child(text_button("rule-cancel", "Cancel", c.text).on_click(cx.listener(|this, _, _, cx| {
                    this.safety.editor = None;
                    this.error = None;
                    cx.notify();
                })))
                .child(
                    solid_button("rule-save", if saving { "Saving…" } else if is_new { "Create Rule" } else { "Save Rule" }, rgb(0x248046).into())
                        .when(saving, |this| this.opacity(0.6))
                        .on_click(cx.listener(|this, _, window, cx| this.save_rule(window, cx))),
                ),
        )
        .into_any_element()
    }
}
