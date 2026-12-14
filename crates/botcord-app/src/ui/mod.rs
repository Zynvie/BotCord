pub mod avatar;
mod channel_sidebar;
mod chat;
mod attachments;
mod delete_modal;
mod emoji_picker;
mod link_modal;
mod image_viewer;
mod markdown;
mod stickers;
mod uploads;
mod video_player;
pub mod devtools;
mod login;
mod member_list;
mod dm_profile;
mod forum;
mod thread_list;
mod new_dm;
pub mod profile;
pub mod rich_text;
pub mod scroll_list;
pub mod tooltip;
mod server_rail;
pub mod settings;
mod title_bar;
mod user_panel;

use botcord_core::session::BotUser;
use gpui_kit::component::{ActiveTheme as _, window_border, window_corner_radii};
use gpui_kit::*;
use gpui_kit::prelude::FluentBuilder as _;

use crate::{
    session::{SessionModel, SessionSource, Status},
    settings::{AppSettings, Column},
    theme::ActiveColors,
};

/// Space left free under the server bar and channel list for the floating
/// user panel: its 56px, the 8px below it and 8px above it.
/// Where bot tokens and intents are managed.
pub const DEVELOPER_PORTAL: &str = "https://discord.com/developers/applications";

pub const LEFT_COLUMN_BOTTOM_SPACE: Pixels = px(72.);

/// The main window: title bar on top, then either the login screen or
/// servers, channels, chat and members.
pub struct AppShell {
    session: Entity<SessionModel>,
    login: Entity<login::LoginView>,
    chat: Entity<chat::ChatView>,
    /// The thread or forum post open beside the chat.
    thread: Entity<chat::ChatView>,
    members: Entity<member_list::MemberList>,
    dm_profile: Entity<dm_profile::DmProfile>,
    profile: Entity<profile::ProfilePopout>,
    settings: Entity<settings::SettingsModal>,
    delete: Entity<delete_modal::DeleteModal>,
    viewer: Entity<image_viewer::ImageViewer>,
    links: Entity<link_modal::LinkModal>,
    new_dm: Entity<new_dm::NewDmModal>,
    /// A column edge being dragged.
    resize: Option<Resize>,
}

/// A drag of a column's edge: which column, and where it started.
#[derive(Clone, Copy)]
struct Resize {
    column: Column,
    start_x: Pixels,
    start_width: Pixels,
}

/// Room the chat keeps when the panels beside it grow.
const MIN_CHAT_WIDTH: f32 = 400.;

impl AppShell {
    pub fn new(source: Option<SessionSource>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = cx.new(|cx| SessionModel::new(source, cx));
        let login = cx.new(|cx| login::LoginView::new(session.clone(), window, cx));
        let profile = cx.new(|cx| profile::ProfilePopout::new(session.clone(), window, cx));
        let store = session.read(cx).messages.clone();
        let delete = cx.new(|cx| delete_modal::DeleteModal::new(store, cx));
        let viewer = cx.new(image_viewer::ImageViewer::new);
        let links = cx.new(link_modal::LinkModal::new);
        let new_dm = cx.new(|cx| new_dm::NewDmModal::new(session.clone(), window, cx));
        let chat = cx.new(|cx| chat::ChatView::new(chat::Pane::Main, session.clone(), profile.clone(), delete.clone(), viewer.clone(), window, cx));
        let thread = cx.new(|cx| chat::ChatView::new(chat::Pane::Side, session.clone(), profile.clone(), delete.clone(), viewer.clone(), window, cx));
        let members = cx.new(|cx| member_list::MemberList::new(session.clone(), profile.clone(), cx));
        let dm_profile = cx.new(|cx| dm_profile::DmProfile::new(session.clone(), cx));
        let settings = cx.new(|cx| settings::SettingsModal::new(session.clone(), window, cx));
        devtools::set_session(session.clone(), cx);
        cx.subscribe(&settings, |_, _, _: &settings::OpenDevTools, cx| devtools::open(cx)).detach();
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&profile, window, |this, _, profile::Mention(user), window, cx| {
            this.chat.update(cx, |chat, cx| chat.insert_mention(*user, window, cx));
        })
        .detach();
        Self { session, login, chat, thread, members, dm_profile, profile, settings, delete, viewer, links, new_dm, resize: None }
    }
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let radii = window_corner_radii(window, cx);
        // Normally done by GPUI Kit's Root, which this window doesn't use.
        window.set_rem_size(cx.theme().font_size);
        let side_handle = self.resize_handle(Column::SidePanel, cx).left(px(-4.));
        let sidebar_handle = self.resize_handle(Column::Sidebar, cx).right(px(-4.)).into_any_element();
        let body = match &self.session.read(cx).status {
            Status::Ready(user) => {
                // In DMs their profile takes the member list's place, unless hidden.
                let model = self.session.read(cx);
                let thread_open = !model.home && (model.open_thread.is_some() || model.new_thread.is_some());
                let side = if thread_open {
                    // An open thread takes the member list's place, as in Discord.
                    Some(
                        div()
                            .relative()
                            .flex_none()
                            .h_full()
                            .child(self.thread.clone())
                            .child(side_handle)
                            .into_any_element(),
                    )
                } else if !model.home {
                    Some(self.members.clone().into_any_element())
                } else if model.selected_dm.is_some() && crate::settings::AppSettings::dm_profile(cx) {
                    Some(self.dm_profile.clone().into_any_element())
                } else {
                    None
                };
                main_layout(user.clone(), self.session.clone(), self.settings.clone(), self.chat.clone(), side, sidebar_handle).into_any_element()
            }
            Status::Connecting if !self.login_was_shown(cx) => login::ConnectingScreen.into_any_element(),
            _ => self.login.clone().into_any_element(),
        };

        // No shadow margin: some X11 setups paint it black or leave it unclickable.
        window_border().shadow_size(px(0.)).child(
            div()
                .size_full()
                .flex()
                .flex_col()
                .bg(c.base)
                .rounded_tl(radii.top_left)
                .rounded_tr(radii.top_right)
                .rounded_bl(radii.bottom_left)
                .rounded_br(radii.bottom_right)
                .font_family(crate::assets::UI_FONT)
                .text_color(c.text)
                .text_size(px(14.))
                .child(title_bar::TitleBar::new(botcord_core::APP_NAME))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(body)
                        .child(self.settings.clone())
                        .child(self.delete.clone())
                        .child(self.viewer.clone())
                        .child(self.links.clone())
                        .child(self.new_dm.clone())
                        .when(self.resize.is_some(), |this| this.child(self.resize_overlay(cx))),
                )
                .child(self.profile.clone()),
        )
    }
}

impl AppShell {
    /// Whether the person is typing a token, so a login in progress stays on
    /// the login screen instead of flashing to the connecting screen.
    fn login_was_shown(&self, cx: &App) -> bool {
        !self.login.read(cx).is_untouched(cx)
    }

    /// A strip on a column's edge to drag it wider or narrower.
    fn resize_handle(&self, column: Column, cx: &mut Context<Self>) -> Stateful<Div> {
        let c = cx.colors();
        let dragging = self.resize.is_some_and(|resize| resize.column == column);
        let group = match column {
            Column::Sidebar => "resize-sidebar",
            Column::SidePanel => "resize-side-panel",
        };
        div()
            .id(group)
            .group(group)
            .absolute()
            .top_0()
            .bottom_0()
            .w(px(8.))
            .flex()
            .justify_center()
            .cursor_col_resize()
            .child(
                div()
                    .w(px(2.))
                    .h_full()
                    .when(dragging, |this| this.bg(c.accent))
                    .when(!dragging, |this| this.group_hover(group, |style| style.bg(c.accent.opacity(0.6)))),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, _, cx| {
                    let start_width = match column {
                        Column::Sidebar => AppSettings::sidebar_width(cx),
                        Column::SidePanel => AppSettings::side_panel_width(cx),
                    };
                    this.resize = Some(Resize { column, start_x: event.position.x, start_width });
                    cx.stop_propagation();
                    cx.notify();
                }),
            )
    }

    /// Covers the window during a drag, so the cursor stays and nothing under
    /// it reacts.
    fn resize_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let finish = |this: &mut Self, cx: &mut Context<Self>| {
            if let Some(resize) = this.resize.take() {
                let width = match resize.column {
                    Column::Sidebar => AppSettings::sidebar_width(cx),
                    Column::SidePanel => AppSettings::side_panel_width(cx),
                };
                AppSettings::set_width(resize.column, f32::from(width), true, cx);
                cx.notify();
            }
        };
        div()
            .id("resize-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .cursor_col_resize()
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                let Some(resize) = this.resize else { return };
                let moved = f32::from(event.position.x - resize.start_x);
                let room = f32::from(window.viewport_size().width) - MIN_CHAT_WIDTH - 72.;
                let width = match resize.column {
                    // Dragged right makes the list wider; the panel on the
                    // right grows when dragged left.
                    Column::Sidebar => f32::from(resize.start_width) + moved,
                    Column::SidePanel => (f32::from(resize.start_width) - moved).min(room - f32::from(AppSettings::sidebar_width(cx))),
                };
                AppSettings::set_width(resize.column, width, false, cx);
                this.thread.update(cx, |_, cx| cx.notify());
                cx.notify();
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(move |this, _, _, cx| finish(this, cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(move |this, _, _, cx| finish(this, cx)))
    }
}

fn main_layout(
    user: BotUser,
    session: Entity<SessionModel>,
    settings: Entity<settings::SettingsModal>,
    chat: Entity<chat::ChatView>,
    side: Option<AnyElement>,
    handle: AnyElement,
) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .child(
            div()
                .relative()
                .flex_none()
                .flex()
                .h_full()
                .child(server_rail::ServerRail { session: session.clone() })
                .child(channel_sidebar::ChannelSidebar { session: session.clone() })
                .child(user_panel::UserPanel { user, settings })
                .child(handle),
        )
        .child(chat)
        .children(side)
}
