use botcord_core::guilds;
use gpui_kit::component::tooltip::Tooltip;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::LEFT_COLUMN_BOTTOM_SPACE;
use crate::{assets::APP_ICON, session::SessionModel, theme::ActiveColors};

/// The column of server icons on the far left.
#[derive(IntoElement)]
pub struct ServerRail {
    pub session: Entity<SessionModel>,
}

impl RenderOnce for ServerRail {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();
        let model = self.session.read(cx);
        let selected = model.selected_guild;
        let servers = model
            .cache()
            .map(|cache| {
                model
                    .guild_order
                    .iter()
                    .filter_map(|id| guilds::guild(cache, *id))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        div()
            .id("server-rail")
            .w(px(72.))
            .h_full()
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .pt(px(6.))
            .pb(LEFT_COLUMN_BOTTOM_SPACE)
            .overflow_y_scroll()
            .child(
                div()
                    .id("home")
                    .size(px(48.))
                    .flex_none()
                    .rounded(px(24.))
                    .bg(c.card)
                    .hover(|style| style.rounded(px(16.)))
                    .cursor_pointer()
                    .flex()
                    .items_center()
                    .justify_center()
                    .tooltip(|window, cx| Tooltip::new("Direct Messages").build(window, cx))
                    .child(img(APP_ICON).size(px(32.))),
            )
            .child(div().w(px(32.)).h(px(2.)).flex_none().rounded(px(1.)).bg(c.border))
            .children(servers.into_iter().map(|server| {
                let is_selected = selected == Some(server.id);
                let session = self.session.clone();
                let id = server.id;
                let name: SharedString = server.name.clone().into();
                let group = SharedString::from(format!("server-{id}"));

                div()
                    .relative()
                    .w(px(72.))
                    .flex_none()
                    .flex()
                    .justify_center()
                    .group(group.clone())
                    .child(
                        div()
                            .absolute()
                            .left_0()
                            .top(px(if is_selected { 4. } else { 20. }))
                            .w(px(4.))
                            .h(px(if is_selected { 40. } else { 8. }))
                            .rounded_r(px(4.))
                            .bg(c.text)
                            .when(!is_selected, |pill| {
                                pill.invisible().group_hover(group.clone(), |style| style.visible().top(px(14.)).h(px(20.)))
                            }),
                    )
                    .child(
                        div()
                            .id(ElementId::Name(format!("guild-{id}").into()))
                            .size(px(48.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_size(px(15.))
                            .when(is_selected, |tile| tile.rounded(px(16.)).bg(c.accent))
                            .when(!is_selected, |tile| {
                                tile.rounded(px(24.))
                                    .bg(c.card)
                                    .hover(|style| style.rounded(px(16.)).bg(c.accent))
                            })
                            .tooltip(move |window, cx| Tooltip::new(name.clone()).build(window, cx))
                            .on_click(move |_, _, cx| {
                                session.update(cx, |session, cx| session.select_guild(id, cx))
                            })
                            .child(guilds::initials(&server.name)),
                    )
            }))
    }
}
