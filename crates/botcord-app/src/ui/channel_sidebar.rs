use botcord_core::guilds::{self, SidebarChannel};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use twilight_model::{channel::ChannelType, id::Id};

use super::{LEFT_COLUMN_BOTTOM_SPACE, scroll_list::ScrollList};
use crate::{
    session::{SessionModel, Status},
    theme::ActiveColors,
};

/// Server name on top, its channels grouped by category below.
#[derive(IntoElement)]
pub struct ChannelSidebar {
    pub session: Entity<SessionModel>,
}

pub fn channel_icon(kind: ChannelType) -> IconName {
    match kind {
        ChannelType::GuildAnnouncement => IconName::Megaphone,
        ChannelType::GuildVoice => IconName::Volume2,
        ChannelType::GuildStageVoice => IconName::RadioTower,
        ChannelType::GuildForum => IconName::MessagesSquare,
        ChannelType::GuildMedia => IconName::Image,
        _ => IconName::Hash,
    }
}

impl RenderOnce for ChannelSidebar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();
        let model = self.session.read(cx);
        let viewer = match &model.status {
            Status::Ready(user) => Some(Id::new(user.id)),
            _ => None,
        };
        let selected_channel = model.selected_channel();
        let collapsed = model.collapsed_categories.clone();
        let (title, groups) = match (model.cache(), model.selected_guild, viewer) {
            (Some(cache), Some(guild), Some(viewer)) => (
                guilds::guild(cache, guild).map(|guild| guild.name),
                guilds::sidebar(cache, guild, viewer),
            ),
            _ => (None, Vec::new()),
        };

        let mut rows: Vec<AnyElement> = Vec::new();
        for group in groups {
            let is_collapsed = group.category.as_ref().is_some_and(|category| collapsed.contains(&category.id));
            if let Some(category) = &group.category {
                rows.push(category_row(category, is_collapsed, self.session.clone(), cx).into_any_element());
            }
            for channel in group.channels {
                let is_selected = selected_channel == Some(channel.id);
                let unread = (model.unread.is_unread(channel.id.get()), model.unread.mentions(channel.id.get()));
                // Like Discord, a closed category still shows what's new in it.
                if is_collapsed && !is_selected && !unread.0 && unread.1 == 0 {
                    continue;
                }
                rows.push(channel_row(channel, is_selected, unread, self.session.clone(), cx).into_any_element());
            }
        }

        div()
            .w(px(244.))
            .h_full()
            .flex()
            .flex_col()
            .bg(c.sidebar)
            .border_t_1()
            .border_l_1()
            .border_color(c.border)
            .rounded_tl(px(10.))
            .child(
                div()
                    .h(px(48.))
                    .flex_none()
                    .flex()
                    .items_center()
                    .px_4()
                    .border_b_1()
                    .border_color(c.border)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(15.))
                    .child(div().truncate().child(title.unwrap_or_else(|| "No server selected".into()))),
            )
            .child(
                // Ends above the floating user panel instead of scrolling behind it.
                div().flex_1().min_h_0().mb(LEFT_COLUMN_BOTTOM_SPACE).child(ScrollList::new(
                    "channels",
                    div().px_2().pt_3().pb_2().flex().flex_col().gap(px(2.)).children(rows),
                )),
            )
    }
}

fn category_row(category: &SidebarChannel, collapsed: bool, session: Entity<SessionModel>, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let id = category.id;
    div()
        .id(ElementId::Name(format!("category-{id}").into()))
        .flex()
        .items_center()
        .gap_1()
        .pt_4()
        .pb_1()
        .px_1()
        .cursor_pointer()
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(c.text_muted)
        .hover(|style| style.text_color(c.text))
        .on_click(move |_, _, cx| session.update(cx, |session, cx| session.toggle_category(id, cx)))
        .child(
            Icon::new(if collapsed { IconName::ChevronRight } else { IconName::ChevronDown })
                .size(px(12.)),
        )
        .child(div().truncate().child(category.name.clone()))
}

/// `unread` is whether there's something new, and how many times it pings
/// the bot.
fn channel_row(channel: SidebarChannel, selected: bool, (unread, mentions): (bool, u32), session: Entity<SessionModel>, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let id = channel.id;
    let can_open = !channel.is_voice();
    let unread = !selected && (unread || mentions > 0);
    div()
        .id(ElementId::Name(format!("channel-{id}").into()))
        .relative()
        .flex()
        .items_center()
        .gap_2()
        .px_2()
        .py(px(6.))
        .rounded(px(6.))
        .cursor_pointer()
        // Same weight either way, or the name reflows when it's selected.
        .font_weight(FontWeight::MEDIUM)
        .text_color(if selected || unread { c.text } else { c.text_muted })
        .when(selected, |row| row.bg(c.selected))
        .when(!selected, |row| row.hover(|style| style.bg(c.hover).text_color(c.text)))
        .when(can_open, |row| {
            row.on_click(move |_, _, cx| session.update(cx, |session, cx| session.select_channel(id, cx)))
        })
        .child(Icon::new(channel_icon(channel.kind)).size(px(18.)).text_color(c.text_muted))
        .child(div().flex_1().truncate().child(channel.name))
        // At the sidebar's edge, past the row's own padding.
        .when(unread, |row| row.child(div().absolute().left(px(-8.)).top(px(12.)).w(px(4.)).h(px(8.)).rounded_r(px(4.)).bg(c.text)))
        .when(mentions > 0 && !selected, |row| row.child(mention_count(mentions, cx)))
}

fn mention_count(count: u32, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .flex_none()
        .h(px(16.))
        .min_w(px(16.))
        .px(px(5.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .bg(c.danger)
        .text_color(white())
        .text_size(px(12.))
        .font_weight(FontWeight::BOLD)
        .child(if count > 99 { "99+".to_string() } else { count.to_string() })
}
