//! "Manage Accounts": the bots saved on this computer, to remove any of
//! them or add another.

use botcord_core::session::BotUser;
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use super::{add_account, avatar::Avatar, member_list::app_tag};
use crate::{
    session::{SessionModel, Status},
    theme::ActiveColors,
};

struct ManageAccounts(Entity<ManageAccountsModal>);

impl Global for ManageAccounts {}

/// Opens the box. Anything in the app can.
pub fn open(window: &mut Window, cx: &mut App) {
    if let Some(modal) = cx.try_global::<ManageAccounts>().map(|modal| modal.0.clone()) {
        modal.update(cx, |modal, cx| modal.show(window, cx));
    }
}

pub struct ManageAccountsModal {
    session: Entity<SessionModel>,
    shown: bool,
    /// The bot whose Remove was clicked once, asking to be sure.
    confirming: Option<u64>,
    focus: FocusHandle,
}

impl ManageAccountsModal {
    pub fn new(session: Entity<SessionModel>, cx: &mut Context<Self>) -> Self {
        cx.set_global(ManageAccounts(cx.entity()));
        Self { session, shown: false, confirming: None, focus: cx.focus_handle() }
    }

    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.shown = true;
        self.confirming = None;
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.shown = false;
        cx.notify();
    }

    fn remove(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.confirming != Some(id) {
            self.confirming = Some(id);
            cx.notify();
            return;
        }
        self.confirming = None;
        let current = self.session.read(cx).viewer().is_some_and(|viewer| viewer.get() == id);
        self.session.update(cx, |session, cx| session.remove_account(id, cx));
        // Logging out of the bot in use leaves this screen behind.
        if current {
            self.shown = false;
        }
        cx.notify();
    }
}

impl Render for ManageAccountsModal {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.shown {
            return div().into_any_element();
        }
        let c = cx.colors();
        let model = self.session.read(cx);
        let current = match &model.status {
            Status::Ready(user) => Some(user.clone()),
            _ => None,
        };
        let mut accounts: Vec<BotUser> = model
            .accounts
            .iter()
            .map(|account| BotUser { id: account.id, name: account.name.clone(), username: account.name.clone(), avatar: account.avatar.clone(), verified: account.verified })
            .collect();
        // The bot in use is always listed, even if saving it failed.
        if let Some(user) = &current
            && !accounts.iter().any(|account| account.id == user.id)
        {
            accounts.insert(0, user.clone());
        }
        let current = current.map(|user| user.id);

        let rows = accounts.into_iter().enumerate().map(|(ix, account)| {
            let id = account.id;
            let is_current = current == Some(id);
            let confirming = self.confirming == Some(id);
            let label = match (confirming, is_current) {
                (true, true) => "Log Out?",
                (true, false) => "Remove?",
                (false, true) => "Log Out",
                (false, false) => "Remove",
            };
            div()
                .px_3()
                .py_2()
                .flex()
                .items_center()
                .gap_3()
                .rounded(px(8.))
                .bg(c.sidebar)
                .child(Avatar::new(account.avatar_url(64), account.name.clone(), id).size(px(40.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().flex().items_center().gap_1().child(div().truncate().font_weight(FontWeight::SEMIBOLD).child(account.name.clone())).child(app_tag(account.verified, ("manage-app-tag", account.id))))
                        .child(div().text_size(px(12.)).text_color(if is_current { c.success } else { c.text_muted }).child(if is_current { "Active account" } else { "Saved" })),
                )
                .child(
                    div()
                        .id(("remove-account", ix))
                        .h(px(32.))
                        .px_3()
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .cursor_pointer()
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .when(confirming, |this| this.bg(c.danger).text_color(white()).hover(|style| style.opacity(0.85)))
                        .when(!confirming, |this| this.border_1().border_color(c.border).text_color(c.danger).hover(|style| style.bg(c.hover)))
                        .child(label)
                        .on_click(cx.listener(move |this, _, _, cx| this.remove(id, cx))),
                )
        });

        let dialog = div()
            .id("manage-accounts-dialog")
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
                    .child(
                        div()
                            .flex()
                            .items_start()
                            .child(div().flex_1().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Manage Accounts"))
                            .child(
                                div()
                                    .id("manage-accounts-close")
                                    .cursor_pointer()
                                    .text_color(c.text_muted)
                                    .hover(|style| style.text_color(c.text))
                                    .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                                    .child(Icon::new(IconName::X).size(px(20.))),
                            ),
                    )
                    .child(div().mt_1().text_size(px(13.)).text_color(c.text_muted).child("Bots saved on this computer. Removing one deletes its saved token."))
                    .child(div().id("manage-accounts-list").mt_4().max_h(px(360.)).overflow_y_scroll().flex().flex_col().gap_2().children(rows)),
            )
            .child(
                div().p_4().flex().justify_end().bg(c.sidebar).child(
                    div()
                        .id("manage-accounts-add")
                        .h(px(38.))
                        .px_4()
                        .flex()
                        .items_center()
                        .gap_2()
                        .rounded(px(8.))
                        .cursor_pointer()
                        .bg(c.accent)
                        .text_color(white())
                        .font_weight(FontWeight::MEDIUM)
                        .hover(|style| style.opacity(0.85))
                        .child(Icon::new(IconName::Plus).size(px(16.)))
                        .child("Add an Account")
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.close(cx);
                            add_account::open(window, cx);
                        })),
                ),
            );

        div()
            .id("manage-accounts-backdrop")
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
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            .bg(hsla(0., 0., 0., 0.62))
            .flex()
            .items_center()
            .justify_center()
            .child(dialog)
            .into_any_element()
    }
}
