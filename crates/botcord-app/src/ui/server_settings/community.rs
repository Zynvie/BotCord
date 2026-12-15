//! Onboarding and the Welcome Screen: what a Community server shows new
//! members before and after they join.

use botcord_core::{
    community::{self, Onboarding, Prompt, PromptOption, WelcomeChannel, WelcomeScreen},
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
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker},
    },
};

use super::{ServerSettings, divider, label, switch_row};
use crate::{theme::ActiveColors, ui::context_menu::MenuItem};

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
        watch(&question, cx);
        watch(&description, cx);
        Self { onboarding: None, onboarding_draft: None, question, welcome: None, welcome_draft: None, description, channel_notes: Vec::new(), nonce: 0 }
    }

    pub fn clear(&mut self) {
        self.onboarding = None;
        self.onboarding_draft = None;
        self.welcome = None;
        self.welcome_draft = None;
        self.channel_notes.clear();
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
        if let Some(prompt) = draft.prompts.iter().find(|prompt| prompt.options.is_empty()) {
            self.error = Some(format!("\"{}\" needs at least one answer.", prompt.title).into());
            cx.notify();
            return;
        }
        self.saving = true;
        self.run(community::edit_onboarding(&api, guild, &draft), |this, onboarding, _, _| {
            this.nag = false;
            this.community.onboarding = Some(onboarding.clone());
            this.community.onboarding_draft = Some(onboarding);
        }, window, cx);
    }

    pub(super) fn reset_onboarding(&mut self) {
        self.community.onboarding_draft = self.community.onboarding.clone();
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
            let answers = prompt.options.iter().enumerate().map(|(at, option)| {
                let gives: Vec<String> = option.role_ids.iter().filter_map(|id| name_of_role(id)).chain(option.channel_ids.iter().filter_map(|id| name_of_channel(id))).collect();
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .px(px(10.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .bg(c.base)
                    .text_size(px(14.))
                    .children(option.emoji.as_ref().and_then(|emoji| emoji.name.clone()).or_else(|| option.emoji_name.clone()))
                    .child(div().font_weight(FontWeight::MEDIUM).child(option.title.clone()))
                    .child(div().flex_1().min_w_0().truncate().text_color(c.text_muted).child(gives.join(", ")))
                    .when(allowed, |this| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("onboarding-answer-remove-{index}-{at}")))
                                .cursor_pointer()
                                .text_color(c.text_muted)
                                .hover(move |style| style.text_color(c.danger))
                                .child(Icon::new(IconName::Close).size(px(14.)))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    this.edit_onboarding(cx, |draft| {
                                        if let Some(prompt) = draft.prompts.get_mut(index) {
                                            prompt.options.remove(at);
                                        }
                                    });
                                })),
                        )
                    })
            });
            // Answers give a role or a channel, named after it.
            let add_entity = entity.clone();
            let (roles, channels) = (roles.clone(), channels.clone());
            let add = self.select(
                if index < ADD_IDS.len() { ADD_IDS[index] } else { "onboarding-add-answer" },
                "Add an answer…",
                move |_| {
                    let role_items = roles.iter().map(|(id, name)| (format!("@{name}"), name.clone(), Some(id.clone()), None));
                    let channel_items = channels.iter().map(|(id, name)| (format!("#{name}"), name.clone(), None, Some(id.to_string())));
                    role_items
                        .chain(channel_items)
                        .map(|(text, title, role, channel)| {
                            let entity = add_entity.clone();
                            MenuItem::action(text, move |_, cx| {
                                let (title, role, channel) = (title.clone(), role.clone(), channel.clone());
                                entity
                                    .update(cx, |this, cx| {
                                        let id = this.community.id();
                                        this.edit_onboarding(cx, |draft| {
                                            if let Some(prompt) = draft.prompts.get_mut(index) {
                                                prompt.options.push(PromptOption { id, title, role_ids: role.into_iter().collect(), channel_ids: channel.into_iter().collect(), ..Default::default() });
                                            }
                                        });
                                    })
                                    .ok();
                            })
                        })
                        .collect()
                },
                allowed && prompt.options.len() < 50,
                cx,
            );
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
                        .child(div().flex_1().min_w_0().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).truncate().child(prompt.title.clone()))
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
                .child(add)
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
                .child(div().w(px(56.)).flex_none().text_size(px(20.)).flex().justify_center().child(channel.emoji_name.clone().unwrap_or_else(|| "💬".into())))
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
            .child(div().mt(px(10.)).child(add))
            .into_any_element()
    }
}

/// Each question's answer dropdown needs its own place on screen.
const ADD_IDS: [&str; 15] = [
    "onboarding-add-0", "onboarding-add-1", "onboarding-add-2", "onboarding-add-3", "onboarding-add-4", "onboarding-add-5", "onboarding-add-6", "onboarding-add-7",
    "onboarding-add-8", "onboarding-add-9", "onboarding-add-10", "onboarding-add-11", "onboarding-add-12", "onboarding-add-13", "onboarding-add-14",
];
