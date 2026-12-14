//! The bot's own profile, opened from the user panel: its status and
//! activity, the bots saved on this computer to switch between, and its ID.

use std::{
    cell::Cell,
    rc::Rc,
    time::{Duration, Instant},
};

use botcord_core::{
    accounts::SavedAccount,
    presence::{ActivityKind, BotActivity, BotPresence, PresenceStatus},
    session::BotUser,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use super::{LEFT_COLUMN_BOTTOM_SPACE, avatar::Avatar, manage_accounts, member_list::app_tag};
use crate::{
    session::{SessionModel, Status},
    theme::ActiveColors,
};

const WIDTH: f32 = 300.;

/// A part of the profile opened out below its row.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Section {
    Status,
    Activity,
    Accounts,
}

pub struct BotProfile {
    session: Entity<SessionModel>,
    shown: bool,
    open: Option<Section>,
    kind: ActivityKind,
    activity: Entity<InputState>,
    focus: FocusHandle,
    /// When a click outside last closed it, so the click on the panel that
    /// closed it doesn't open it again.
    closed_at: Option<Instant>,
    copied: bool,
    /// Where the open flyout was drawn, so clicks in it don't close the
    /// profile: it sits outside the profile's own box.
    flyout_bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    _subscriptions: Vec<Subscription>,
}

/// The color of a status's dot. Invisible is a gray ring, as in Discord.
pub fn status_dot_color(status: PresenceStatus) -> Hsla {
    match status {
        PresenceStatus::Online => rgb(0x43a25a).into(),
        PresenceStatus::Idle => rgb(0xf0b232).into(),
        PresenceStatus::DoNotDisturb => rgb(0xf23f43).into(),
        PresenceStatus::Invisible => rgb(0x80848e).into(),
    }
}

/// A status dot of `size`, drawn in a ring of `ring`.
pub fn status_dot(status: PresenceStatus, size: Pixels, ring: Hsla) -> Div {
    let color = status_dot_color(status);
    let inner = size * 0.625;
    let dot = div().size(inner).rounded_full().bg(color).flex().items_center().justify_center();
    let dot = match status {
        PresenceStatus::Invisible => dot.child(div().size(inner * 0.4).rounded_full().bg(ring)),
        PresenceStatus::DoNotDisturb => dot.child(div().w(inner * 0.6).h(inner * 0.2).rounded_full().bg(ring)),
        PresenceStatus::Idle => dot.relative().overflow_hidden().child(div().absolute().top(-inner * 0.1).left(-inner * 0.1).size(inner * 0.6).rounded_full().bg(ring)),
        PresenceStatus::Online => dot,
    };
    div().size(size).rounded_full().bg(ring).flex().items_center().justify_center().child(dot)
}

impl BotProfile {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let activity = cx.new(|cx| InputState::new(window, cx).placeholder("What's the bot up to?"));
        let subscriptions = vec![
            cx.subscribe_in(&activity, window, |this, _, event: &InputEvent, _, cx| {
                if let InputEvent::PressEnter { .. } = event {
                    this.save_activity(cx);
                }
            }),
            // Logging out or switching bots closes it.
            cx.observe(&session, |this, session, cx| {
                if this.shown && !matches!(session.read(cx).status, Status::Ready(_)) {
                    this.shown = false;
                    cx.notify();
                }
            }),
        ];
        Self {
            session,
            shown: false,
            open: None,
            kind: ActivityKind::default(),
            activity,
            focus: cx.focus_handle(),
            closed_at: None,
            copied: false,
            flyout_bounds: Rc::default(),
            _subscriptions: subscriptions,
        }
    }

    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.shown {
            self.close(cx);
            return;
        }
        // This click is the one that just closed it.
        if self.closed_at.is_some_and(|at| at.elapsed() < Duration::from_millis(250)) {
            return;
        }
        self.shown = true;
        self.open = None;
        self.copied = false;
        let presence = self.session.read(cx).presence.clone();
        self.kind = presence.activity.as_ref().map_or_else(ActivityKind::default, |activity| activity.kind);
        let text = presence.activity.map(|activity| activity.text).unwrap_or_default();
        self.activity.update(cx, |input, cx| input.set_value(text, window, cx));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.shown {
            self.shown = false;
            self.closed_at = Some(Instant::now());
            cx.notify();
        }
    }

    /// Opens a section's flyout beside the profile, or with `None` closes it.
    fn show_section(&mut self, section: Option<Section>, cx: &mut Context<Self>) {
        if self.open != section {
            self.open = section;
            self.flyout_bounds.set(None);
            cx.notify();
        }
    }

    fn set_status(&mut self, status: PresenceStatus, cx: &mut Context<Self>) {
        let presence = BotPresence { status, ..self.session.read(cx).presence.clone() };
        self.session.update(cx, |session, cx| session.set_presence(presence, cx));
        self.open = None;
        cx.notify();
    }

    fn save_activity(&mut self, cx: &mut Context<Self>) {
        let text = self.activity.read(cx).value().trim().to_owned();
        let activity = (!text.is_empty()).then_some(BotActivity { kind: self.kind, text });
        let presence = BotPresence { activity, ..self.session.read(cx).presence.clone() };
        self.session.update(cx, |session, cx| session.set_presence(presence, cx));
        self.open = None;
        cx.notify();
    }

    fn clear_activity(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.activity.update(cx, |input, cx| input.set_value("", window, cx));
        let presence = BotPresence { activity: None, ..self.session.read(cx).presence.clone() };
        self.session.update(cx, |session, cx| session.set_presence(presence, cx));
        cx.notify();
    }
}

fn account_user(account: &SavedAccount) -> BotUser {
    BotUser { id: account.id, name: account.name.clone(), username: account.name.clone(), avatar: account.avatar.clone(), verified: account.verified }
}

impl Render for BotProfile {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.shown {
            return div().into_any_element();
        }
        let model = self.session.read(cx);
        let Status::Ready(user) = &model.status else { return div().into_any_element() };
        let c = cx.colors();
        let user = user.clone();
        let presence = model.presence.clone();
        let mut accounts = model.accounts.clone();
        // The bot in use is always listed, even if saving it failed.
        if !accounts.iter().any(|account| account.id == user.id) {
            accounts.insert(0, SavedAccount { id: user.id, name: user.name.clone(), avatar: user.avatar.clone(), verified: user.verified, presence: presence.clone() });
        }

        let row = |id: &'static str, icon: AnyElement, label: SharedString, open: Option<bool>| {
            let lit = open == Some(true);
            div()
                .id(id)
                .h(px(36.))
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(6.))
                .cursor_pointer()
                .font_weight(FontWeight::MEDIUM)
                .when(lit, |this| this.bg(c.hover))
                .hover(|style| style.bg(c.hover))
                .child(div().w(px(20.)).flex_none().flex().justify_center().child(icon))
                .child(div().flex_1().min_w_0().truncate().child(label))
                .when(open.is_some(), |this| this.child(Icon::new(IconName::ChevronRight).size(px(16.)).text_color(c.text_muted)))
        };
        // A box beside a row, opened by hovering it as in Discord.
        let bounds = self.flyout_bounds.clone();
        let flyout = move |width: Pixels, content: AnyElement| {
            let bounds = bounds.clone();
            div().absolute().top(px(-8.)).left_full().pl(px(14.)).child(
                div()
                    .relative()
                    .w(width)
                    .p(px(6.))
                    .rounded(px(8.))
                    .bg(c.card)
                    .border_1()
                    .border_color(c.border)
                    .shadow_lg()
                    .occlude()
                    .cursor_default()
                    .font_weight(FontWeight::NORMAL)
                    .child(canvas(move |area, _, _| bounds.set(Some(area)), |_, _, _, _| {}).absolute().inset_0())
                    .child(content),
            )
        };
        let hover_opens = |section: Option<Section>| {
            cx.listener(move |this: &mut Self, hovered: &bool, _, cx| {
                if *hovered {
                    this.show_section(section, cx);
                }
            })
        };

        // Status: the current one; hovering shows all four beside it.
        let status_open = self.open == Some(Section::Status);
        let statuses = status_open.then(|| {
            let list = div().flex().flex_col().children(PresenceStatus::ALL.into_iter().enumerate().map(|(ix, status)| {
                let current = status == presence.status;
                div()
                    .id(("bot-status-choice", ix))
                    .px_2()
                    .py(px(6.))
                    .flex()
                    .items_start()
                    .gap_2()
                    .rounded(px(6.))
                    .cursor_pointer()
                    .hover(|style| style.bg(c.hover))
                    .child(div().pt(px(3.)).child(status_dot(status, px(12.), c.card)))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).child(status.label()))
                            .children(status.hint().map(|hint| div().text_size(px(12.)).text_color(c.text_muted).child(hint))),
                    )
                    .when(current, |this| this.child(Icon::new(IconName::Check).size(px(16.)).text_color(c.accent)))
                    .on_click(cx.listener(move |this, _, _, cx| this.set_status(status, cx)))
            }));
            flyout(px(250.), list.into_any_element())
        });
        let status_row = row("bot-status", status_dot(presence.status, px(14.), c.card).into_any_element(), presence.status.label().into(), Some(status_open))
            .relative()
            .on_hover(hover_opens(Some(Section::Status)))
            .on_click(cx.listener(|this, _, _, cx| this.show_section(Some(Section::Status), cx)))
            .children(statuses);

        // Activity: what it's doing, as the bot's custom status or a game.
        let activity_open = self.open == Some(Section::Activity);
        let activity_label: SharedString = presence.activity.as_ref().map_or_else(|| "Set an Activity".into(), |activity| activity.describe().into());
        let editor = activity_open.then(|| {
            let chip = |ix: usize, kind: ActivityKind, picked: bool| {
                div()
                    .id(("activity-kind", ix))
                    .h(px(26.))
                    .px_2()
                    .flex()
                    .items_center()
                    .rounded(px(6.))
                    .border_1()
                    .cursor_pointer()
                    .text_size(px(12.))
                    .font_weight(FontWeight::MEDIUM)
                    .when(picked, |this| this.bg(c.accent.opacity(0.18)).border_color(c.accent))
                    .when(!picked, |this| this.border_color(c.border).hover(|style| style.bg(c.hover)))
                    .child(kind.label())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        this.kind = kind;
                        cx.notify();
                    }))
            };
            let button = |id: &'static str, label: &'static str| {
                div().id(id).h(px(30.)).px_3().flex().items_center().rounded(px(6.)).cursor_pointer().text_size(px(13.)).font_weight(FontWeight::MEDIUM).child(label)
            };
            let content = div()
                .p_1()
                .flex()
                .flex_col()
                .gap_2()
                .child(div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child("ACTIVITY"))
                .child(div().flex().flex_wrap().gap_1().children(ActivityKind::ALL.into_iter().enumerate().map(|(ix, kind)| chip(ix, kind, kind == self.kind))))
                .child(Input::new(&self.activity).cleanable(true))
                .child(
                    div()
                        .flex()
                        .justify_end()
                        .gap_1()
                        .when(presence.activity.is_some(), |this| {
                            this.child(button("activity-clear", "Clear").hover(|style| style.underline()).on_click(cx.listener(|this, _, window, cx| this.clear_activity(window, cx))))
                        })
                        .child(
                            button("activity-save", "Save")
                                .bg(c.accent)
                                .text_color(white())
                                .hover(|style| style.opacity(0.85))
                                .on_click(cx.listener(|this, _, _, cx| this.save_activity(cx))),
                        ),
                );
            flyout(px(290.), content.into_any_element())
        });
        let activity_row = row("bot-activity", Icon::new(IconName::FaceSlightlySmiling).size(px(16.)).text_color(c.text_muted).into_any_element(), activity_label, Some(activity_open))
            .relative()
            .on_hover(hover_opens(Some(Section::Activity)))
            .on_click(cx.listener(|this, _, window, cx| {
                this.show_section(Some(Section::Activity), cx);
                this.activity.update(cx, |input, cx| input.focus(window, cx));
            }))
            .children(editor);

        // Accounts: every bot saved here, and adding another.
        let accounts_open = self.open == Some(Section::Accounts);
        let account_list = accounts_open.then(|| {
            let current = user.id;
            let list = div()
                .flex()
                .flex_col()
                .children(accounts.iter().enumerate().map(|(ix, account)| {
                    let id = account.id;
                    let is_current = id == current;
                    let shown = account_user(account);
                    div()
                        .id(("bot-account", ix))
                        .px_2()
                        .py(px(6.))
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|style| style.bg(c.hover))
                        .child(Avatar::new(shown.avatar_url(64), account.name.clone(), id).size(px(24.)))
                        .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(account.name.clone()))
                        .when(is_current, |this| {
                            this.child(div().size(px(18.)).rounded_full().bg(c.accent).flex().items_center().justify_center().child(Icon::new(IconName::Check).size(px(12.)).text_color(white())))
                        })
                        .when(!is_current, |this| {
                            this.on_click(cx.listener(move |this, _, _, cx| {
                                this.close(cx);
                                this.session.update(cx, |session, cx| session.switch_account(id, cx));
                            }))
                        })
                }))
                .child(div().mx_2().my_1().h(px(1.)).bg(c.border))
                .child(
                    div()
                        .id("bot-manage-accounts")
                        .px_2()
                        .py(px(6.))
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .hover(|style| style.bg(c.hover))
                        .child(div().size(px(24.)).flex().items_center().justify_center().child(Icon::new(IconName::Settings).size(px(16.)).text_color(c.text_muted)))
                        .child(div().font_weight(FontWeight::MEDIUM).child("Manage Accounts"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close(cx);
                            manage_accounts::open(window, cx);
                        })),
                );
            flyout(px(250.), list.into_any_element())
        });
        let accounts_row = row("bot-accounts", Icon::new(IconName::CircleUser).size(px(16.)).text_color(c.text_muted).into_any_element(), "Switch Accounts".into(), Some(accounts_open))
            .relative()
            .on_hover(hover_opens(Some(Section::Accounts)))
            .on_click(cx.listener(|this, _, _, cx| this.show_section(Some(Section::Accounts), cx)))
            .children(account_list);

        let id_text = user.id.to_string();
        let copy_row = row(
            "bot-copy-id",
            Icon::new(if self.copied { IconName::Check } else { IconName::IdCard }).size(px(16.)).text_color(c.text_muted).into_any_element(),
            if self.copied { "Copied!".into() } else { "Copy Bot ID".into() },
            None,
        )
        .on_hover(hover_opens(None))
        .on_click(cx.listener(move |this, _, _, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(id_text.clone()));
            this.copied = true;
            cx.notify();
        }));

        let header = div()
            .relative()
            // Rounded itself, as the popout can't clip: its flyouts stick out.
            .child(div().h(px(64.)).rounded_tl(px(9.)).rounded_tr(px(9.)).bg(c.accent.opacity(0.55)))
            .child(
                div()
                    .absolute()
                    .left(px(12.))
                    .top(px(22.))
                    .size(px(88.))
                    .rounded_full()
                    .bg(c.card)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Avatar::new(user.avatar_url(160), user.name.clone(), user.id).size(px(80.)))
                    .child(div().absolute().right(px(2.)).bottom(px(2.)).child(status_dot(presence.status, px(26.), c.card))),
            )
            .child(div().h(px(52.)));
        let names = div()
            .px_4()
            .pb_3()
            .child(div().flex().items_center().gap_1().child(div().text_size(px(20.)).font_weight(FontWeight::BOLD).truncate().child(user.name.clone())).child(app_tag(user.verified, "bot-profile-app-tag")))
            .child(div().text_size(px(13.)).text_color(c.text_muted).child(user.username.clone()));
        let card = div()
            .mx_3()
            .mb_3()
            .p_1()
            .rounded(px(8.))
            .bg(c.sidebar)
            .border_1()
            .border_color(c.border)
            .flex()
            .flex_col()
            .child(status_row)
            .child(activity_row)
            .child(div().mx_2().my_1().h(px(1.)).bg(c.border))
            .child(accounts_row)
            .child(div().mx_2().my_1().h(px(1.)).bg(c.border))
            .child(copy_row);

        let popout = div()
            .id("bot-profile")
            .w(px(WIDTH))
            .rounded(px(10.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .text_size(px(14.))
            .track_focus(&self.focus)
            .occlude()
            .on_mouse_down_out(cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if !this.flyout_bounds.get().is_some_and(|bounds| bounds.contains(&event.position)) {
                    this.close(cx);
                }
            }))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                    cx.stop_propagation();
                }
            }))
            .child(header)
            .child(names)
            .child(card);
        let at = point(px(8.), window.viewport_size().height - px(LEFT_COLUMN_BOTTOM_SPACE));
        deferred(anchored().anchor(Anchor::BottomLeft).position(at).snap_to_window_with_margin(px(8.)).child(popout)).with_priority(5).into_any_element()
    }
}
