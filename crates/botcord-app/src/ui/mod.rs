mod add_account;
pub mod avatar;
mod bot_profile;
mod builder;
mod channel_admin;
mod composer_format;
mod channel_sidebar;
mod chat;
mod components;
pub mod context_menu;
mod attachments;
mod delete_modal;
mod emoji_picker;
mod link_modal;
mod image_viewer;
mod markdown;
mod stickers;
pub(crate) mod uploads;
pub mod events;
pub mod stage;
mod video_player;
pub mod devtools;
mod login;
mod manage_accounts;
mod member_list;
mod menus;
mod moderation_modal;
mod names;
mod polls;
mod reactions_modal;
mod dm_profile;
mod forum;
mod thread_list;
mod pins;
mod found;
mod inbox;
mod keybind_settings;
mod search;
mod forward;
mod invites;
mod new_dm;
pub mod profile;
pub mod rich_text;
pub mod scroll_list;
pub mod tooltip;
mod server_rail;
mod server_settings;
pub mod settings;
mod title_bar;
mod user_panel;
mod voice_player;
pub mod player_window;
pub mod color_picker;
mod soundboard;
mod switcher;
mod slider;
mod voice_settings;

pub(crate) use stickers::fetch;
use botcord_core::session::BotUser;
use gpui_kit::component::{ActiveTheme as _, window_border, window_corner_radii};
use gpui_kit::*;
use crate::zoom::px;
use gpui_kit::prelude::FluentBuilder as _;

use crate::{
    session::{SessionModel, SessionSource, Status},
    settings::{AppSettings, Column},
    theme::ActiveColors,
};

/// Where bot tokens and intents are managed.
pub const DEVELOPER_PORTAL: &str = "https://discord.com/developers/applications";

/// Space left free under the server bar and channel list for the floating
/// user panel: its height, the 8px below it and 8px above it.
pub fn left_column_bottom_space(cx: &App) -> f32 {
    user_panel::height(cx) + 16.
}

/// Places a popout over the bottom of the servers and channels, as wide
/// as the user panel under it. Not deferred, so settings cover it.
pub fn above_user_panel(popout: impl IntoElement, cx: &App) -> AnyElement {
    div().absolute().left(px(8.)).bottom(px(left_column_bottom_space(cx))).w(px(72.) + crate::settings::AppSettings::width(crate::settings::Column::Sidebar, cx) - px(16.)).child(popout).into_any_element()
}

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
    bot_profile: Entity<bot_profile::BotProfile>,
    menu: Entity<context_menu::ContextMenu>,
    settings: Entity<settings::SettingsModal>,
    server_settings: Entity<server_settings::ServerSettings>,
    delete: Entity<delete_modal::DeleteModal>,
    moderation: Entity<moderation_modal::ModerationModal>,
    events: Entity<events::EventsModal>,
    stage: Entity<stage::StagePanel>,
    polls: Entity<polls::PollModal>,
    builder: Entity<builder::MessageBuilder>,
    voice_player: Entity<voice_player::VoicePlayer>,
    color_picker: Entity<color_picker::ColorPicker>,
    soundboard: Entity<soundboard::SoundboardPopover>,
    reactions: Entity<reactions_modal::ReactionsModal>,
    viewer: Entity<image_viewer::ImageViewer>,
    links: Entity<link_modal::LinkModal>,
    new_dm: Entity<new_dm::NewDmModal>,
    forward: Entity<forward::ForwardModal>,
    switcher: Entity<switcher::QuickSwitcher>,
    channel_admin: Entity<channel_admin::ChannelAdmin>,
    add_account: Entity<add_account::AddAccountModal>,
    manage_accounts: Entity<manage_accounts::ManageAccountsModal>,
    /// A column edge being dragged.
    resize: Option<Resize>,
    /// The last press on a column edge, to tell a double click.
    last_press: Option<(Column, std::time::Instant)>,
    /// The mention count in the window's title.
    title_mentions: u32,
    /// Holds focus when nothing else does, so keys like push to talk still
    /// reach the window.
    focus: FocusHandle,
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

/// Holding the push-to-talk key while BotCord has focus sends the microphone.
/// Other keys still do what they do, as in Discord.
fn push_to_talk(keystroke: &Keystroke, pressed: bool, cx: &mut App) {
    if crate::voice::push_to_talk_key(cx).as_deref() == Some(keystroke.key.as_str())
        && let Some(voice) = cx.try_global::<crate::voice::AppVoice>().map(|voice| voice.0.clone())
    {
        voice.update(cx, |voice, _| voice.set_push_to_talk(pressed));
    }
}

impl AppShell {
    pub fn new(source: Option<SessionSource>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let session = cx.new(|cx| SessionModel::new(source, cx));
        let login = cx.new(|cx| login::LoginView::new(session.clone(), window, cx));
        let profile = cx.new(|cx| profile::ProfilePopout::new(session.clone(), window, cx));
        let menu = context_menu::ContextMenu::install(cx);
        let bot_profile = cx.new(|cx| bot_profile::BotProfile::new(session.clone(), window, cx));
        let store = session.read(cx).messages.clone();
        let reactions = cx.new(|cx| reactions_modal::ReactionsModal::new(session.clone(), store.clone(), cx));
        let delete = cx.new(|cx| delete_modal::DeleteModal::new(store, cx));
        let viewer = cx.new(image_viewer::ImageViewer::new);
        let links = cx.new(link_modal::LinkModal::new);
        let new_dm = cx.new(|cx| new_dm::NewDmModal::new(session.clone(), window, cx));
        let forward = cx.new(|cx| forward::ForwardModal::new(session.clone(), window, cx));
        let switcher = cx.new(|cx| switcher::QuickSwitcher::new(session.clone(), window, cx));
        let channel_admin = cx.new(|cx| channel_admin::ChannelAdmin::new(session.clone(), window, cx));
        let add_account = cx.new(|cx| add_account::AddAccountModal::new(session.clone(), window, cx));
        let manage_accounts = cx.new(|cx| manage_accounts::ManageAccountsModal::new(session.clone(), cx));
        let moderation = cx.new(|cx| moderation_modal::ModerationModal::new(session.clone(), window, cx));
        let stage = cx.new(|cx| stage::StagePanel::new(session.clone(), window, cx));
        let events = cx.new(|cx| events::EventsModal::new(session.clone(), window, cx));
        let polls = cx.new(|cx| polls::PollModal::new(session.clone(), window, cx));
        let builder = cx.new(|cx| builder::MessageBuilder::new(session.clone(), viewer.clone(), cx));
        let chat = cx.new(|cx| chat::ChatView::new(chat::Pane::Main, session.clone(), profile.clone(), delete.clone(), viewer.clone(), window, cx));
        let thread = cx.new(|cx| chat::ChatView::new(chat::Pane::Side, session.clone(), profile.clone(), delete.clone(), viewer.clone(), window, cx));
        let members = cx.new(|cx| member_list::MemberList::new(session.clone(), profile.clone(), cx));
        let dm_profile = cx.new(|cx| dm_profile::DmProfile::new(session.clone(), cx));
        let voice = cx.new(|cx| crate::voice::VoiceModel::new(&session, cx));
        cx.observe(&voice, |_, _, cx| cx.notify()).detach();
        cx.set_global(crate::voice::AppVoice(voice));
        crate::keybinds::Keybinds::install(session.clone(), cx);
        let sounds = cx.new(|cx| crate::soundboard::SoundboardModel::new(&session, cx));
        cx.observe(&sounds, |_, _, cx| cx.notify()).detach();
        cx.set_global(crate::soundboard::AppSoundboard(sounds));
        let settings = cx.new(|cx| settings::SettingsModal::new(session.clone(), window, cx));
        let server_settings = cx.new(|cx| server_settings::ServerSettings::new(session.clone(), window, cx));
        devtools::set_session(session.clone(), cx);
        cx.set_global(crate::session::AppSession(session.clone()));
        let voice_player = cx.new(|cx| voice_player::VoicePlayer::new(window, cx));
        let color_picker = cx.new(color_picker::ColorPicker::new);
        let soundboard = cx.new(|cx| soundboard::SoundboardPopover::new(window, cx));
        crate::notifications::init(session.clone(), window.window_handle(), cx);
        cx.subscribe(&settings, |_, _, _: &settings::OpenDevTools, cx| devtools::open(cx)).detach();
        cx.observe(&session, |_, _, cx| cx.notify()).detach();
        cx.subscribe_in(&profile, window, |this, _, profile::Mention(user), window, cx| {
            this.chat.update(cx, |chat, cx| chat.insert_mention(*user, window, cx));
        })
        .detach();
        Self { session, login, chat, thread, members, dm_profile, profile, bot_profile, menu, settings, server_settings, delete, moderation, events, stage, polls, builder, voice_player, color_picker, soundboard, reactions, viewer, links, new_dm, forward, switcher, channel_admin, add_account, manage_accounts, resize: None, last_press: None, title_mentions: 0, focus: cx.focus_handle() }
    }
}

impl Render for AppShell {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        if window.focused(cx).is_none() {
            window.focus(&self.focus, cx);
        }
        let radii = window_corner_radii(window, cx);
        // Normally done by GPUI Kit's Root, which this window doesn't use.
        window.set_rem_size(cx.theme().font_size * crate::zoom::factor());
        // Mentions waiting show in the taskbar, like Discord's "(3) Discord".
        let mentions = self.session.read(cx).total_mentions();
        if mentions != self.title_mentions {
            self.title_mentions = mentions;
            let name = botcord_core::APP_NAME;
            window.set_window_title(&if mentions > 0 { format!("({mentions}) {name}") } else { name.to_owned() });
        }
        let side_handles = [Column::SidePanel, Column::Members, Column::DmProfile].map(|column| self.resize_handle(column, cx).left(px(-4.)));
        let [thread_handle, members_handle, profile_handle] = side_handles;
        let sidebar_handle = self.resize_handle(Column::Sidebar, cx).right(px(-4.)).into_any_element();
        let body = match &self.session.read(cx).status {
            Status::Ready(user) => {
                // In DMs their profile takes the member list's place, unless hidden.
                let model = self.session.read(cx);
                let thread_open = !model.home && (model.open_thread.is_some() || model.new_thread.is_some());
                let with_handle = |panel: AnyElement, handle: Stateful<Div>| {
                    div().relative().flex_none().h_full().child(panel).child(handle).into_any_element()
                };
                let side = if thread_open {
                    // An open thread takes the member list's place, as in Discord.
                    Some(with_handle(self.thread.clone().into_any_element(), thread_handle))
                } else if !model.home && stage::open_stage(&self.session, cx).is_some() {
                    // A stage's speakers and audience take the member list's place.
                    Some(with_handle(self.stage.clone().into_any_element(), members_handle))
                } else if !model.home {
                    Some(with_handle(self.members.clone().into_any_element(), members_handle))
                } else if model.selected_dm.is_some() && AppSettings::dm_profile(cx) {
                    Some(with_handle(self.dm_profile.clone().into_any_element(), profile_handle))
                } else {
                    None
                };
                main_layout(user.clone(), self.session.clone(), self.settings.clone(), self.bot_profile.clone(), self.chat.clone(), side, sidebar_handle).into_any_element()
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
                .relative()
                .map(|this| match c.backdrop {
                    Some((top, bottom)) => this.bg(linear_gradient(180., linear_color_stop(top, 0.), linear_color_stop(bottom, 1.))).child(
                        div()
                            .absolute()
                            .inset_0()
                            .bg(c.layer_base)
                            .rounded_tl(radii.top_left)
                            .rounded_tr(radii.top_right)
                            .rounded_bl(radii.bottom_left)
                            .rounded_br(radii.bottom_right),
                    ),
                    None => this.bg(c.base),
                })
                .rounded_tl(radii.top_left)
                .rounded_tr(radii.top_right)
                .rounded_bl(radii.bottom_left)
                .rounded_br(radii.bottom_right)
                .track_focus(&self.focus)
                .font_family(crate::assets::UI_FONT)
                .font_features(crate::assets::ui_font_features())
                .text_color(c.text)
                .text_size(px(14.))
                // Ctrl +/-/0 zoom from anywhere, before a text box gets them.
                .capture_key_down({
                    let switcher = self.switcher.clone();
                    move |event: &KeyDownEvent, window, cx| {
                    if switcher::is_shortcut(&event.keystroke) {
                        switcher.update(cx, |switcher, cx| switcher.toggle(window, cx));
                        cx.stop_propagation();
                        return;
                    }
                    push_to_talk(&event.keystroke, true, cx);
                    if !event.is_held {
                        crate::keybinds::key_down(&event.keystroke.key, cx);
                    }
                    if let Some(level) = crate::zoom::from_keystroke(&event.keystroke) {
                        AppSettings::set_zoom(level, cx);
                        cx.stop_propagation();
                    }
                    }
                })
                .capture_key_up(|event: &KeyUpEvent, _, cx| push_to_talk(&event.keystroke, false, cx))
                .child(title_bar::TitleBar::new(botcord_core::APP_NAME))
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .child(body)
                        .child(self.voice_player.clone())
                        .child(self.soundboard.clone())
                        .child(self.settings.clone())
                        .child(self.server_settings.clone())
                        .child(self.delete.clone())
                        .child(self.viewer.clone())
                        .child(self.links.clone())
                        .child(self.new_dm.clone())
                        .child(self.forward.clone())
                        .child(self.switcher.clone())
                        .child(self.channel_admin.clone())
                        .child(self.moderation.clone())
                        .child(self.events.clone())
                        .child(self.polls.clone())
                        .child(self.builder.clone())
                        .child(self.reactions.clone())
                        .child(self.manage_accounts.clone())
                        .child(self.add_account.clone())
                        .when(self.resize.is_some(), |this| this.child(self.resize_overlay(cx))),
                )
                .child(self.profile.clone())
                .child(self.bot_profile.clone())
                .child(self.menu.clone())
                .child(self.color_picker.clone()),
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
            Column::Members => "resize-members",
            Column::DmProfile => "resize-dm-profile",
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
                    cx.stop_propagation();
                    this.press(column, event, cx);
                }),
            )
            // The release can come before the cover for the drag is drawn.
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.finish_resize(cx)))
    }

    /// Starts dragging a column's edge, or on a double click puts the column
    /// back to how wide it starts.
    fn press(&mut self, column: Column, event: &MouseDownEvent, cx: &mut Context<Self>) {
        let now = std::time::Instant::now();
        let double = event.click_count >= 2
            || self.last_press.is_some_and(|(last, at)| last == column && now.duration_since(at) < std::time::Duration::from_millis(400));
        if double {
            self.last_press = None;
            self.resize = None;
            AppSettings::set_width(column, None, true, cx);
            self.refresh_panels(cx);
            return;
        }
        self.last_press = Some((column, now));
        let start_width = AppSettings::width(column, cx);
        self.resize = Some(Resize { column, start_x: event.position.x, start_width });
        cx.notify();
    }

    /// Ends a drag and saves the width it left.
    fn finish_resize(&mut self, cx: &mut Context<Self>) {
        if let Some(resize) = self.resize.take() {
            let width = AppSettings::width(resize.column, cx);
            AppSettings::set_width(resize.column, Some(f32::from(width)), true, cx);
            cx.notify();
        }
    }

    /// Redraws the panels whose width may have changed.
    fn refresh_panels(&self, cx: &mut Context<Self>) {
        self.thread.update(cx, |_, cx| cx.notify());
        self.members.update(cx, |_, cx| cx.notify());
        self.dm_profile.update(cx, |_, cx| cx.notify());
        cx.notify();
    }

    /// Covers the window during a drag, so the cursor stays and nothing under
    /// it reacts.
    fn resize_overlay(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id("resize-overlay")
            .absolute()
            .inset_0()
            .occlude()
            .cursor_col_resize()
            .on_mouse_move(cx.listener(|this, event: &MouseMoveEvent, window, cx| {
                let Some(resize) = this.resize else { return };
                let moved = f32::from(event.position.x - resize.start_x);
                let room = f32::from(window.viewport_size().width - px(MIN_CHAT_WIDTH) - px(72.));
                // Dragged right makes the list wider; the panels on the right
                // grow when dragged left.
                let width = if resize.column.on_right() {
                    (f32::from(resize.start_width) - moved).min(room - f32::from(AppSettings::width(Column::Sidebar, cx)))
                } else {
                    f32::from(resize.start_width) + moved
                };
                AppSettings::set_width(resize.column, Some(width), false, cx);
                this.refresh_panels(cx);
            }))
            // A press here means the last release was missed: count it as a
            // press on the edge being dragged, which may make a double click.
            .on_mouse_down(MouseButton::Left, cx.listener(|this, event: &MouseDownEvent, _, cx| {
                if let Some(resize) = this.resize {
                    this.press(resize.column, event, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, cx| this.finish_resize(cx)))
            .on_mouse_up_out(MouseButton::Left, cx.listener(|this, _, _, cx| this.finish_resize(cx)))
    }
}

fn main_layout(
    user: BotUser,
    session: Entity<SessionModel>,
    settings: Entity<settings::SettingsModal>,
    bot_profile: Entity<bot_profile::BotProfile>,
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
                .child(user_panel::UserPanel { user, settings, session: session.clone(), profile: bot_profile })
                .child(handle),
        )
        .child(chat)
        .children(side)
}
