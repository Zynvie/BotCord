//! Server settings: a Discord-style dialog over the app with sections on
//! the left, opened from the server's menu. Each section checks what the
//! bot may do, since a bot only ever has the permissions its roles give it.

mod audit_log;
mod bans;
mod bot_profile;
mod community;
mod channel;
mod expressions;
mod sounds;
mod integrations;
mod overview;
mod people;
mod roles;
mod safety;
mod templates;

use std::{
    cell::{Cell, RefCell},
    collections::HashMap,
    rc::Rc,
};

use botcord_core::{
    guilds,
    server_settings::{self, Powers},
    session::ApiError,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::{
    guild::Permissions,
    id::{Id, marker::{ChannelMarker, GuildMarker}},
};

use super::context_menu::{self, MenuItem};
use crate::{
    session::{SessionModel, Status},
    theme::ActiveColors,
};

const RADIUS: f32 = 12.;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Section {
    Overview,
    Roles,
    AuditLog,
    Bans,
    ChannelOverview,
    ChannelPermissions,
    ChannelInvites,
    ChannelIntegrations,
    Members,
    Invites,
    Widget,
    Template,
    Emoji,
    Stickers,
    Soundboard,
    SafetySetup,
    AutoMod,
    Integrations,
    BotProfile,
    Onboarding,
    WelcomeScreen,
}

impl Section {
    fn title(self) -> &'static str {
        match self {
            Self::Overview => "Overview",
            Self::Roles => "Roles",
            Self::AuditLog => "Audit Log",
            Self::Bans => "Bans",
            Self::ChannelOverview => "Overview",
            Self::ChannelPermissions => "Permissions",
            Self::ChannelInvites => "Invites",
            Self::ChannelIntegrations => "Integrations",
            Self::Members => "Members",
            Self::Invites => "Invites",
            Self::Widget => "Widget",
            Self::Template => "Server Template",
            Self::Emoji => "Emoji",
            Self::Stickers => "Stickers",
            Self::Soundboard => "Soundboard",
            Self::SafetySetup => "Safety Setup",
            Self::AutoMod => "AutoMod",
            Self::Integrations => "Integrations",
            Self::BotProfile => "Server Profile",
            Self::Onboarding => "Onboarding",
            Self::WelcomeScreen => "Welcome Screen",
        }
    }

    fn icon(self) -> IconName {
        match self {
            Self::Overview => IconName::Settings,
            Self::Roles => IconName::Shield,
            Self::AuditLog => IconName::ScrollText,
            Self::Bans => IconName::Gavel,
            Self::ChannelOverview => IconName::Settings,
            Self::ChannelPermissions => IconName::Shield,
            Self::ChannelInvites => IconName::Mail,
            Self::ChannelIntegrations => IconName::Webhook,
            Self::Members => IconName::Users,
            Self::Invites => IconName::Mail,
            Self::Widget => IconName::LayoutDashboard,
            Self::Template => IconName::LayoutTemplate,
            Self::Emoji => IconName::FaceSlightlySmiling,
            Self::Stickers => IconName::Sticker,
            Self::Soundboard => IconName::AudioLines,
            Self::SafetySetup => IconName::ShieldCheck,
            Self::AutoMod => IconName::Bot,
            Self::Integrations => IconName::Puzzle,
            Self::BotProfile => IconName::CircleUser,
            Self::Onboarding => IconName::Sparkles,
            Self::WelcomeScreen => IconName::Hand,
        }
    }

    /// What the bot needs to change anything here.
    fn needs(self) -> Permissions {
        match self {
            Self::Overview => Permissions::MANAGE_GUILD,
            Self::Roles => Permissions::MANAGE_ROLES,
            Self::AuditLog => Permissions::VIEW_AUDIT_LOG,
            Self::Bans => Permissions::BAN_MEMBERS,
            Self::ChannelOverview | Self::ChannelInvites => Permissions::MANAGE_CHANNELS,
            Self::ChannelPermissions => Permissions::MANAGE_ROLES,
            Self::Members | Self::BotProfile => Permissions::empty(),
            Self::Onboarding => Permissions::MANAGE_GUILD | Permissions::MANAGE_ROLES,
            Self::WelcomeScreen => Permissions::MANAGE_GUILD,
            Self::Invites | Self::Widget | Self::Template | Self::SafetySetup | Self::AutoMod => Permissions::MANAGE_GUILD,
            Self::Integrations | Self::ChannelIntegrations => Permissions::MANAGE_WEBHOOKS,
            Self::Emoji | Self::Stickers | Self::Soundboard => Permissions::CREATE_GUILD_EXPRESSIONS,
        }
    }

    fn needs_name(self) -> &'static str {
        match self {
            Self::Overview => "Manage Server",
            Self::Roles => "Manage Roles",
            Self::AuditLog => "View Audit Log",
            Self::Bans => "Ban Members",
            Self::ChannelOverview | Self::ChannelInvites => "Manage Channel",
            Self::ChannelPermissions => "Manage Permissions",
            Self::Members | Self::BotProfile => "",
            Self::Onboarding => "Manage Server and Manage Roles",
            Self::WelcomeScreen => "Manage Server",
            Self::Invites | Self::Widget | Self::Template | Self::SafetySetup | Self::AutoMod => "Manage Server",
            Self::Integrations | Self::ChannelIntegrations => "Manage Webhooks",
            Self::Emoji | Self::Stickers | Self::Soundboard => "Create Expressions",
        }
    }
}

/// The groups of the nav, as Discord groups them.
const GROUPS: &[(Option<&str>, &[Section])] = &[
    (None, &[Section::Overview, Section::Roles, Section::Emoji, Section::Stickers, Section::Soundboard, Section::Widget, Section::Template, Section::BotProfile]),
    (Some("Community"), &[Section::Onboarding, Section::WelcomeScreen]),
    (Some("Apps"), &[Section::Integrations]),
    (Some("Moderation"), &[Section::SafetySetup, Section::AutoMod, Section::AuditLog, Section::Bans]),
    (Some("People"), &[Section::Members, Section::Invites]),
];

/// The nav of a channel's settings.
const CHANNEL_GROUPS: &[(Option<&str>, &[Section])] = &[(None, &[Section::ChannelOverview, Section::ChannelPermissions, Section::ChannelInvites, Section::ChannelIntegrations])];

type ConfirmAction = Rc<dyn Fn(&mut ServerSettings, &mut Window, &mut Context<ServerSettings>)>;

/// Where an element was last drawn.
pub(super) type Spot = Rc<Cell<Option<Bounds<Pixels>>>>;

/// A question before something that can't be undone.
struct Confirm {
    title: SharedString,
    body: SharedString,
    button: SharedString,
    run: ConfirmAction,
}

struct Modals(Entity<ServerSettings>);

impl Global for Modals {}

/// Opens the settings of `guild` on its first page.
pub fn open(guild: Id<GuildMarker>, window: &mut Window, cx: &mut App) {
    if let Some(modal) = cx.try_global::<Modals>().map(|modal| modal.0.clone()) {
        modal.update(cx, |modal, cx| modal.show(guild, window, cx));
    }
}

/// Opens the settings of `guild` on the bot's Server Profile.
pub fn open_profile(guild: Id<GuildMarker>, window: &mut Window, cx: &mut App) {
    if let Some(modal) = cx.try_global::<Modals>().map(|modal| modal.0.clone()) {
        modal.update(cx, |modal, cx| {
            modal.show(guild, window, cx);
            modal.go(Section::BotProfile, window, cx);
        });
    }
}

/// Opens the settings of a channel in `guild`.
pub fn open_channel(guild: Id<GuildMarker>, channel: Id<ChannelMarker>, window: &mut Window, cx: &mut App) {
    if let Some(modal) = cx.try_global::<Modals>().map(|modal| modal.0.clone()) {
        modal.update(cx, |modal, cx| modal.show_channel(guild, channel, window, cx));
    }
}

pub struct ServerSettings {
    session: Entity<SessionModel>,
    guild: Option<Id<GuildMarker>>,
    /// Set when it's a channel's settings instead of the server's.
    channel: Option<Id<ChannelMarker>>,
    section: Section,
    focus: FocusHandle,
    /// A save in flight.
    saving: bool,
    /// What went wrong with the last change, shown until the next one.
    error: Option<SharedString>,
    /// Leaving with unsaved changes was tried: the bar turns red.
    nag: bool,
    confirm: Option<Confirm>,
    overview: overview::Overview,
    roles: roles::RolesPage,
    audit: audit_log::AuditPage,
    bans: bans::BansPage,
    channel_page: channel::ChannelPage,
    people: people::PeoplePage,
    expressions: expressions::ExpressionsPage,
    sounds: sounds::SoundsPage,
    safety: safety::SafetyPage,
    integrations: integrations::IntegrationsPage,
    profile: bot_profile::ProfilePage,
    community: community::CommunityPage,
    /// The server's invites, None until they come in.
    server_invites: Option<Vec<botcord_core::channel_settings::Invite>>,
    /// What's paused in the server, None until it comes in.
    incidents: Option<botcord_core::templates::Incidents>,
    template: templates::TemplatePage,
    /// Where each dropdown was drawn, so its menu opens under it.
    selects: RefCell<HashMap<&'static str, Spot>>,
    _watch: Vec<Subscription>,
}

impl ServerSettings {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Modals(cx.entity()));
        let watch = vec![
            // Logging out or losing the server closes it; changes from
            // elsewhere show as they come.
            cx.observe(&session, |this, session, cx| {
                let gone = match (this.guild, session.read(cx).cache()) {
                    (Some(guild), Some(cache)) => cache.guild(guild).is_none() || this.channel.is_some_and(|channel| cache.channel(channel).is_none()),
                    _ => true,
                };
                if !matches!(session.read(cx).status, Status::Ready(_)) || gone {
                    this.guild = None;
                }
                cx.notify();
            }),
            cx.subscribe(&session, |_, _, _: &crate::session::MembersChanged, cx| cx.notify()),
        ];
        let mut watch = watch;
        if let Some(board) = cx.try_global::<crate::soundboard::AppSoundboard>().map(|board| board.0.clone()) {
            watch.push(cx.observe(&board, |_, _, cx| cx.notify()));
        }
        Self {
            overview: overview::Overview::new(window, cx),
            roles: roles::RolesPage::new(window, cx),
            audit: audit_log::AuditPage::default(),
            bans: bans::BansPage::new(window, cx),
            channel_page: channel::ChannelPage::new(window, cx),
            people: people::PeoplePage::new(window, cx),
            expressions: expressions::ExpressionsPage::new(window, cx),
            sounds: sounds::SoundsPage::new(window, cx),
            safety: safety::SafetyPage::new(window, cx),
            integrations: integrations::IntegrationsPage::new(window, cx),
            profile: bot_profile::ProfilePage::new(window, cx),
            community: community::CommunityPage::new(window, cx),
            server_invites: None,
            incidents: None,
            template: templates::TemplatePage::new(window, cx),
            channel: None,
            session,
            guild: None,
            section: Section::Overview,
            focus: cx.focus_handle(),
            saving: false,
            error: None,
            nag: false,
            confirm: None,
            selects: RefCell::default(),
            _watch: watch,
        }
    }

    fn show_channel(&mut self, guild: Id<GuildMarker>, channel: Id<ChannelMarker>, window: &mut Window, cx: &mut Context<Self>) {
        self.guild = Some(guild);
        self.channel = Some(channel);
        self.section = Section::ChannelOverview;
        self.clear_state();
        self.stop_forum_editing();
        self.channel_page.clear();
        self.channel_page.load(channel, &self.session, window, cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn show(&mut self, guild: Id<GuildMarker>, window: &mut Window, cx: &mut Context<Self>) {
        self.guild = Some(guild);
        self.channel = None;
        self.section = Section::Overview;
        self.clear_state();
        self.overview.load(guild, &self.session, window, cx);
        self.roles.close_editor();
        self.audit.clear();
        self.bans.clear();
        self.safety.clear();
        self.integrations.clear();
        self.community.clear();
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn clear_state(&mut self) {
        self.saving = false;
        self.error = None;
        self.nag = false;
        self.confirm = None;
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.dirty(cx) {
            self.nag = true;
        } else {
            self.guild = None;
        }
        cx.notify();
    }

    /// Moves to another section, unless changes would be lost.
    fn go(&mut self, section: Section, window: &mut Window, cx: &mut Context<Self>) {
        // The open page stays as it is.
        if section == self.section {
            return;
        }
        if self.dirty(cx) {
            self.nag = true;
            cx.notify();
            return;
        }
        self.section = section;
        self.clear_state();
        if let Some(guild) = self.guild {
            match section {
                Section::Overview => self.overview.load(guild, &self.session, window, cx),
                Section::Roles => self.roles.close_editor(),
                Section::AuditLog => self.load_audit(false, window, cx),
                Section::Bans => self.load_bans(window, cx),
                Section::ChannelOverview | Section::ChannelPermissions => {
                    if let Some(channel) = self.channel {
                        self.channel_page.load(channel, &self.session, window, cx);
                    }
                }
                Section::ChannelInvites => self.load_invites(window, cx),
                Section::ChannelIntegrations => self.load_integrations(window, cx),
                Section::Members => {}
                Section::Emoji | Section::Stickers => self.expressions.clear(),
                Section::Soundboard => self.sounds.clear(),
                Section::Invites => self.load_server_invites(window, cx),
                Section::Widget => self.load_widget(window, cx),
                Section::Template => self.load_templates(window, cx),
                Section::SafetySetup => self.load_safety(cx),
                Section::AutoMod => self.load_rules(window, cx),
                Section::Integrations => self.load_integrations(window, cx),
                Section::BotProfile => self.load_profile(window, cx),
                Section::Onboarding => self.load_onboarding(window, cx),
                Section::WelcomeScreen => self.load_welcome(window, cx),
            }
        }
        cx.notify();
    }

    /// Whether the bot can change what `section` shows.
    fn allowed(&self, section: Section, cx: &App) -> bool {
        match section {
            // A thread's settings need Manage Threads instead.
            Section::ChannelOverview if self.in_thread(cx) => self.channel_can(Permissions::MANAGE_THREADS, cx),
            Section::ChannelOverview | Section::ChannelPermissions | Section::ChannelInvites | Section::ChannelIntegrations => self.channel_can(section.needs(), cx),
            _ => self.powers(cx).is_some_and(|powers| powers.can(section.needs())),
        }
    }

    pub(super) fn powers(&self, cx: &App) -> Option<Powers> {
        let model = self.session.read(cx);
        Some(Powers::of(model.cache()?, self.guild?, model.viewer()?))
    }

    /// Whether the open page has changes not saved yet.
    fn dirty(&self, cx: &App) -> bool {
        let Some(guild) = self.guild else { return false };
        match self.section {
            Section::Overview => self.overview.dirty(guild, &self.session, cx),
            Section::Roles => self.roles.dirty(guild, &self.session, cx),
            Section::AuditLog | Section::Bans | Section::ChannelInvites | Section::Members | Section::Invites | Section::Emoji | Section::Stickers | Section::Soundboard => false,
            Section::Widget => self.people.widget_dirty(),
            Section::Template => false,
            Section::SafetySetup => self.safety.dirty(),
            Section::AutoMod | Section::Integrations | Section::ChannelIntegrations => false,
            Section::ChannelOverview => self.channel.is_some_and(|channel| self.channel_page.overview_dirty(channel, &self.session, cx)),
            Section::ChannelPermissions => self.channel.is_some_and(|channel| self.channel_page.permissions_dirty(channel, &self.session, cx)),
            Section::BotProfile => self.profile.dirty(cx),
            Section::Onboarding => self.community.onboarding_dirty(),
            Section::WelcomeScreen => self.community.welcome_dirty(cx),
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        if self.saving {
            return;
        }
        self.error = None;
        match self.section {
            Section::Overview => {
                let Some(call) = self.overview.save(guild, &self.session, cx) else { return };
                self.saving = true;
                self.run(call, |this, _, window, cx| {
                    this.nag = false;
                    if let Some(guild) = this.guild {
                        this.overview.load(guild, &this.session, window, cx);
                    }
                }, window, cx);
            }
            Section::Roles => {
                let Some(call) = self.roles.save(guild, &self.session, cx) else {
                    self.error = Some("A role needs a name.".into());
                    cx.notify();
                    return;
                };
                self.saving = true;
                self.run(call, |this, role, _, _| {
                    this.nag = false;
                    this.roles.saved(&role);
                }, window, cx);
            }
            Section::AuditLog | Section::Bans | Section::ChannelInvites | Section::Members | Section::Invites | Section::Emoji | Section::Stickers | Section::Soundboard => {}
            Section::Widget => self.save_widget(window, cx),
            Section::Template => {}
            Section::SafetySetup => self.save_safety(window, cx),
            Section::BotProfile => self.save_profile(window, cx),
            Section::Onboarding => self.save_onboarding(window, cx),
            Section::WelcomeScreen => self.save_welcome(window, cx),
            Section::AutoMod | Section::Integrations | Section::ChannelIntegrations => {}
            Section::ChannelOverview | Section::ChannelPermissions => {
                let Some(channel) = self.channel else { return };
                if self.section == Section::ChannelOverview
                    && let Some(problem) = self.channel_page.overview_problem()
                {
                    self.error = Some(problem.into());
                    cx.notify();
                    return;
                }
                let call = if self.section == Section::ChannelOverview { self.channel_page.save_overview(channel, &self.session, cx) } else { self.channel_page.save_permissions(channel, &self.session, cx) };
                let Some(call) = call else { return };
                self.saving = true;
                self.run(call, move |this, _, window, cx| {
                    this.nag = false;
                    this.stop_forum_editing();
                    this.channel_page.load(channel, &this.session, window, cx);
                }, window, cx);
            }
        }
        cx.notify();
    }

    fn reset(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        self.error = None;
        self.nag = false;
        match self.section {
            Section::Overview => self.overview.load(guild, &self.session, window, cx),
            Section::Roles => self.roles.reset(guild, &self.session, window, cx),
            Section::AuditLog | Section::Bans | Section::ChannelInvites | Section::Members | Section::Invites | Section::Emoji | Section::Stickers | Section::Soundboard => {}
            Section::Widget => self.reset_widget(),
            Section::Template => {}
            Section::SafetySetup => self.reset_safety(),
            Section::BotProfile => self.reset_profile(window, cx),
            Section::Onboarding => self.reset_onboarding(),
            Section::WelcomeScreen => self.reset_welcome(window, cx),
            Section::AutoMod | Section::Integrations | Section::ChannelIntegrations => {}
            Section::ChannelOverview | Section::ChannelPermissions => {
                if let Some(channel) = self.channel {
                    self.stop_forum_editing();
                    self.channel_page.load(channel, &self.session, window, cx);
                }
            }
        }
        cx.notify();
    }

    /// Runs a request on the network runtime, then `done` on success; a
    /// failure shows in the page.
    pub(super) fn run<T: Send + 'static>(
        &mut self,
        call: botcord_core::session::ApiFuture<T>,
        done: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let task = botcord_core::session::runtime().spawn(call);
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            this.update_in(cx, |this, window, cx| {
                this.saving = false;
                match result {
                    Ok(Ok(value)) => done(this, value, window, cx),
                    Ok(Err(error)) => this.error = Some(describe(&error).into()),
                    Err(_) => this.error = Some("Something went wrong.".into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Asks before running `run`.
    pub(super) fn ask(
        &mut self,
        title: impl Into<SharedString>,
        body: impl Into<SharedString>,
        button: impl Into<SharedString>,
        run: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        self.confirm = Some(Confirm { title: title.into(), body: body.into(), button: button.into(), run: Rc::new(run) });
    }

    fn leave(&mut self, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let name = self.guild_name(cx);
        self.ask(
            format!("Leave '{name}'"),
            format!("Are you sure you want to take BotCord's bot out of {name}? It won't be able to rejoin unless it's added again with an invite link."),
            "Leave Server",
            move |this, window, cx| {
                let Some(api) = this.session.read(cx).api() else { return };
                this.run(server_settings::leave_guild(&api, guild), |this, _, _, _| this.guild = None, window, cx);
            },
        );
    }

    /// The bot's name, for saying what it can and can't do.
    pub(super) fn bot_name(&self, cx: &App) -> String {
        match &self.session.read(cx).status {
            Status::Ready(user) => user.name.clone(),
            _ => "The bot".into(),
        }
    }

    fn guild_name(&self, cx: &App) -> SharedString {
        let model = self.session.read(cx);
        match (model.cache(), self.guild) {
            (Some(cache), Some(guild)) => guilds::guild(cache, guild).map(|guild| guild.name.into()).unwrap_or_default(),
            _ => SharedString::default(),
        }
    }

    /// A dropdown: shows `value`, and opens `items` under itself.
    pub(super) fn select<V: Into<SharedString>, F: Fn(&mut App) -> Vec<MenuItem> + 'static>(&self, id: &'static str, value: V, items: F, enabled: bool, cx: &App) -> impl IntoElement + use<V, F> {
        let c = cx.colors();
        let cell = self.selects.borrow_mut().entry(id).or_default().clone();
        let at = cell.clone();
        div()
            .id(id)
            .h(px(40.))
            .w_full()
            .px(px(12.))
            .rounded(px(8.))
            .bg(c.base)
            .border_1()
            .border_color(c.border)
            .flex()
            .items_center()
            .justify_between()
            .text_size(px(15.))
            .when(enabled, |this| {
                this.cursor_pointer().hover(move |style| style.border_color(rgb(0x3a3a43))).on_click(move |_, window, cx| {
                    let items = items(cx);
                    if let Some(bounds) = at.get() {
                        context_menu::open(items, bounds.bottom_left() + point(px(0.), px(4.)), window, cx);
                    }
                })
            })
            .when(!enabled, |this| this.opacity(0.5))
            .child(div().truncate().child(value.into()))
            .child(Icon::new(IconName::ChevronDown).size(px(16.)).text_color(c.text_muted))
            .child(canvas(move |bounds, _, _| cell.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0())
    }
}

/// An error as the pages show it.
pub(super) fn describe(error: &ApiError) -> String {
    match error {
        ApiError::Forbidden => "Discord says the bot doesn't have permission to do that.".into(),
        other => other.to_string(),
    }
}

impl Render for ServerSettings {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(guild) = self.guild else { return div().into_any_element() };
        if self.session.read(cx).cache().and_then(|cache| cache.guild(guild)).is_none() {
            return div().into_any_element();
        }
        let c = cx.colors();
        let nav = self.render_nav(cx).into_any_element();
        let page = self.render_page(guild, window, cx);
        let dialog = div()
            .id("server-settings-dialog")
            .relative()
            .size_full()
            .max_w(px(1440.))
            .max_h(px(1000.))
            .flex()
            .rounded(px(RADIUS))
            .border_1()
            .border_color(c.border)
            .shadow_2xl()
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(nav)
            .child(page)
            .children(self.confirm.as_ref().map(|confirm| self.render_confirm(confirm, cx)));

        div()
            .id("server-settings-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    if this.confirm.take().is_none() {
                        this.close(cx);
                    }
                    cx.notify();
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            .bg(hsla(0., 0., 0., 0.62))
            .px(px(40.))
            .py(px(32.))
            .flex()
            .items_center()
            .justify_center()
            .child(dialog)
            .into_any_element()
    }
}

impl ServerSettings {
    fn render_nav(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let mut items: Vec<AnyElement> = Vec::new();
        let in_channel = self.channel.is_some();
        // A thread only has its overview.
        let thread_groups: &[(Option<&str>, &[Section])] = &[(None, &[Section::ChannelOverview])];
        for (label, sections) in if self.in_thread(cx) { thread_groups } else if in_channel { CHANNEL_GROUPS } else { GROUPS } {
            if let Some(label) = label {
                items.push(group_label(label, cx).into_any_element());
            }
            for &section in *sections {
                let selected = self.section == section;
                let locked = !self.allowed(section, cx);
                items.push(
                    nav_button(SharedString::from(format!("server-settings-{}", section.title())), section.icon(), section.title(), if selected { c.text } else { c.text_muted }, c.hover)
                        .when(selected, |this| this.bg(c.selected))
                        .when(locked, |this| this.child(div().flex_1()).child(Icon::new(IconName::Lock).size(px(14.)).text_color(c.text_muted)))
                        .on_click(cx.listener(move |this, _, window, cx| this.go(section, window, cx)))
                        .into_any_element(),
                );
            }
        }
        let (name, kind) = if in_channel { self.channel_name_label(cx) } else { (self.guild_name(cx), "Server Settings".into()) };
        let thread = self.in_thread(cx);
        let can_delete = in_channel && self.channel_can(if thread { Permissions::MANAGE_THREADS } else { Permissions::MANAGE_CHANNELS }, cx);
        div()
            .id("server-settings-nav")
            .w(px(248.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .p(px(12.))
            .pt(px(20.))
            .bg(c.sidebar)
            .rounded_l(px(RADIUS) - px(1.))
            .overflow_y_scroll()
            .child(
                div()
                    .px(px(10.))
                    .pb(px(8.))
                    .flex()
                    .flex_col()
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).truncate().child(name))
                    .child(div().text_size(px(12.)).text_color(c.text_muted).child(kind)),
            )
            .children(items)
            .child(div().flex_1().min_h(px(16.)))
            .child(div().h(px(1.)).mx(px(10.)).my(px(8.)).bg(c.border))
            .map(|this| {
                if !in_channel {
                    this.child(nav_button("server-settings-leave", IconName::LogOut, "Leave Server", c.danger, c.hover).on_click(cx.listener(|this, _, _, cx| {
                        this.leave(cx);
                        cx.notify();
                    })))
                } else {
                    this.child(
                        nav_button("channel-settings-delete", IconName::Trash, if thread { "Delete Thread" } else { "Delete Channel" }, if can_delete { c.danger } else { c.text_muted }, c.hover)
                            .when(!can_delete, |this| this.opacity(0.5))
                            .when(can_delete, |this| {
                                this.on_click(cx.listener(|this, _, _, cx| {
                                    this.delete_channel(cx);
                                    cx.notify();
                                }))
                            }),
                    )
                }
            })
    }

    fn render_page(&mut self, guild: Id<GuildMarker>, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let allowed = self.allowed(self.section, cx);
        let section = self.section;
        // The role editor takes the whole page, with its own role list.
        let full_page = section == Section::Roles && self.roles.editing().is_some();
        let content = match section {
            Section::Overview => self.render_overview(guild, allowed, cx).into_any_element(),
            Section::Roles if full_page => self.render_role_editor(guild, window, cx).into_any_element(),
            Section::Roles => self.render_roles(guild, cx).into_any_element(),
            Section::AuditLog => self.render_audit_log(guild, allowed, cx).into_any_element(),
            Section::Bans => self.render_bans(allowed, cx).into_any_element(),
            Section::ChannelOverview => self.render_channel_overview(allowed, cx).into_any_element(),
            Section::ChannelPermissions => self.render_channel_permissions(guild, allowed, cx).into_any_element(),
            Section::ChannelInvites => self.render_channel_invites(guild, allowed, cx).into_any_element(),
            Section::Members => self.render_members(guild, cx).into_any_element(),
            Section::Invites => self.render_server_invites(guild, allowed, cx).into_any_element(),
            Section::Widget => self.render_widget(guild, allowed, cx).into_any_element(),
            Section::Template => self.render_template(guild, allowed, cx).into_any_element(),
            Section::Emoji => self.render_emoji(guild, allowed, cx).into_any_element(),
            Section::Stickers => self.render_stickers(guild, allowed, cx).into_any_element(),
            Section::Soundboard => self.render_sounds(guild, allowed, cx).into_any_element(),
            Section::SafetySetup => self.render_safety(guild, allowed, cx).into_any_element(),
            Section::AutoMod => self.render_automod(guild, allowed, cx).into_any_element(),
            Section::Integrations | Section::ChannelIntegrations => self.render_integrations(guild, allowed, cx).into_any_element(),
            Section::BotProfile => self.render_profile(guild, cx).into_any_element(),
            Section::Onboarding => self.render_onboarding(guild, allowed, cx).into_any_element(),
            Section::WelcomeScreen => self.render_welcome(guild, allowed, cx).into_any_element(),
        };
        let notice = (!allowed).then(|| {
            div()
                .mb(px(20.))
                .px(px(16.))
                .py(px(12.))
                .rounded(px(8.))
                .bg(c.sidebar)
                .flex()
                .items_center()
                .gap(px(10.))
                .text_size(px(14.))
                .text_color(c.text_muted)
                .child(Icon::new(IconName::Lock).size(px(16.)))
                .child(format!("The bot needs the {} permission to {} these.", section.needs_name(), if matches!(section, Section::AuditLog | Section::Bans | Section::ChannelInvites | Section::Invites | Section::Integrations | Section::ChannelIntegrations) { "see" } else { "change" }))
        });
        // The rule editor shows its own errors, next to what's wrong.
        let error = self.error.clone().filter(|_| !self.dirty(cx) && !(section == Section::AutoMod && self.safety_editing())).map(|error| error_banner(error, cx));
        let dirty = self.dirty(cx);

        div()
            .relative()
            .flex_1()
            .min_w_0()
            .h_full()
            .bg(c.chat)
            .rounded_r(px(RADIUS) - px(1.))
            .map(|this| {
                if full_page {
                    this.child(div().size_full().flex().flex_col().children(error).child(div().flex_1().min_h_0().child(content)))
                } else {
                    this.child(
                        div().id("server-settings-page").size_full().overflow_y_scroll().child(
                            div()
                                .max_w(px(if matches!(section, Section::Members | Section::Invites | Section::ChannelInvites) { 960. } else { 740. }))
                                .pt(px(28.))
                                .pb(px(96.))
                                .pl(px(40.))
                                .pr(px(64.))
                                .flex()
                                .flex_col()
                                .children(error)
                                .children(notice)
                                .child(content),
                        ),
                    )
                }
            })
            .child(
                div()
                    .id("server-settings-close")
                    .absolute()
                    .top(px(16.))
                    .right(px(16.))
                    .size(px(32.))
                    .rounded(px(8.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .text_color(c.text_muted)
                    .hover(move |style| style.bg(c.selected).text_color(c.text))
                    .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                    .child(Icon::new(IconName::X).size(px(18.))),
            )
            .when(dirty, |this| this.child(self.render_unsaved(full_page, cx)))
    }

    fn render_unsaved(&self, full_page: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let (text, bg): (SharedString, Hsla) = match (&self.error, self.nag) {
            (Some(error), _) => (error.clone(), rgb(0x3a1d21).into()),
            (None, true) => ("Careful, you have unsaved changes!".into(), rgb(0xda373c).into()),
            (None, false) => ("Careful, you have unsaved changes!".into(), c.base),
        };
        let saving = self.saving;
        div()
            .absolute()
            .left(px(if full_page { 244. } else { 40. }))
            .right(px(40.))
            .bottom(px(20.))
            .max_w(px(if full_page { 642. } else { 636. }))
            .rounded(px(8.))
            .bg(bg)
            .shadow_lg()
            .pl(px(16.))
            .pr(px(10.))
            .py(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .child(div().flex_1().text_size(px(15.)).font_weight(FontWeight::MEDIUM).child(text))
            .child(
                text_button("server-settings-reset", "Reset", c.text)
                    .on_click(cx.listener(|this, _, window, cx| this.reset(window, cx))),
            )
            .child(
                solid_button("server-settings-save", if saving { "Saving…" } else { "Save Changes" }, rgb(0x248046).into())
                    .when(saving, |this| this.opacity(0.6))
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
            )
    }

    fn render_confirm(&self, confirm: &Confirm, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let run = confirm.run.clone();
        div()
            .id("server-settings-confirm")
            .absolute()
            .inset_0()
            .rounded(px(RADIUS))
            .bg(hsla(0., 0., 0., 0.55))
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| {
                this.confirm = None;
                cx.stop_propagation();
                cx.notify();
            }))
            .flex()
            .items_center()
            .justify_center()
            .child(
                div()
                    .id("server-settings-confirm-card")
                    .w(px(440.))
                    .rounded(px(10.))
                    .bg(c.chat)
                    .border_1()
                    .border_color(c.border)
                    .shadow_2xl()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(
                        div()
                            .p(px(20.))
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child(confirm.title.clone()))
                            .child(div().text_size(px(15.)).text_color(c.text_muted).line_height(px(21.)).child(confirm.body.clone())),
                    )
                    .child(
                        div()
                            .p(px(16.))
                            .bg(c.sidebar)
                            .rounded_b(px(10.))
                            .flex()
                            .justify_end()
                            .gap(px(8.))
                            .child(text_button("server-settings-confirm-cancel", "Cancel", c.text).on_click(cx.listener(|this, _, _, cx| {
                                this.confirm = None;
                                cx.notify();
                            })))
                            .child(solid_button("server-settings-confirm-go", confirm.button.clone(), rgb(0xda373c).into()).on_click(cx.listener(move |this, _, window, cx| {
                                this.confirm = None;
                                run(this, window, cx);
                                cx.notify();
                            }))),
                    ),
            )
    }
}

fn group_label(text: &str, cx: &App) -> impl IntoElement {
    div()
        .px(px(10.))
        .pt(px(16.))
        .pb(px(6.))
        .text_size(px(12.))
        .font_weight(FontWeight::SEMIBOLD)
        .text_color(cx.colors().text_muted)
        .child(text.to_uppercase())
}

fn nav_button(id: impl Into<ElementId>, icon: IconName, text: &'static str, color: Hsla, hover: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .flex()
        .items_center()
        .gap(px(10.))
        .px(px(10.))
        .py(px(7.))
        .mb(px(2.))
        .rounded(px(6.))
        .cursor_pointer()
        .text_size(px(15.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(color)
        .hover(move |style| style.bg(hover))
        .child(Icon::new(icon).size(px(18.)))
        .child(text)
}

fn error_banner(error: SharedString, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .mb(px(20.))
        .px(px(16.))
        .py(px(12.))
        .rounded(px(8.))
        .bg(rgb(0x3a1d21))
        .flex()
        .items_center()
        .gap(px(10.))
        .text_size(px(14.))
        .text_color(c.danger)
        .child(Icon::new(IconName::CircleX).flex_none().size(px(16.)))
        .child(div().flex_1().min_w_0().child(error))
}

/// A filled button, like Save Changes.
pub(super) fn solid_button(id: impl Into<ElementId>, label: impl Into<SharedString>, color: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(32.))
        .px(px(16.))
        .flex_none()
        .rounded(px(4.))
        .bg(color)
        .text_color(white())
        .flex()
        .items_center()
        .justify_center()
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|style| style.opacity(0.88))
        .child(label.into())
}

/// A button that's only its label, like Reset.
pub(super) fn text_button(id: impl Into<ElementId>, label: impl Into<SharedString>, color: Hsla) -> Stateful<Div> {
    div()
        .id(id)
        .h(px(32.))
        .px(px(16.))
        .flex_none()
        .rounded(px(4.))
        .text_color(color)
        .flex()
        .items_center()
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(|style| style.underline())
        .child(label.into())
}

/// A field's name above it, like "SERVER NAME".
pub(super) fn label(text: &'static str, cx: &App) -> impl IntoElement {
    div()
        .mb(px(8.))
        .text_size(px(12.))
        .font_weight(FontWeight::BOLD)
        .text_color(cx.colors().text_muted)
        .child(text)
}

pub(super) fn divider(cx: &App) -> impl IntoElement {
    div().h(px(1.)).my(px(24.)).bg(cx.colors().border)
}

/// A line of text with a switch at its end, and a note under it.
pub(super) fn switch_row(id: impl Into<ElementId>, title: impl Into<SharedString>, note: Option<&'static str>, on: bool, enabled: bool, toggle: impl Fn(bool, &mut Window, &mut App) + 'static, cx: &App) -> impl IntoElement {
    use gpui_kit::component::{Disableable as _, switch::Switch};
    let c = cx.colors();
    let title = title.into();
    div()
        .flex()
        .items_start()
        .justify_between()
        .gap(px(24.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(4.))
                .child(div().text_size(px(15.)).font_weight(FontWeight::MEDIUM).child(title.clone()))
                .children(note.map(|note| div().text_size(px(14.)).text_color(c.text_muted).line_height(px(19.)).child(note))),
        )
        .child(
            Switch::new(id)
                .checked(on)
                .disabled(!enabled)
                .color(c.success)
                .accessibility_label(title)
                .on_click(move |checked, window, cx| toggle(*checked, window, cx)),
        )
}
