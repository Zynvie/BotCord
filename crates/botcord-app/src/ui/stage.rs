//! A stage channel's panel, in the member list's place: its topic, starting
//! and ending the stage, who is on stage, who asked to speak and who is
//! listening, and moving people between them.

use botcord_core::{
    session::{self, ApiError, ApiFuture},
    stage::{self, People},
    voice::VoiceMember,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, window_corner_radii};
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use twilight_model::{
    channel::{ChannelType, StageInstance},
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, UserMarker},
    },
};

use super::{
    avatar::Avatar,
    scroll_list::ScrollList,
    tooltip::{Tooltip, TooltipExt as _},
};
use crate::{
    session::SessionModel,
    settings::{AppSettings, Column},
    theme::ActiveColors,
    zoom::px,
};

/// What a row's button does.
type OnClick = Box<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// The stage channel open, if the open channel is one.
pub fn open_stage(session: &Entity<SessionModel>, cx: &App) -> Option<(Id<GuildMarker>, Id<ChannelMarker>)> {
    let model = session.read(cx);
    let guild = model.selected_guild?;
    let channel = model.selected_channel()?;
    let kind = model.cache()?.channel(channel)?.kind;
    (kind == ChannelType::GuildStageVoice).then_some((guild, channel))
}

pub struct StagePanel {
    session: Entity<SessionModel>,
    topic: Entity<InputState>,
    notify: bool,
    /// Changing the topic of a live stage.
    editing: bool,
    /// Asking before ending it.
    ending: bool,
    busy: bool,
    error: Option<SharedString>,
    /// The channel the panel was last drawn for, to start fresh on another.
    channel: Option<Id<ChannelMarker>>,
}

/// What the bot can do about its own place on the stage.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Own {
    NotThere,
    Speaker,
    /// In the audience; whether it can go up itself, and whether its hand is up.
    Listening { moderator: bool, can_ask: bool, asking: bool },
}

impl StagePanel {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        let topic = cx.new(|cx| InputState::new(window, cx).placeholder("What's the stage about?"));
        Self { session, topic, notify: false, editing: false, ending: false, busy: false, error: None, channel: None }
    }

    /// Sends `call`, showing what went wrong if it did.
    fn run<T: Send + 'static>(&mut self, call: ApiFuture<T>, done: impl FnOnce(&mut Self, &mut Context<Self>) + 'static, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        self.busy = true;
        self.error = None;
        let task = session::runtime().spawn(call);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(_)) => done(this, cx),
                    Ok(Err(ApiError::Forbidden)) => this.error = Some("Discord says the bot doesn't have permission to do that.".into()),
                    Ok(Err(error)) => this.error = Some(error.to_string().into()),
                    Err(_) => this.error = Some("Something went wrong.".into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn start(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        let Some(api) = self.session.read(cx).api() else { return };
        let topic = self.topic.read(cx).value().to_string();
        if let Some(problem) = stage::topic_problem(&topic) {
            self.error = Some(problem.into());
            cx.notify();
            return;
        }
        self.run(stage::start(&api, channel, &topic, self.notify), |this, _| this.notify = false, cx);
    }

    fn save_topic(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        let Some(api) = self.session.read(cx).api() else { return };
        let topic = self.topic.read(cx).value().to_string();
        if let Some(problem) = stage::topic_problem(&topic) {
            self.error = Some(problem.into());
            cx.notify();
            return;
        }
        self.run(stage::set_topic(&api, channel, &topic), |this, _| this.editing = false, cx);
    }

    fn end(&mut self, channel: Id<ChannelMarker>, cx: &mut Context<Self>) {
        let Some(api) = self.session.read(cx).api() else { return };
        self.ending = false;
        self.run(stage::end(&api, channel), |this, _| this.editing = false, cx);
    }

    /// Puts someone on stage or in the audience: the bot with `None`.
    fn set_speaker(&mut self, guild: Id<GuildMarker>, channel: Id<ChannelMarker>, user: Option<Id<UserMarker>>, speaker: bool, cx: &mut Context<Self>) {
        let Some(api) = self.session.read(cx).api() else { return };
        self.run(stage::set_speaker(&api, guild, channel, user, speaker), |_, _| {}, cx);
    }

    fn ask(&mut self, guild: Id<GuildMarker>, channel: Id<ChannelMarker>, ask: bool, cx: &mut Context<Self>) {
        let Some(api) = self.session.read(cx).api() else { return };
        self.run(stage::ask_to_speak(&api, guild, channel, ask, jiff::Timestamp::now().as_second()), |_, _| {}, cx);
    }

    fn edit_topic(&mut self, topic: String, window: &mut Window, cx: &mut Context<Self>) {
        self.editing = true;
        self.error = None;
        self.topic.update(cx, |input, cx| {
            input.set_value(topic, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }
}

fn button(id: impl Into<ElementId>, label: impl Into<SharedString>, icon: Option<IconName>, fill: Option<Hsla>, cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id(id.into())
        .h(px(32.))
        .px_3()
        .flex()
        .items_center()
        .justify_center()
        .gap_2()
        .rounded(px(8.))
        .cursor_pointer()
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .map(|this| match fill {
            Some(fill) => this.bg(fill).text_color(white()).hover(|style| style.opacity(0.85)),
            None => this.bg(c.hover).hover(|style| style.bg(c.border)),
        })
        .children(icon.map(|icon| Icon::new(icon).size(px(16.))))
        .child(label.into())
}

impl Render for StagePanel {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let radii = window_corner_radii(window, cx);
        let shell = div()
            .w(AppSettings::width(Column::Members, cx))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .bg(c.sidebar)
            .rounded_br(radii.bottom_right)
            .border_t_1()
            .border_color(c.border);
        let Some((guild, channel)) = open_stage(&self.session, cx) else { return shell };
        if self.channel != Some(channel) {
            self.channel = Some(channel);
            self.editing = false;
            self.ending = false;
            self.error = None;
            self.topic.update(cx, |input, cx| input.set_value("", window, cx));
        }
        let model = self.session.read(cx);
        let (Some(cache), Some(viewer)) = (model.cache(), model.viewer()) else { return shell };
        let live: Option<StageInstance> = stage::instance(cache, guild, channel);
        let moderator = stage::is_moderator(cache, channel, viewer);
        let can_notify = stage::can_notify(cache, channel, viewer);
        let people: People = stage::people(cache, guild, channel);
        let in_call = model.call.as_ref().is_some_and(|call| call.channel == channel);
        let own = match people.speakers.iter().chain(&people.asking).chain(&people.audience).find(|member| member.user == viewer) {
            None => Own::NotThere,
            Some(member) if !member.suppressed => Own::Speaker,
            Some(member) => Own::Listening { moderator, can_ask: stage::can_ask(cache, channel, viewer), asking: member.hand_raised.is_some() },
        };

        // The topic, with starting, editing and ending the stage.
        let mut head = div().p_3().flex().flex_col().gap_2().border_b_1().border_color(c.border);
        match (&live, self.editing) {
            (Some(stage), false) => {
                let topic = stage.topic.clone();
                head = head
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .child(div().px(px(6.)).py(px(1.)).rounded(px(4.)).bg(c.success).text_color(white()).text_size(px(11.)).font_weight(FontWeight::BOLD).child("LIVE"))
                            .child(div().text_size(px(12.)).text_color(c.text_muted).child({
                                let (speaking, listening) = (people.speakers.len(), people.asking.len() + people.audience.len());
                                format!("{speaking} speaking · {listening} listening")
                            })),
                    )
                    .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(topic.clone()))
                    .when(moderator && !self.ending, |this| {
                        this.child(
                            div()
                                .flex()
                                .gap_2()
                                .child(button("stage-edit", "Edit Topic", Some(IconName::Pencil), None, cx).on_click(cx.listener(move |this, _, window, cx| this.edit_topic(topic.clone(), window, cx))))
                                .child(button("stage-end", "End Stage", None, None, cx).text_color(c.danger).on_click(cx.listener(|this, _, _, cx| {
                                    this.ending = true;
                                    cx.notify();
                                }))),
                        )
                    })
                    .when(self.ending, |this| {
                        this.child(div().text_size(px(13.)).child("End the stage for everyone in it?"))
                            .child(
                                div()
                                    .flex()
                                    .gap_2()
                                    .child(button("stage-end-no", "Never Mind", None, None, cx).on_click(cx.listener(|this, _, _, cx| {
                                        this.ending = false;
                                        cx.notify();
                                    })))
                                    .child(button("stage-end-yes", "End Stage", None, Some(c.danger), cx).on_click(cx.listener(move |this, _, _, cx| this.end(channel, cx)))),
                            )
                    });
            }
            (Some(_), true) => {
                head = head.child(div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child("STAGE TOPIC")).child(Input::new(&self.topic)).child(
                    div()
                        .flex()
                        .gap_2()
                        .child(button("stage-topic-cancel", "Cancel", None, None, cx).on_click(cx.listener(|this, _, _, cx| {
                            this.editing = false;
                            cx.notify();
                        })))
                        .child(button("stage-topic-save", if self.busy { "Saving…" } else { "Save" }, None, Some(c.accent), cx).on_click(cx.listener(move |this, _, _, cx| this.save_topic(channel, cx)))),
                );
            }
            (None, _) if moderator => {
                let notify = self.notify;
                head = head
                    .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Start a Stage"))
                    .child(div().text_size(px(13.)).text_color(c.text_muted).child("Everyone joins as audience; speakers are invited up."))
                    .child(div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child("TOPIC"))
                    .child(Input::new(&self.topic))
                    .when(can_notify, |this| {
                        this.child(
                            div()
                                .id("stage-notify")
                                .flex()
                                .items_center()
                                .gap_2()
                                .cursor_pointer()
                                .text_size(px(13.))
                                .child(
                                    div()
                                        .size(px(18.))
                                        .rounded(px(4.))
                                        .border_1()
                                        .border_color(if notify { c.accent } else { c.text_muted })
                                        .when(notify, |this| this.bg(c.accent))
                                        .flex()
                                        .items_center()
                                        .justify_center()
                                        .when(notify, |this| this.child(Icon::new(IconName::Check).size(px(14.)).text_color(white()))),
                                )
                                .child("Notify everyone who can see it")
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.notify = !this.notify;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(button("stage-start", if self.busy { "Starting…" } else { "Start Stage" }, Some(IconName::RadioTower), Some(c.success), cx).on_click(cx.listener(move |this, _, _, cx| this.start(channel, cx))));
            }
            (None, _) => {
                head = head.child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("No stage right now")).child(div().text_size(px(13.)).text_color(c.text_muted).child("A stage moderator has to start one."));
            }
        }

        // The bot's own place.
        let own_row = match own {
            Own::NotThere => Some(button("stage-join", if in_call { "Joining…" } else { "Join Stage" }, Some(IconName::Headphones), Some(c.accent), cx).on_click(cx.listener(move |this, _, _, cx| {
                this.session.update(cx, |session, cx| session.join_voice(channel, cx));
            }))),
            Own::Speaker => Some(button("stage-down", "Move to Audience", Some(IconName::ArrowDown), None, cx).on_click(cx.listener(move |this, _, _, cx| this.set_speaker(guild, channel, None, false, cx)))),
            Own::Listening { moderator: true, .. } => Some(button("stage-up", "Become a Speaker", Some(IconName::Mic), Some(c.accent), cx).on_click(cx.listener(move |this, _, _, cx| this.set_speaker(guild, channel, None, true, cx)))),
            Own::Listening { can_ask: true, asking, .. } => Some(
                button("stage-hand", if asking { "Lower Hand" } else { "Raise Hand" }, Some(IconName::Hand), if asking { None } else { Some(c.accent) }, cx)
                    .on_click(cx.listener(move |this, _, _, cx| this.ask(guild, channel, !asking, cx))),
            ),
            Own::Listening { .. } => None,
        };
        let own_hint = matches!(own, Own::Listening { .. }).then(|| div().text_size(px(12.)).text_color(c.text_muted).child("The bot is in the audience: nobody hears what it plays."));

        let section = |label: &str, count: usize| div().pt_4().pb_1().px_2().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child(format!("{label} — {count}"));
        let mut list = div().px_2().pb_3().flex().flex_col();
        let groups = [("SPEAKERS", people.speakers.clone()), ("ASKING TO SPEAK", people.asking.clone()), ("AUDIENCE", people.audience.clone())];
        for (label, members) in groups {
            if members.is_empty() && label == "ASKING TO SPEAK" {
                continue;
            }
            list = list.child(section(label, members.len()));
            for member in members {
                list = list.child(self.member_row(member, guild, channel, moderator, viewer, cx));
            }
        }

        shell
            .child(head)
            .when(own_row.is_some() || own_hint.is_some() || self.error.is_some(), |this| {
                this.child(
                    div()
                        .p_3()
                        .flex()
                        .flex_col()
                        .gap_2()
                        .border_b_1()
                        .border_color(c.border)
                        .children(own_row)
                        .children(own_hint)
                        .children(self.error.clone().map(|error| div().text_size(px(13.)).text_color(c.danger).child(error))),
                )
            })
            .child(div().flex_1().min_h_0().child(ScrollList::new("stage-people", list)))
    }
}

impl StagePanel {
    fn member_row(&self, member: VoiceMember, guild: Id<GuildMarker>, channel: Id<ChannelMarker>, moderator: bool, viewer: Id<UserMarker>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let user = member.user;
        let speaking = crate::voice::is_speaking(user, cx);
        let own = user == viewer;
        let action = |icon: IconName, tip: &'static str, key: &'static str, click: OnClick| {
            div()
                .id(ElementId::Name(format!("stage-{key}-{user}").into()))
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(6.))
                .cursor_pointer()
                .text_color(c.text_muted)
                .hover(|style| style.bg(c.border).text_color(c.text))
                .child(Icon::new(icon).size(px(16.)))
                .on_click(click)
                .with_tooltip(ElementId::Name(format!("stage-{key}-tip-{user}").into()), Tooltip::text(tip))
        };
        // Moderators move others; the bot moves itself from the panel's button.
        let actions = (moderator && !own).then(|| {
            if member.suppressed {
                action(IconName::Mic, "Invite to Speak", "invite", Box::new(cx.listener(move |this, _, _, cx| this.set_speaker(guild, channel, Some(user), true, cx)))).into_any_element()
            } else {
                action(IconName::ArrowDown, "Move to Audience", "down", Box::new(cx.listener(move |this, _, _, cx| this.set_speaker(guild, channel, Some(user), false, cx)))).into_any_element()
            }
        });
        div()
            .id(ElementId::Name(format!("stage-member-{user}").into()))
            .group("stage-member")
            .h(px(42.))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .rounded(px(6.))
            .hover(|style| style.bg(c.hover))
            .child(
                div()
                    .flex_none()
                    .rounded_full()
                    .border_2()
                    .border_color(if speaking && !member.suppressed { c.success } else { transparent_black() })
                    .child(Avatar::new(member.avatar.clone(), member.name.clone(), user.get()).size(px(28.))),
            )
            .child(div().flex_1().min_w_0().truncate().text_color(if member.suppressed { c.text_muted } else { c.text }).font_weight(FontWeight::MEDIUM).child(member.name.clone()))
            .when(member.hand_raised.is_some() && member.suppressed, |this| this.child(Icon::new(IconName::Hand).size(px(16.)).text_color(c.warning)))
            .when(!member.suppressed && member.muted, |this| this.child(Icon::new(IconName::MicOff).size(px(16.)).text_color(c.text_muted)))
            .children(actions.map(|actions| div().invisible().group_hover("stage-member", |style| style.visible()).child(actions)))
    }
}
