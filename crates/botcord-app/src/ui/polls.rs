//! Polls: drawn in messages, made from the message box's + menu, and who
//! voted for what. Bots can't vote through Discord's API, so a poll here
//! only shows how it stands.

use std::rc::Rc;

use botcord_core::{
    messages::{ChatMessage, ReactionEmoji, avatar_url},
    polls::{self, AnswerEmoji, PollDraft, PollView},
    session,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::component::switch::Switch;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, MessageMarker},
};

use super::{
    avatar::Avatar,
    chat::reaction_picture,
    tooltip::{Tooltip, TooltipExt as _},
};
use crate::{messages::MessageStore, session::SessionModel, theme::ActiveColors};

/// Discord's default poll length: a day.
const DEFAULT_DURATION: usize = 3;

struct Modals(Entity<PollModal>);

impl Global for Modals {}

/// Opens "Create a Poll" for `channel`.
pub fn create(channel: Id<ChannelMarker>, store: Entity<MessageStore>, window: &mut Window, cx: &mut App) {
    if let Some(modal) = cx.try_global::<Modals>().map(|modal| modal.0.clone()) {
        modal.update(cx, |modal, cx| modal.create(channel, store, window, cx));
    }
}

/// Shows who voted for `answer`, with the other answers a click away.
pub fn voters(message: &ChatMessage, answer: u8, window: &mut Window, cx: &mut App) {
    let Some(poll) = message.poll.as_deref() else { return };
    let (channel, id, poll) = (message.channel_id, message.id, poll.clone());
    if let Some(modal) = cx.try_global::<Modals>().map(|modal| modal.0.clone()) {
        modal.update(cx, |modal, cx| modal.voters(channel, id, poll, answer, window, cx));
    }
}

fn answer_picture(emoji: &AnswerEmoji, size: Pixels) -> AnyElement {
    let emoji = match emoji {
        AnswerEmoji::Unicode(text) => ReactionEmoji::Unicode(text.clone()),
        AnswerEmoji::Custom { id, animated } => ReactionEmoji::Custom { id: *id, name: String::new(), animated: *animated },
    };
    reaction_picture(&emoji, size)
}

fn votes(count: u64) -> String {
    if count == 1 { "1 vote".to_owned() } else { format!("{count} votes") }
}

/// A poll as a message shows it: each answer with a bar for its share.
/// Clicking an answer shows who picked it. `end` is set when the bot can
/// end the poll, being its own and still open.
pub fn card(message: &Rc<ChatMessage>, poll: &PollView, now: i64, end: Option<Entity<MessageStore>>, cx: &App) -> AnyElement {
    let c = cx.colors();
    let id = message.id.get() as usize;
    let ended = poll.ended(now);
    let winners = if ended { poll.winners() } else { Vec::new() };
    let answers = poll.answers.iter().enumerate().map(|(ix, answer)| {
        let share = poll.share(answer);
        let won = winners.contains(&answer.id);
        let fill = if won { c.success.opacity(0.22) } else { c.accent.opacity(0.18) };
        let (message, answer_id) = (message.clone(), answer.id);
        div()
            .id(("poll-answer", id ^ ix.wrapping_mul(0x9e37)))
            .relative()
            .h(px(44.))
            .rounded(px(8.))
            .border_1()
            .border_color(if won { c.success } else { c.border })
            .bg(c.hover.opacity(0.5))
            .overflow_hidden()
            .cursor_pointer()
            .hover(|style| style.border_color(if won { c.success } else { c.text_muted }))
            .on_click(move |_, window, cx| voters(&message, answer_id, window, cx))
            .child(div().absolute().left_0().top_0().bottom_0().w(relative(share)).bg(fill))
            .child(
                div()
                    .relative()
                    .size_full()
                    .px_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .children(answer.emoji.as_ref().map(|emoji| answer_picture(emoji, px(20.))))
                    .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(answer.text.clone()))
                    .when(won, |this| this.child(Icon::new(IconName::CircleCheck).size(px(16.)).text_color(c.success)))
                    .child(div().flex_none().text_size(px(13.)).text_color(c.text_muted).child(votes(answer.votes)))
                    .child(div().flex_none().w(px(40.)).flex().justify_end().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).child(format!("{:.0}%", share * 100.))),
            )
            .with_tooltip(SharedString::from(format!("poll-answer-tip-{id}-{ix}")), Tooltip::text("See who voted"))
    });
    let status = match poll.expiry {
        _ if ended => "Poll closed".to_owned(),
        Some(expiry) => polls::time_left(expiry, now),
        None => String::new(),
    };
    let end = end.filter(|_| !ended).map(|store| {
        let (channel, message) = (message.channel_id, message.id);
        div()
            .id(("end-poll", id))
            .ml_auto()
            .px_3()
            .h(px(32.))
            .flex()
            .items_center()
            .rounded(px(8.))
            .cursor_pointer()
            .bg(c.hover)
            .text_size(px(13.))
            .font_weight(FontWeight::MEDIUM)
            .hover(|style| style.bg(c.border))
            .on_click(move |_, _, cx| store.update(cx, |store, cx| store.end_poll(channel, message, cx)))
            .child("End Poll")
    });
    div()
        .id(("poll", id))
        .w_full()
        .max_w(px(480.))
        .p_4()
        .flex()
        .flex_col()
        .gap_2()
        .rounded(px(8.))
        .bg(c.card)
        .border_1()
        .border_color(c.border)
        .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child(poll.question.clone()))
        .child(div().text_size(px(13.)).text_color(c.text_muted).child(if poll.multiselect { "Select one or more answers" } else { "Select one answer" }))
        .child(div().mt_1().flex().flex_col().gap_2().children(answers))
        .child(
            div()
                .mt_1()
                .flex()
                .items_center()
                .gap_2()
                .text_size(px(13.))
                .text_color(c.text_muted)
                .child(votes(poll.total))
                .when(!status.is_empty(), |this| this.child("•").child(status))
                .children(end),
        )
        .into_any_element()
}

enum Voters {
    Loading,
    Loaded(Vec<Voter>),
    Failed(SharedString),
}

struct Voter {
    id: u64,
    name: SharedString,
    username: SharedString,
    avatar: String,
}

enum Mode {
    Closed,
    Create {
        channel: Id<ChannelMarker>,
        store: Entity<MessageStore>,
    },
    Voters {
        channel: Id<ChannelMarker>,
        message: Id<MessageMarker>,
        poll: PollView,
        answer: u8,
        list: Voters,
    },
}

pub struct PollModal {
    session: Entity<SessionModel>,
    mode: Mode,
    question: Entity<InputState>,
    answers: Vec<Entity<InputState>>,
    duration: usize,
    multiselect: bool,
    error: Option<SharedString>,
    focus: FocusHandle,
    /// Counts voter fetches, so a slow one for another answer is dropped.
    fetches: u64,
}

impl PollModal {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Modals(cx.entity()));
        let question = cx.new(|cx| InputState::new(window, cx).placeholder("What question do you want to ask?"));
        Self { session, mode: Mode::Closed, question, answers: Vec::new(), duration: DEFAULT_DURATION, multiselect: false, error: None, focus: cx.focus_handle(), fetches: 0 }
    }

    fn answer_input(window: &mut Window, cx: &mut Context<Self>) -> Entity<InputState> {
        cx.new(|cx| InputState::new(window, cx).placeholder("Type your answer"))
    }

    fn create(&mut self, channel: Id<ChannelMarker>, store: Entity<MessageStore>, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = Mode::Create { channel, store };
        self.answers = vec![Self::answer_input(window, cx), Self::answer_input(window, cx)];
        self.duration = DEFAULT_DURATION;
        self.multiselect = false;
        self.error = None;
        self.question.update(cx, |question, cx| {
            question.set_value("", window, cx);
            question.focus(window, cx);
        });
        cx.notify();
    }

    fn voters(&mut self, channel: Id<ChannelMarker>, message: Id<MessageMarker>, poll: PollView, answer: u8, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = Mode::Voters { channel, message, poll, answer, list: Voters::Loading };
        window.focus(&self.focus, cx);
        self.fetch_voters(cx);
    }

    fn pick_answer(&mut self, picked: u8, cx: &mut Context<Self>) {
        let Mode::Voters { answer, list, .. } = &mut self.mode else { return };
        if *answer == picked {
            return;
        }
        *answer = picked;
        *list = Voters::Loading;
        self.fetch_voters(cx);
    }

    fn fetch_voters(&mut self, cx: &mut Context<Self>) {
        let Mode::Voters { channel, message, answer, .. } = &self.mode else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        self.fetches += 1;
        let fetch = self.fetches;
        let request = session::runtime().spawn(api.poll_voters(*channel, *message, *answer));
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = request.await.map_err(|error| error.to_string()).and_then(|result| result.map_err(|error| error.to_string()));
            this.update(cx, |this, cx| {
                if this.fetches != fetch {
                    return;
                }
                let Mode::Voters { list, .. } = &mut this.mode else { return };
                *list = match result {
                    Ok(users) => Voters::Loaded(
                        users
                            .into_iter()
                            .map(|user| Voter {
                                id: user.id.get(),
                                name: user.global_name.clone().unwrap_or_else(|| user.name.clone()).into(),
                                username: user.name.into(),
                                avatar: avatar_url(user.id, user.avatar, 64),
                            })
                            .collect(),
                    ),
                    Err(error) => {
                        tracing::warn!(%error, "could not load poll voters");
                        Voters::Failed(format!("Couldn't load who voted: {error}").into())
                    }
                };
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if !matches!(self.mode, Mode::Closed) {
            self.mode = Mode::Closed;
            cx.notify();
        }
    }

    /// Tab and shift-tab go from box to box, as in a form.
    fn move_focus(&mut self, back: bool, window: &mut Window, cx: &mut Context<Self>) {
        let boxes: Vec<_> = std::iter::once(&self.question).chain(&self.answers).cloned().collect();
        let at = boxes.iter().position(|input| input.read(cx).focus_handle(cx).is_focused(window)).unwrap_or(0);
        let next = if back { (at + boxes.len() - 1) % boxes.len() } else { (at + 1) % boxes.len() };
        boxes[next].update(cx, |input, cx| input.focus(window, cx));
    }

    fn add_answer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.answers.len() < polls::MAX_ANSWERS {
            let input = Self::answer_input(window, cx);
            input.update(cx, |input, cx| input.focus(window, cx));
            self.answers.push(input);
            cx.notify();
        }
    }

    fn post(&mut self, cx: &mut Context<Self>) {
        let Mode::Create { channel, store } = &self.mode else { return };
        let question = self.question.read(cx).value().trim().to_owned();
        let answers: Vec<String> = self.answers.iter().map(|answer| answer.read(cx).value().trim().to_owned()).filter(|answer| !answer.is_empty()).collect();
        let error = if question.is_empty() {
            Some("Ask a question first.".to_owned())
        } else if question.chars().count() > polls::MAX_QUESTION {
            Some(format!("Questions can be at most {} characters.", polls::MAX_QUESTION))
        } else if answers.is_empty() {
            Some("Add at least one answer.".to_owned())
        } else if answers.iter().any(|answer| answer.chars().count() > polls::MAX_ANSWER) {
            Some(format!("Answers can be at most {} characters.", polls::MAX_ANSWER))
        } else {
            None
        };
        if let Some(error) = error {
            self.error = Some(error.into());
            cx.notify();
            return;
        }
        let draft = PollDraft { question, answers, hours: polls::DURATIONS[self.duration].1, multiselect: self.multiselect };
        let (channel, store) = (*channel, store.clone());
        store.update(cx, |store, cx| store.send_poll(channel, draft, cx));
        self.mode = Mode::Closed;
        cx.notify();
    }

    fn render_create(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let c = cx.colors();
        let label = |text: &'static str| div().mt_4().mb_2().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child(text);
        let removable = self.answers.len() > 1;
        let answers = self.answers.iter().enumerate().map(|(ix, input)| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(div().flex_1().child(Input::new(input)))
                .when(removable, |this| {
                    this.child(
                        div()
                            .id(("remove-answer", ix))
                            .p_1()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(|style| style.text_color(c.danger))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                if this.answers.len() > 1 {
                                    this.answers.remove(ix);
                                    cx.notify();
                                }
                            }))
                            .child(Icon::new(IconName::Trash).size(px(16.))),
                    )
                })
        });
        let add = (self.answers.len() < polls::MAX_ANSWERS).then(|| {
            div()
                .id("add-answer")
                .mt_2()
                .flex()
                .items_center()
                .gap_1()
                .text_size(px(14.))
                .text_color(c.link)
                .cursor_pointer()
                .hover(|style| style.underline())
                .on_click(cx.listener(|this, _, window, cx| this.add_answer(window, cx)))
                .child(Icon::new(IconName::Plus).size(px(14.)))
                .child("Add another answer")
        });
        let chip = |ix: usize, text: &'static str, picked: bool| {
            div()
                .id(("poll-duration", ix))
                .h(px(32.))
                .px_3()
                .flex()
                .items_center()
                .rounded(px(8.))
                .border_1()
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(FontWeight::MEDIUM)
                .when(picked, |this| this.bg(c.accent.opacity(0.18)).border_color(c.accent))
                .when(!picked, |this| this.border_color(c.border).hover(|style| style.bg(c.hover)))
                .child(text)
        };
        let durations = polls::DURATIONS.iter().enumerate().map(|(ix, (text, _))| {
            chip(ix, text, ix == self.duration).on_click(cx.listener(move |this, _, _, cx| {
                this.duration = ix;
                cx.notify();
            }))
        });
        let multiselect = self.multiselect;
        dialog(cx)
            .child(
                div()
                    .p_4()
                    .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Create a Poll"))
                    .child(label("QUESTION"))
                    .child(Input::new(&self.question))
                    .child(label("ANSWERS"))
                    .child(div().flex().flex_col().gap_2().children(answers))
                    .children(add)
                    .child(label("DURATION"))
                    .child(div().flex().flex_wrap().gap_2().children(durations))
                    .child(
                        div()
                            .mt_4()
                            .flex()
                            .items_center()
                            .justify_between()
                            .child(div().text_size(px(14.)).child("Allow Multiple Answers"))
                            .child(Switch::new("poll-multiselect").checked(multiselect).color(c.success).accessibility_label("Allow Multiple Answers").on_click(cx.listener(
                                |this, checked: &bool, _, cx| {
                                    this.multiselect = *checked;
                                    cx.notify();
                                },
                            ))),
                    )
                    .children(self.error.clone().map(|error| div().mt_3().text_size(px(13.)).text_color(c.danger).child(error))),
            )
            .child(
                footer(cx)
                    .child(button("poll-cancel", "Cancel").hover(|this| this.underline()).on_click(cx.listener(|this, _, _, cx| this.close(cx))))
                    .child(
                        button("poll-post", "Post")
                            .bg(c.accent)
                            .text_color(white())
                            .hover(|this| this.opacity(0.85))
                            .on_click(cx.listener(|this, _, _, cx| this.post(cx))),
                    ),
            )
    }

    fn render_voters(&self, cx: &mut Context<Self>) -> Stateful<Div> {
        let c = cx.colors();
        let Mode::Voters { poll, answer: picked, list, .. } = &self.mode else { return dialog(cx) };
        let answers = poll.answers.iter().map(|answer| {
            let (id, on) = (answer.id, answer.id == *picked);
            div()
                .id(("voters-answer", id as usize))
                .px_2()
                .py(px(6.))
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(4.))
                .cursor_pointer()
                .when(on, |this| this.bg(c.selected))
                .when(!on, |this| this.text_color(c.text_muted).hover(|style| style.bg(c.hover).text_color(c.text)))
                .on_click(cx.listener(move |this, _, _, cx| this.pick_answer(id, cx)))
                .children(answer.emoji.as_ref().map(|emoji| answer_picture(emoji, px(18.))))
                .child(div().flex_1().min_w_0().truncate().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(answer.text.clone()))
                .child(div().flex_none().text_size(px(12.)).child(answer.votes.to_string()))
        });
        let list = match list {
            Voters::Loading => div().p_4().text_color(c.text_muted).child("Loading…").into_any_element(),
            Voters::Failed(error) => div().p_4().text_size(px(14.)).text_color(c.danger).child(error.clone()).into_any_element(),
            Voters::Loaded(voters) if voters.is_empty() => div().p_4().text_color(c.text_muted).child("No one has picked this answer yet.").into_any_element(),
            Voters::Loaded(voters) => div()
                .flex()
                .flex_col()
                .children(voters.iter().map(|voter| {
                    div()
                        .px_2()
                        .py(px(6.))
                        .flex()
                        .items_center()
                        .gap_3()
                        .child(Avatar::new(voter.avatar.clone(), voter.name.clone(), voter.id).size(px(32.)))
                        .child(div().font_weight(FontWeight::MEDIUM).child(voter.name.clone()))
                        .child(div().text_size(px(13.)).text_color(c.text_muted).child(voter.username.clone()))
                }))
                .when(voters.len() >= 100, |this| this.child(div().p_2().text_size(px(12.)).text_color(c.text_muted).child("Showing the first 100.")))
                .into_any_element(),
        };
        dialog(cx)
            .w(px(620.))
            .child(
                div()
                    .p_4()
                    .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(poll.question.clone()))
                    .child(div().mt_1().text_size(px(13.)).text_color(c.text_muted).child(format!("{} · Bots can't vote in polls", votes(poll.total)))),
            )
            .child(
                div()
                    .h(px(320.))
                    .flex()
                    .border_t_1()
                    .border_color(c.border)
                    .child(div().id("voters-answers").w(px(220.)).flex_none().p_2().flex().flex_col().gap_1().overflow_y_scroll().border_r_1().border_color(c.border).children(answers))
                    .child(div().id("voters-list").flex_1().min_w_0().p_2().overflow_y_scroll().child(list)),
            )
    }
}

fn dialog(cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id("poll-dialog")
        .w(px(460.))
        .max_w_full()
        .rounded(px(12.))
        .bg(c.card)
        .border_1()
        .border_color(c.border)
        .shadow_lg()
        .overflow_hidden()
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
}

fn footer(cx: &App) -> Div {
    div().p_4().flex().justify_end().gap_2().bg(cx.colors().sidebar)
}

fn button(id: &'static str, label: &'static str) -> Stateful<Div> {
    div().id(id).h(px(38.)).px_4().flex().items_center().rounded(px(8.)).cursor_pointer().font_weight(FontWeight::MEDIUM).text_size(px(14.)).child(label)
}

impl Render for PollModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dialog = match self.mode {
            Mode::Closed => return div().into_any_element(),
            Mode::Create { .. } => self.render_create(cx),
            Mode::Voters { .. } => self.render_voters(cx),
        };
        div()
            .id("poll-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, window, cx| match event.keystroke.key.as_str() {
                "escape" => {
                    this.close(cx);
                    cx.stop_propagation();
                }
                "tab" if matches!(this.mode, Mode::Create { .. }) => {
                    this.move_focus(event.keystroke.modifiers.shift, window, cx);
                    cx.stop_propagation();
                }
                "enter" if matches!(this.mode, Mode::Create { .. }) => {
                    this.post(cx);
                    cx.stop_propagation();
                }
                _ => {}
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
