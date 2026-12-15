//! "Create Channel", "Create Category" and the question before deleting one,
//! as Discord asks them.

use botcord_core::{channel_settings, session};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{Icon, switch::Switch};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use twilight_model::{
    channel::ChannelType,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker},
    },
};

use super::channel_sidebar::channel_icon;
use crate::zoom::px;
use crate::{session::SessionModel, theme::ActiveColors};

struct Admins(Entity<ChannelAdmin>);

impl Global for Admins {}

/// Opens "Create Channel" in `parent`, or "Create Category".
pub fn create(guild: Id<GuildMarker>, parent: Option<Id<ChannelMarker>>, category: bool, window: &mut Window, cx: &mut App) {
    if let Some(admin) = cx.try_global::<Admins>().map(|admin| admin.0.clone()) {
        admin.update(cx, |admin, cx| admin.show_create(guild, parent, category, window, cx));
    }
}

/// Asks before deleting a channel or category.
pub fn delete(channel: Id<ChannelMarker>, window: &mut Window, cx: &mut App) {
    if let Some(admin) = cx.try_global::<Admins>().map(|admin| admin.0.clone()) {
        admin.update(cx, |admin, cx| admin.show_delete(channel, window, cx));
    }
}

enum Mode {
    Closed,
    Create { guild: Id<GuildMarker>, parent: Option<Id<ChannelMarker>>, category: bool },
    Delete { channel: Id<ChannelMarker>, name: String, category: bool },
}

pub struct ChannelAdmin {
    session: Entity<SessionModel>,
    mode: Mode,
    name: Entity<InputState>,
    kind: ChannelType,
    private: bool,
    busy: bool,
    error: Option<SharedString>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

impl ChannelAdmin {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Admins(cx.entity()));
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("new-channel"));
        let subscriptions = vec![cx.subscribe_in(&name, window, |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::PressEnter { .. } => this.confirm(cx),
            InputEvent::Change => cx.notify(),
            _ => {}
        })];
        Self { session, mode: Mode::Closed, name, kind: ChannelType::GuildText, private: false, busy: false, error: None, focus: cx.focus_handle(), _subscriptions: subscriptions }
    }

    fn show_create(&mut self, guild: Id<GuildMarker>, parent: Option<Id<ChannelMarker>>, category: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.mode = Mode::Create { guild, parent, category };
        self.kind = if category { ChannelType::GuildCategory } else { ChannelType::GuildText };
        self.private = false;
        self.busy = false;
        self.error = None;
        let placeholder = if category { "New Category" } else { "new-channel" };
        self.name.update(cx, |name, cx| {
            name.set_placeholder(placeholder, window, cx);
            name.set_value("", window, cx);
            name.focus(window, cx);
        });
        cx.notify();
    }

    fn show_delete(&mut self, channel: Id<ChannelMarker>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(found) = self.session.read(cx).cache().and_then(|cache| cache.channel(channel).map(|channel| (channel.name.clone().unwrap_or_default(), channel.kind))) else { return };
        self.mode = Mode::Delete { channel, name: found.0, category: found.1 == ChannelType::GuildCategory };
        self.busy = false;
        self.error = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.mode = Mode::Closed;
        cx.notify();
    }

    fn confirm(&mut self, cx: &mut Context<Self>) {
        if self.busy {
            return;
        }
        let Some(api) = self.session.read(cx).api() else { return };
        let work = match &self.mode {
            Mode::Closed => return,
            Mode::Create { guild, parent, .. } => {
                let name = self.name.read(cx).value().trim().to_owned();
                if name.is_empty() {
                    return;
                }
                let call = channel_settings::create_channel(&api, *guild, &name, self.kind, *parent, self.private);
                let session = self.session.clone();
                let guild = *guild;
                let opens = self.kind != ChannelType::GuildCategory;
                self.run(session::runtime().spawn(async move { call.await.map(|channel| Some(channel.id)) }), move |cx, made| {
                    // Like Discord, a new channel opens.
                    if let (true, Some(channel)) = (opens, made) {
                        session.update(cx, |session, cx| session.go_to(Some(guild), channel, None, cx));
                    }
                }, cx);
                return;
            }
            Mode::Delete { channel, .. } => channel_settings::delete_channel(&api, *channel),
        };
        self.run(session::runtime().spawn(async move { work.await.map(|()| None) }), |_, _| {}, cx);
    }

    fn run(
        &mut self,
        work: tokio::task::JoinHandle<Result<Option<Id<ChannelMarker>>, session::ApiError>>,
        done: impl FnOnce(&mut App, Option<Id<ChannelMarker>>) + 'static,
        cx: &mut Context<Self>,
    ) {
        self.busy = true;
        self.error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = work.await;
            this.update(cx, |this, cx| {
                this.busy = false;
                match result {
                    Ok(Ok(made)) => {
                        this.mode = Mode::Closed;
                        done(cx, made);
                    }
                    Ok(Err(error)) => this.error = Some(error.to_string().into()),
                    Err(error) => this.error = Some(error.to_string().into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    fn render_create(&self, parent: Option<Id<ChannelMarker>>, category: bool, cx: &mut Context<Self>) -> Div {
        let c = cx.colors();
        let parent_name = parent.and_then(|parent| self.session.read(cx).cache()?.channel(parent)?.name.clone());
        let kinds = (!category).then(|| {
            div()
                .mt_4()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(label("CHANNEL TYPE", cx))
                .children(channel_settings::CREATABLE.iter().enumerate().map(|(ix, (kind, name, about))| {
                    let (kind, picked) = (*kind, *kind == self.kind);
                    div()
                        .id(("create-kind", ix))
                        .px_3()
                        .py(px(10.))
                        .flex()
                        .items_center()
                        .gap_3()
                        .rounded(px(8.))
                        .cursor_pointer()
                        .bg(if picked { c.selected } else { c.sidebar })
                        .hover(|style| style.bg(c.hover))
                        .on_click(cx.listener(move |this, _, _, cx| {
                            this.kind = kind;
                            cx.notify();
                        }))
                        .child(Icon::new(channel_icon(kind)).size(px(22.)).text_color(c.text_muted))
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .child(div().font_weight(FontWeight::MEDIUM).child(*name))
                                .child(div().text_size(px(13.)).text_color(c.text_muted).child(*about)),
                        )
                        .child(
                            div()
                                .size(px(20.))
                                .flex_none()
                                .rounded_full()
                                .border_2()
                                .border_color(if picked { c.text } else { c.text_muted })
                                .flex()
                                .items_center()
                                .justify_center()
                                .when(picked, |this| this.child(div().size(px(10.)).rounded_full().bg(c.text))),
                        )
                }))
        });
        let typed = self.name.read(cx).value().to_string();
        let entity = cx.entity().downgrade();
        div()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(if category { "Create Category" } else { "Create Channel" }))
            .when_some(parent_name, |this, name| this.child(div().mt_1().text_size(px(13.)).text_color(c.text_muted).child(format!("in {name}"))))
            .children(kinds)
            .child(
                div()
                    .mt_4()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(label(if category { "CATEGORY NAME" } else { "CHANNEL NAME" }, cx))
                    .child(Input::new(&self.name).when(!category, |input| input.prefix(Icon::new(channel_icon(self.kind)).size(px(16.)).text_color(c.text_muted)))),
            )
            .when(!category && !typed.trim().is_empty() && channel_settings::clean_name(self.kind, &typed) != typed.trim(), |this| {
                this.child(div().mt_1().text_size(px(12.)).text_color(c.text_muted).child(format!("It will be called {}.", channel_settings::clean_name(self.kind, &typed))))
            })
            .child(
                div()
                    .mt_4()
                    .flex()
                    .items_start()
                    .gap_4()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().flex().items_center().gap_1().font_weight(FontWeight::MEDIUM).child(Icon::new(IconName::Lock).size(px(16.))).child(if category { "Private Category" } else { "Private Channel" }))
                            .child(div().mt_1().text_size(px(13.)).text_color(c.text_muted).child("Only selected members and roles will be able to see it. Add them in its permissions after.")),
                    )
                    .child(div().flex_none().child(Switch::new("create-private").checked(self.private).color(c.success).on_click(move |on, _, cx| {
                        entity.update(cx, |this, cx| {
                            this.private = *on;
                            cx.notify();
                        }).ok();
                    }))),
            )
    }
}

fn label(text: &'static str, cx: &App) -> Div {
    div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(cx.colors().text_muted).child(text)
}

impl Render for ChannelAdmin {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let (body, action, danger) = match &self.mode {
            Mode::Closed => return div().into_any_element(),
            Mode::Create { parent, category, .. } => {
                let ready = !self.name.read(cx).value().trim().is_empty();
                (self.render_create(*parent, *category, cx), (if *category { "Create Category" } else { "Create Channel" }, ready), false)
            }
            Mode::Delete { name, category, .. } => {
                let what = if *category { "Category" } else { "Channel" };
                let body = div()
                    .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(format!("Delete {what}")))
                    .child(
                        div()
                            .mt_3()
                            .text_color(c.text_muted)
                            .line_height(px(20.))
                            .child(if *category {
                                format!("Are you sure you want to delete {name}? Its channels stay, out of any category. This cannot be undone.")
                            } else {
                                format!("Are you sure you want to delete #{name}? This cannot be undone.")
                            }),
                    );
                (body, (if *category { "Delete Category" } else { "Delete Channel" }, true), true)
            }
        };
        let (action, ready) = action;
        let ready = ready && !self.busy;
        let dialog = div()
            .id("channel-admin")
            .w(px(460.))
            .max_w_full()
            .rounded(px(12.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .overflow_hidden()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(div().p_4().child(body))
            .children(self.error.clone().map(|error| div().px_4().pb_3().text_size(px(13.)).text_color(c.danger).child(error)))
            .child(
                div()
                    .p_4()
                    .flex()
                    .justify_end()
                    .gap_2()
                    .bg(c.sidebar)
                    .child(
                        div()
                            .id("admin-cancel")
                            .h(px(38.))
                            .px_4()
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .font_weight(FontWeight::MEDIUM)
                            .hover(|this| this.underline())
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                            .child("Cancel"),
                    )
                    .child(
                        div()
                            .id("admin-confirm")
                            .h(px(38.))
                            .px_4()
                            .flex()
                            .items_center()
                            .rounded(px(8.))
                            .cursor_pointer()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(white())
                            .bg(if danger { c.danger } else { c.accent })
                            .when(!ready, |this| this.opacity(0.5))
                            .when(ready, |this| this.hover(|this| this.opacity(0.85)))
                            .on_click(cx.listener(|this, _, _, cx| this.confirm(cx)))
                            .child(if self.busy { "Working…" } else { action }),
                    ),
            );
        div()
            .id("channel-admin-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| match event.keystroke.key.as_str() {
                "escape" => {
                    this.close(cx);
                    cx.stop_propagation();
                }
                "enter" if matches!(this.mode, Mode::Delete { .. }) => this.confirm(cx),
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
