//! The quick switcher: Ctrl+K, type a bit of a name, Enter to go there.

use botcord_core::switcher::{self, Hit, HitKind};
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::component::input::{Input, InputEvent, InputState, MoveDown, MoveUp};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::avatar::Avatar;
use crate::zoom::px;
use crate::{session::SessionModel, theme::ActiveColors};

/// How many rows it lists.
const SHOWN: usize = 40;

pub struct QuickSwitcher {
    session: Entity<SessionModel>,
    search: Entity<InputState>,
    open: bool,
    hits: Vec<Hit>,
    /// The row Enter goes to.
    cursor: usize,
    scroll: ScrollHandle,
    _subscriptions: Vec<Subscription>,
}

/// Ctrl+K, as in Discord.
pub fn is_shortcut(keystroke: &Keystroke) -> bool {
    let m = &keystroke.modifiers;
    keystroke.key == "k" && (m.control || m.platform) && !m.shift && !m.alt
}

impl QuickSwitcher {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Where would you like to go?"));
        let subscriptions = vec![cx.subscribe_in(&search, window, |this, _, event: &InputEvent, _, cx| match event {
            InputEvent::Change => this.find(cx),
            InputEvent::PressEnter { .. } => this.go(this.cursor, cx),
            _ => {}
        })];
        Self { session, search, open: false, hits: Vec::new(), cursor: 0, scroll: ScrollHandle::new(), _subscriptions: subscriptions }
    }

    /// Opens it, or closes it if it's open, like pressing Ctrl+K again does
    /// in Discord.
    pub fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.open {
            self.close(cx);
            return;
        }
        if self.session.read(cx).cache().is_none() {
            return;
        }
        self.open = true;
        self.search.update(cx, |search, cx| {
            search.set_value("", window, cx);
            search.focus(window, cx);
        });
        self.find(cx);
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }

    fn find(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().to_string();
        let model = self.session.read(cx);
        let (Some(cache), Some(viewer)) = (model.cache(), model.viewer()) else { return };
        // The channel open now is where you already are.
        let here = if model.home { None } else { model.selected_channel() };
        let recent: Vec<_> = model.recent.iter().copied().filter(|id| Some(*id) != here).collect();
        self.hits = switcher::search(cache, &model.guild_order, model.dms.list(), viewer, &query, &recent, SHOWN);
        self.cursor = 0;
        self.scroll.scroll_to_item(0);
        cx.notify();
    }

    fn move_cursor(&mut self, by: isize, cx: &mut Context<Self>) {
        if !self.hits.is_empty() {
            self.cursor = (self.cursor as isize + by).rem_euclid(self.hits.len() as isize) as usize;
            // The heading over recent channels is the list's first child.
            let heading = usize::from(self.search.read(cx).value().trim().is_empty());
            self.scroll.scroll_to_item(self.cursor + heading);
            cx.notify();
        }
    }

    fn go(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(hit) = self.hits.get(ix).cloned() else { return };
        self.open = false;
        self.session.update(cx, |session, cx| match (hit.guild, hit.channel) {
            (Some(guild), None) => session.select_guild(guild, cx),
            (guild, Some(channel)) => session.go_to(guild, channel, None, cx),
            (None, None) => {}
        });
        cx.notify();
    }
}

fn icon(kind: HitKind) -> IconName {
    match kind {
        HitKind::Text => IconName::Hash,
        HitKind::Announcement => IconName::Megaphone,
        HitKind::Forum => IconName::MessagesSquare,
        HitKind::Thread => IconName::MessageSquareText,
        HitKind::Voice => IconName::Volume2,
        HitKind::Stage => IconName::RadioTower,
        HitKind::Dm | HitKind::Server => IconName::Users,
    }
}

impl Render for QuickSwitcher {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let c = cx.colors();
        let typed = !self.search.read(cx).value().trim().is_empty();
        let rows = self.hits.iter().enumerate().map(|(ix, hit)| {
            let picture = match (hit.kind, &hit.picture) {
                (HitKind::Dm, Some(url)) => Avatar::new(url.clone(), hit.name.clone(), hit.user.unwrap_or(1)).size(px(20.)).into_any_element(),
                (HitKind::Server, Some(url)) => img(SharedString::from(url.clone())).size(px(20.)).rounded(px(6.)).flex_none().into_any_element(),
                (HitKind::Server, None) => div()
                    .size(px(20.))
                    .flex_none()
                    .rounded(px(6.))
                    .bg(c.sidebar)
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(8.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .child(botcord_core::guilds::initials(&hit.name))
                    .into_any_element(),
                _ => Icon::new(icon(hit.kind)).size(px(18.)).text_color(c.text_muted).into_any_element(),
            };
            let here = ix == self.cursor;
            div()
                .id(("switch-hit", ix))
                .h(px(36.))
                .flex_none()
                .px_2()
                .flex()
                .items_center()
                .gap_2()
                .rounded(px(6.))
                .cursor_pointer()
                .when(here, |row| row.bg(c.hover))
                .hover(|style| style.bg(c.hover))
                .on_click(cx.listener(move |this, _, _, cx| this.go(ix, cx)))
                .child(div().w(px(20.)).flex_none().flex().justify_center().child(picture))
                .child(div().min_w_0().truncate().font_weight(FontWeight::MEDIUM).text_color(if here { c.text } else { c.text_muted }).child(hit.name.clone()))
                .when_some(hit.detail.clone(), |row, detail| {
                    row.child(div().ml_auto().pl_3().flex_none().max_w(px(220.)).truncate().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text_muted).child(detail.to_uppercase()))
                })
        });
        let heading = (!typed && !self.hits.is_empty()).then(|| {
            div().px_2().pb_1().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text_muted).child("PREVIOUS CHANNELS")
        });
        let empty = self.hits.is_empty().then(|| {
            div().px_2().py_6().text_center().text_color(c.text_muted).child(if typed { "Can't find anything by that name." } else { "Nothing opened yet." })
        });
        let dialog = div()
            .id("switch-dialog")
            .w(px(570.))
            .max_w_full()
            .p_4()
            .rounded(px(12.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .capture_action(cx.listener(|this, _: &MoveDown, _, cx| {
                this.move_cursor(1, cx);
                cx.stop_propagation();
            }))
            .capture_action(cx.listener(|this, _: &MoveUp, _, cx| {
                this.move_cursor(-1, cx);
                cx.stop_propagation();
            }))
            .child(Input::new(&self.search).large())
            .child(
                div()
                    .id("switch-hits")
                    .mt_3()
                    .max_h(px(320.))
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .flex()
                    .flex_col()
                    .children(heading)
                    .children(rows)
                    .children(empty),
            )
            .child(
                div()
                    .mt_3()
                    .text_size(px(12.))
                    .text_color(c.text_muted)
                    .child("PROTIP: Start with # for text channels, ! for voice channels, @ for DMs or * for servers."),
            );
        div()
            .id("switch-backdrop")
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
