//! "Start a DM": find someone who shares a server with the bot, or paste a
//! user ID, and open a DM with them.

use botcord_core::members::{self, Person};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::id::{Id, marker::UserMarker};

use super::{avatar::Avatar, member_list::app_tag};
use crate::{session::SessionModel, theme::ActiveColors};

/// How many people the list shows at once.
const SHOWN: usize = 8;

struct NewDms(Entity<NewDmModal>);

impl Global for NewDms {}

/// Opens the box. Anything in the app can.
pub fn open(window: &mut Window, cx: &mut App) {
    if let Some(modal) = cx.try_global::<NewDms>().map(|modal| modal.0.clone()) {
        modal.update(cx, |modal, cx| modal.show(window, cx));
    }
}

pub struct NewDmModal {
    session: Entity<SessionModel>,
    search: Entity<InputState>,
    shown: bool,
    people: Vec<Person>,
    selected: usize,
    opening: bool,
    error: Option<SharedString>,
    _subscriptions: Vec<Subscription>,
}

impl NewDmModal {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(NewDms(cx.entity()));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search people or paste a user ID"));
        let subscriptions = vec![cx.subscribe_in(&search, window, |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::Change => this.find(cx),
            InputEvent::PressEnter { .. } => this.start(cx),
            _ => {}
        })];
        Self { session, search, shown: false, people: Vec::new(), selected: 0, opening: false, error: None, _subscriptions: subscriptions }
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = true;
        self.opening = false;
        self.error = None;
        self.search.update(cx, |search, cx| {
            search.set_value("", window, cx);
            search.focus(window, cx);
        });
        self.find(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.shown = false;
        cx.notify();
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_owned();
        let model = self.session.read(cx);
        let (Some(cache), Some(viewer)) = (model.cache(), model.viewer()) else { return };
        let mut people = members::find_people(cache, &model.guild_order, &query, viewer, SHOWN);
        // A pasted ID reaches anyone, server or not, as long as they allow DMs.
        if let Some(id) = user_id(&query)
            && !people.iter().any(|person| person.id == id)
        {
            let known = cache.user(id).map(|user| (user.global_name.clone().unwrap_or_else(|| user.name.clone()), members::username(&user.name, user.discriminator), user.avatar, user.bot, members::verified_bot(&user)));
            let (name, username, avatar, bot, verified) = known.unwrap_or_else(|| (format!("User {id}"), id.to_string(), None, false, false));
            let avatar_url = botcord_core::messages::avatar_url(id, avatar, 64);
            people.insert(0, Person { id, name, username, avatar_url, bot, verified, servers: Vec::new() });
        }
        self.people = people;
        self.selected = 0;
        self.error = None;
        cx.notify();
    }

    fn move_selection(&mut self, by: isize, cx: &mut Context<Self>) {
        if self.people.is_empty() {
            return;
        }
        self.selected = (self.selected as isize + by).rem_euclid(self.people.len() as isize) as usize;
        cx.notify();
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let Some(person) = self.people.get(self.selected) else { return };
        if self.opening {
            return;
        }
        self.opening = true;
        self.error = None;
        cx.notify();
        let task = self.session.update(cx, |session, cx| session.start_dm(person.id, cx));
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.opening = false;
                match result {
                    Ok(()) => this.shown = false,
                    Err(error) => this.error = Some(format!("Couldn't open a DM: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }
}

/// A user ID, if that's what was pasted.
fn user_id(text: &str) -> Option<Id<UserMarker>> {
    let text = text.trim().trim_start_matches("<@").trim_end_matches('>');
    if !(15..=21).contains(&text.len()) || !text.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    text.parse().ok().and_then(Id::new_checked)
}

impl Render for NewDmModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.shown {
            return div().into_any_element();
        }
        let c = cx.colors();
        let rows = self.people.iter().enumerate().map(|(ix, person)| {
            let picked = ix == self.selected;
            let detail = match person.servers.as_slice() {
                [] => person.username.clone(),
                servers => format!("{} · {}", person.username, servers.join(", ")),
            };
            div()
                .id(("new-dm-person", ix))
                .flex()
                .items_center()
                .gap_3()
                .px(px(10.))
                .py_2()
                .rounded(px(8.))
                .cursor_pointer()
                .when(picked, |row| row.bg(c.selected))
                .when(!picked, |row| row.hover(|style| style.bg(c.hover)))
                .on_click(cx.listener(move |this, event: &ClickEvent, _, cx| {
                    this.selected = ix;
                    if event.click_count() > 1 {
                        this.start(cx);
                    }
                    cx.notify();
                }))
                .child(Avatar::new(person.avatar_url.clone(), person.name.clone(), person.id.get()).size(px(32.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().flex().items_center().gap_1().child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(person.name.clone())).when(person.bot, |this| this.child(app_tag(person.verified, ("new-dm-app-tag", person.id.get())))))
                        .child(div().truncate().text_size(px(12.)).text_color(c.text_muted).child(detail)),
                )
                .child(
                    div()
                        .size(px(20.))
                        .flex_none()
                        .rounded_full()
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(picked, |this| this.bg(c.accent).child(Icon::new(IconName::Check).size(px(12.)).text_color(white())))
                        .when(!picked, |this| this.border_2().border_color(c.text_muted.opacity(0.5))),
                )
        });
        let empty = self.people.is_empty().then(|| {
            div().px_2().py_4().text_color(c.text_muted).text_size(px(13.)).child("Nobody in the bot's servers goes by that. A user ID works for anyone.")
        });
        let button = |id: &'static str, label: &'static str| {
            div().id(id).h(px(38.)).px_4().flex().items_center().rounded(px(8.)).cursor_pointer().font_weight(FontWeight::MEDIUM).child(label)
        };
        let can_open = !self.people.is_empty() && !self.opening;
        let dialog = div()
            .id("new-dm-dialog")
            .w(px(440.))
            .max_w_full()
            .rounded(px(12.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(
                div()
                    .p_4()
                    .pb_2()
                    .flex()
                    .items_start()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Start a DM"))
                            .child(div().mt_1().text_size(px(13.)).text_color(c.text_muted).child("Pick someone who shares a server with the bot, or paste a user ID.")),
                    )
                    .child(
                        div()
                            .id("new-dm-close")
                            .flex_none()
                            .ml_3()
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(|style| style.text_color(c.text))
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                            .child(Icon::new(IconName::X).size(px(20.))),
                    ),
            )
            .child(
                div()
                    .px_4()
                    .py_2()
                    .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                        this.move_selection(1, cx);
                        cx.stop_propagation();
                    }))
                    .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                        this.move_selection(-1, cx);
                        cx.stop_propagation();
                    }))
                    .child(Input::new(&self.search).cleanable(true).prefix(Icon::new(IconName::Search).size(px(16.)).text_color(c.text_muted))),
            )
            .child(div().px_3().pb_2().h(px(330.)).flex().flex_col().gap(px(2.)).children(rows).children(empty))
            .children(self.error.clone().map(|error| div().px_4().pb_2().text_size(px(13.)).text_color(c.danger).child(error)))
            .child(
                div()
                    .p_4()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .bg(c.sidebar)
                    .child(button("new-dm-cancel", "Cancel").hover(|this| this.underline()).on_click(cx.listener(|this, _, _, cx| this.close(cx))))
                    .child(
                        button("new-dm-open", if self.opening { "Opening…" } else { "Open DM" })
                            .bg(c.accent)
                            .text_color(white())
                            .when(!can_open, |this| this.opacity(0.5))
                            .when(can_open, |this| this.hover(|this| this.opacity(0.85)))
                            .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
                    ),
            );

        div()
            .id("new-dm-backdrop")
            .absolute()
            .inset_0()
            .occlude()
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

#[cfg(test)]
mod tests {
    use super::user_id;

    #[test]
    fn reads_pasted_ids() {
        assert_eq!(user_id(" 410781931727486976 ").map(|id| id.get()), Some(410781931727486976));
        assert_eq!(user_id("<@410781931727486976>").map(|id| id.get()), Some(410781931727486976));
        assert_eq!(user_id("kerem"), None);
        assert_eq!(user_id("12345"), None);
    }
}
