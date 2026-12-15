//! Roles: the list, highest first, and the editor with its Display,
//! Permissions and Manage Members tabs. The bot can only change roles below
//! its own highest one, and can only hand out permissions it has.

use botcord_core::{
    messages::avatar_url,
    server_settings::{self, PermissionInfo, Powers, ROLE_COLORS, ROLE_PERMISSIONS},
    session::Cache,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use serde_json::{Value, json};
use twilight_model::{
    guild::{Permissions, Role},
    id::{
        Id,
        marker::{GuildMarker, RoleMarker, UserMarker},
    },
};

use super::{ServerSettings, divider, label, solid_button, switch_row};
use crate::{
    session::SessionModel,
    theme::ActiveColors,
    ui::{avatar::Avatar, context_menu::{self, MenuItem}},
};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Tab {
    Display,
    Permissions,
    Members,
}

/// The role being edited, as the page shows it; the name is in its input.
#[derive(Clone, PartialEq, Eq)]
struct Draft {
    color: u32,
    hoist: bool,
    mentionable: bool,
    permissions: Permissions,
}

impl Draft {
    fn of(role: &Role) -> Self {
        Self { color: role.colors.primary_color, hoist: role.hoist, mentionable: role.mentionable, permissions: role.permissions }
    }
}

/// What's dragged when a role is moved in the list.
#[derive(Clone)]
struct DraggedRole {
    id: Id<RoleMarker>,
    name: SharedString,
    color: Hsla,
}

impl Render for DraggedRole {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        div()
            .px(px(12.))
            .py(px(8.))
            .rounded(px(6.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .flex()
            .items_center()
            .gap(px(8.))
            .text_size(px(15.))
            .child(Icon::new(IconName::Shield).size(px(18.)).text_color(self.color))
            .child(self.name.clone())
    }
}

pub(super) struct RolesPage {
    search: Entity<InputState>,
    editing: Option<Id<RoleMarker>>,
    tab: Tab,
    name: Entity<InputState>,
    hex: Entity<InputState>,
    permission_search: Entity<InputState>,
    member_search: Entity<InputState>,
    draft: Option<Draft>,
}

fn input(placeholder: &'static str, window: &mut Window, cx: &mut Context<ServerSettings>) -> Entity<InputState> {
    let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
    cx.subscribe(&state, |_, _, event: &InputEvent, cx| {
        if let InputEvent::Change = event {
            cx.notify();
        }
    })
    .detach();
    state
}

impl RolesPage {
    pub fn new(window: &mut Window, cx: &mut Context<ServerSettings>) -> Self {
        let hex = input("#000000", window, cx);
        // A color typed in takes the swatch's place.
        cx.subscribe(&hex, |this, input, event: &InputEvent, cx| {
            if let InputEvent::Change = event
                && let Some(color) = server_settings::parse_color(&input.read(cx).value())
                && let Some(draft) = this.roles.draft.as_mut()
            {
                draft.color = color;
                cx.notify();
            }
        })
        .detach();
        Self {
            search: input("Search Roles", window, cx),
            editing: None,
            tab: Tab::Display,
            name: input("Role name", window, cx),
            hex,
            permission_search: input("Search permissions", window, cx),
            member_search: input("Search members", window, cx),
            draft: None,
        }
    }

    pub fn editing(&self) -> Option<Id<RoleMarker>> {
        self.editing
    }

    pub fn close_editor(&mut self) {
        self.editing = None;
        self.draft = None;
    }

    fn role(&self, guild: Id<GuildMarker>, session: &Entity<SessionModel>, cx: &App) -> Option<Role> {
        let id = self.editing?;
        let cache = session.read(cx).cache()?;
        cache.role(id).map(|role| role.resource().clone()).filter(|_| cache.guild(guild).is_some())
    }

    pub fn dirty(&self, guild: Id<GuildMarker>, session: &Entity<SessionModel>, cx: &App) -> bool {
        self.changes(guild, session, cx).is_some_and(|changes| changes.as_object().is_some_and(|map| !map.is_empty()))
    }

    fn changes(&self, guild: Id<GuildMarker>, session: &Entity<SessionModel>, cx: &App) -> Option<Value> {
        let role = self.role(guild, session, cx)?;
        let draft = self.draft.as_ref()?;
        let mut changes = serde_json::Map::new();
        let name = self.name.read(cx).value().trim().to_owned();
        if role.id.cast() != guild && name != role.name {
            changes.insert("name".into(), json!(name));
        }
        // A plain color: any gradient the role had goes.
        if draft.color != role.colors.primary_color {
            changes.insert("colors".into(), json!({ "primary_color": draft.color, "secondary_color": null, "tertiary_color": null }));
        }
        if draft.hoist != role.hoist {
            changes.insert("hoist".into(), json!(draft.hoist));
        }
        if draft.mentionable != role.mentionable {
            changes.insert("mentionable".into(), json!(draft.mentionable));
        }
        if draft.permissions != role.permissions {
            changes.insert("permissions".into(), json!(draft.permissions.bits().to_string()));
        }
        Some(Value::Object(changes))
    }

    pub fn save(&self, guild: Id<GuildMarker>, session: &Entity<SessionModel>, cx: &App) -> Option<botcord_core::session::ApiFuture<Role>> {
        let changes = self.changes(guild, session, cx)?;
        if changes.get("name").and_then(Value::as_str).is_some_and(str::is_empty) {
            return None;
        }
        let api = session.read(cx).api()?;
        Some(server_settings::edit_role(&api, guild, self.editing?, changes))
    }

    /// After a save: what Discord sent back is what the page shows now.
    pub fn saved(&mut self, role: &Role) {
        self.draft = Some(Draft::of(role));
    }

    pub fn reset(&mut self, guild: Id<GuildMarker>, session: &Entity<SessionModel>, window: &mut Window, cx: &mut Context<ServerSettings>) {
        if let Some(role) = self.role(guild, session, cx) {
            self.load(&role, window, cx);
        }
    }

    fn load(&mut self, role: &Role, window: &mut Window, cx: &mut Context<ServerSettings>) {
        self.draft = Some(Draft::of(role));
        let name = role.name.clone();
        self.name.update(cx, |input, cx| input.set_value(name, window, cx));
        let hex = if role.colors.primary_color == 0 { String::new() } else { server_settings::color_hex(role.colors.primary_color) };
        self.hex.update(cx, |input, cx| input.set_value(hex, window, cx));
    }
}

/// A role's color to draw with; no color is the muted gray Discord uses.
fn role_color(role: &Role, cx: &App) -> Hsla {
    if role.colors.primary_color == 0 { cx.colors().text_muted } else { rgb(role.colors.primary_color).into() }
}

fn is_everyone(role: &Role, guild: Id<GuildMarker>) -> bool {
    role.id.cast() == guild
}

/// What a role belongs to, if it isn't a plain one.
fn role_tag(role: &Role) -> Option<&'static str> {
    let tags = role.tags.as_ref()?;
    Some(if tags.bot_id.is_some() {
        "Bot role"
    } else if tags.premium_subscriber {
        "Booster"
    } else if tags.integration_id.is_some() {
        "Integration"
    } else {
        return None;
    })
}

/// The members the cache has with `role`, by name.
fn members_with(cache: &Cache, guild: Id<GuildMarker>, role: Id<RoleMarker>) -> Vec<(Id<UserMarker>, String, String, Option<String>)> {
    let mut found: Vec<_> = cache
        .guild_members(guild)
        .map(|ids| ids.iter().copied().collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|user| {
            let member = cache.member(guild, user)?;
            if !member.roles().contains(&role) {
                return None;
            }
            let account = cache.user(user)?;
            let name = member.nick().map(str::to_owned).or_else(|| account.global_name.clone()).unwrap_or_else(|| account.name.clone());
            Some((user, name, account.name.clone(), Some(avatar_url(user, account.avatar, 64))))
        })
        .collect();
    found.sort_by_key(|(_, name, _, _)| name.to_lowercase());
    found
}

impl ServerSettings {
    fn open_role(&mut self, id: Id<RoleMarker>, tab: Tab, window: &mut Window, cx: &mut Context<Self>) {
        if self.dirty(cx) {
            self.nag = true;
            cx.notify();
            return;
        }
        self.roles.editing = Some(id);
        self.roles.tab = tab;
        self.roles.draft = None;
        self.error = None;
        self.nag = false;
        if let Some(role) = self.guild.and_then(|guild| self.roles.role(guild, &self.session, cx)) {
            self.roles.load(&role, window, cx);
        }
        self.roles.member_search.update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    fn create_role(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(guild), Some(api)) = (self.guild, self.session.read(cx).api()) else { return };
        self.run(server_settings::create_role(&api, guild, "new role"), |this, role, window, cx| this.open_role(role.id, Tab::Display, window, cx), window, cx);
    }

    fn delete_role(&mut self, role: &Role) {
        let Some(guild) = self.guild else { return };
        let id = role.id;
        self.ask(
            "Delete Role",
            format!("Are you sure you want to delete the role '{}'? This can't be undone.", role.name),
            "Delete",
            move |this, window, cx| {
                let Some(api) = this.session.read(cx).api() else { return };
                this.roles.close_editor();
                this.run(server_settings::delete_role(&api, guild, id), |_, _, _, _| {}, window, cx);
            },
        );
    }

    /// Drops `dragged` where `target` is, moving the roles between down.
    fn drop_role(&mut self, dragged: Id<RoleMarker>, target: Id<RoleMarker>, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(guild), Some(powers)) = (self.guild, self.powers(cx)) else { return };
        let Some(cache) = self.session.read(cx).cache().cloned() else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        let roles = server_settings::roles(&cache, guild);
        let mut order: Vec<Id<RoleMarker>> = roles.iter().filter(|role| !is_everyone(role, guild) && powers.can_edit_role(role, guild)).map(|role| role.id).collect();
        let (Some(from), Some(to)) = (order.iter().position(|id| *id == dragged), order.iter().position(|id| *id == target)) else { return };
        let moved = order.remove(from);
        order.insert(to, moved);
        let Some(positions) = server_settings::new_positions(&roles, &order, (!powers.owner).then_some(powers.top.0)) else {
            self.error = Some("Too many roles here share the same position, so they can't be put in order under the bot's highest role. Have the owner drag any role once in Discord, which renumbers them all, then try again.".into());
            cx.notify();
            return;
        };
        if positions.is_empty() {
            return;
        }
        self.run(server_settings::move_roles(&api, guild, &positions), |_, _, _, _| {}, window, cx);
    }

    fn change_draft(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Draft)) {
        if let Some(draft) = self.roles.draft.as_mut() {
            change(draft);
            self.error = None;
            cx.notify();
        }
    }

    fn role_menu(&self, role: &Role, editable: bool, cx: &mut Context<Self>) -> Vec<MenuItem> {
        let Some(guild) = self.guild else { return Vec::new() };
        let entity = cx.entity().downgrade();
        let mut items = Vec::new();
        if editable && self.roles.editing != Some(role.id) {
            let (id, edit) = (role.id, entity.clone());
            items.push(MenuItem::action("Edit Role", move |window, cx| {
                edit.update(cx, |this, cx| this.open_role(id, Tab::Display, window, cx)).ok();
            }).icon(IconName::Pencil));
        }
        if editable && !is_everyone(role, guild) && !role.managed {
            let (role, delete) = (role.clone(), entity);
            items.push(MenuItem::action("Delete Role", move |_, cx| {
                delete.update(cx, |this, cx| {
                    this.delete_role(&role);
                    cx.notify();
                }).ok();
            }).icon(IconName::Trash).danger());
            items.push(MenuItem::Separator);
        }
        items.push(MenuItem::copy("Copy Role ID", role.id.to_string()).icon(IconName::IdCard));
        items
    }

    pub(super) fn render_roles(&self, guild: Id<GuildMarker>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let model = self.session.read(cx);
        let (Some(cache), Some(powers)) = (model.cache().cloned(), self.powers(cx)) else { return div().into_any_element() };
        let bot_name = self.bot_name(cx);
        let roles = server_settings::roles(&cache, guild);
        let counts = server_settings::role_counts(&cache, guild);
        let query = self.roles.search.read(cx).value().trim().to_lowercase();
        let everyone = roles.iter().find(|role| is_everyone(role, guild)).cloned();
        let listed: Vec<&Role> = roles.iter().filter(|role| !is_everyone(role, guild)).collect();
        let can_create = powers.can(Permissions::MANAGE_ROLES);

        let mut rows: Vec<AnyElement> = Vec::new();
        let mut divided = false;
        for role in listed.iter().filter(|role| query.is_empty() || role.name.to_lowercase().contains(&query)) {
            let editable = powers.can_edit_role(role, guild);
            if editable && !divided && query.is_empty() {
                divided = true;
                rows.push(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .pt(px(14.))
                        .pb(px(6.))
                        .px(px(8.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(c.text_muted)
                        .child(div().w(px(16.)).h(px(1.)).bg(c.border))
                        .child(format!("Roles {bot_name} can manage, drag to reorder"))
                        .child(div().flex_1().h(px(1.)).bg(c.border))
                        .into_any_element(),
                );
            }
            rows.push(self.role_row(role, editable, counts.get(&role.id).copied().unwrap_or(0), cx).into_any_element());
        }
        if rows.is_empty() {
            rows.push(div().py(px(24.)).text_size(px(14.)).text_color(c.text_muted).child("No roles match your search.").into_any_element());
        }

        div()
            .flex()
            .flex_col()
            .child(div().mb(px(6.)).text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Roles"))
            .child(
                div()
                    .mb(px(20.))
                    .text_size(px(14.))
                    .text_color(c.text_muted)
                    .line_height(px(19.))
                    .child(format!("Use roles to group your server members and assign permissions. {bot_name} can only change roles below its own highest role.")),
            )
            .children(everyone.map(|everyone| {
                let id = everyone.id;
                div()
                    .id("roles-default-permissions")
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .px(px(16.))
                    .py(px(14.))
                    .rounded(px(8.))
                    .bg(c.sidebar)
                    .cursor_pointer()
                    .hover(move |style| style.bg(c.card))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_role(id, Tab::Permissions, window, cx)))
                    .child(div().size(px(40.)).flex_none().rounded_full().bg(c.selected).flex().items_center().justify_center().child(Icon::new(IconName::Users).size(px(20.)).text_color(c.text_muted)))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Default Permissions"))
                            .child(div().text_size(px(13.)).text_color(c.text_muted).child("@everyone • applies to all server members")),
                    )
                    .child(Icon::new(IconName::ChevronRight).size(px(18.)).text_color(c.text_muted))
            }))
            .child(
                div()
                    .mt(px(24.))
                    .mb(px(12.))
                    .flex()
                    .gap(px(12.))
                    .child(div().flex_1().child(Input::new(&self.roles.search).h(px(36.)).cleanable(true).prefix(Icon::new(IconName::Search).size(px(14.)).text_color(c.text_muted)).aria_label("Search Roles")))
                    .child(
                        solid_button("roles-create", "Create Role", c.accent)
                            .h(px(36.))
                            .when(!can_create, |this| this.opacity(0.5))
                            .when(can_create, |this| this.on_click(cx.listener(|this, _, window, cx| this.create_role(window, cx)))),
                    ),
            )
            .child(
                div()
                    .flex()
                    .px(px(8.))
                    .pb(px(8.))
                    .border_b_1()
                    .border_color(c.border)
                    .text_size(px(12.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c.text_muted)
                    .child(div().w(px(28.)))
                    .child(div().flex_1().child(format!("ROLES — {}", listed.len())))
                    .child(div().w(px(110.)).child("MEMBERS"))
                    .child(div().w(px(72.))),
            )
            .children(rows)
            .into_any_element()
    }

    fn role_row(&self, role: &Role, editable: bool, members: usize, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let id = role.id;
        let color = role_color(role, cx);
        let dragged = DraggedRole { id, name: role.name.clone().into(), color };
        let (menu_role, menu_entity) = (role.clone(), cx.entity().downgrade());
        let menu_bounds: super::Spot = Default::default();
        let at = menu_bounds.clone();
        div()
            .id(SharedString::from(format!("role-row-{id}")))
            .h(px(48.))
            .px(px(8.))
            .flex()
            .items_center()
            .border_b_1()
            .border_color(c.border)
            .rounded(px(4.))
            .text_size(px(15.))
            .when(!editable, |this| this.opacity(0.55))
            .when(editable, |this| {
                this.cursor_pointer()
                    .hover(move |style| style.bg(c.card))
                    .on_click(cx.listener(move |this, _, window, cx| this.open_role(id, Tab::Display, window, cx)))
                    .on_drag(dragged, |dragged, _, _, cx| cx.new(|_| dragged.clone()))
                    .drag_over::<DraggedRole>(move |style, _, _, _| style.border_t_2().border_color(c.accent))
                    .on_drop(cx.listener(move |this, dragged: &DraggedRole, window, cx| this.drop_role(dragged.id, id, window, cx)))
            })
            .child(
                div()
                    .w(px(28.))
                    .flex_none()
                    .text_color(c.text_muted)
                    .when(editable, |this| this.child(Icon::new(IconName::GripVertical).size(px(16.)))),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .child(Icon::new(IconName::Shield).size(px(20.)).text_color(color))
                    .child(div().truncate().font_weight(FontWeight::MEDIUM).child(role.name.clone()))
                    .children(role_tag(role).map(|tag| {
                        div().flex_none().px(px(6.)).py(px(1.)).rounded(px(4.)).bg(c.selected).text_size(px(11.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text_muted).child(tag)
                    })),
            )
            .child(
                div()
                    .w(px(110.))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(14.))
                    .text_color(c.text_muted)
                    .child(members.to_string())
                    .child(Icon::new(IconName::User).size(px(15.))),
            )
            .child(
                div()
                    .w(px(72.))
                    .flex()
                    .justify_end()
                    .gap(px(4.))
                    .map(|this| {
                        if editable {
                            this.child(round_button(SharedString::from(format!("role-edit-{id}")), IconName::Pencil, cx).on_click(cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.open_role(id, Tab::Display, window, cx);
                            })))
                        } else {
                            this.child(div().size(px(28.)).flex().items_center().justify_center().text_color(c.text_muted).child(Icon::new(IconName::Lock).size(px(15.))))
                        }
                    })
                    .child(
                        round_button(SharedString::from(format!("role-more-{id}")), IconName::Ellipsis, cx)
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                let Some(menu) = menu_entity.update(cx, |this, cx| this.role_menu(&menu_role, editable, cx)).ok() else { return };
                                if let Some(bounds) = at.get() {
                                    context_menu::open(menu, bounds.bottom_left(), window, cx);
                                }
                            })
                            .child(canvas(move |bounds, _, _| menu_bounds.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0()),
                    ),
            )
    }

    pub(super) fn render_role_editor(&mut self, guild: Id<GuildMarker>, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let Some(cache) = self.session.read(cx).cache().cloned() else { return div().into_any_element() };
        let Some(powers) = self.powers(cx) else { return div().into_any_element() };
        let Some(role) = self.roles.role(guild, &self.session, cx) else {
            return div().size_full().flex().items_center().justify_center().text_color(c.text_muted).child("Loading role…").into_any_element();
        };
        if self.roles.draft.is_none() {
            self.roles.load(&role, window, cx);
        }
        let editable = powers.can_edit_role(&role, guild);
        let everyone = is_everyone(&role, guild);
        if everyone {
            self.roles.tab = Tab::Permissions;
        }
        let roles = server_settings::roles(&cache, guild);
        let members = if everyone || role.managed { Vec::new() } else { members_with(&cache, guild, role.id) };

        // The role list beside the editor.
        let list = roles.iter().map(|other| {
            let id = other.id;
            let selected = other.id == role.id;
            let locked = !powers.can_edit_role(other, guild);
            let color = role_color(other, cx);
            div()
                .id(SharedString::from(format!("role-list-{id}")))
                .h(px(34.))
                .px(px(10.))
                .rounded(px(4.))
                .flex()
                .items_center()
                .gap(px(8.))
                .text_size(px(14.))
                .cursor_pointer()
                .text_color(if selected { c.text } else { c.text_muted })
                .when(selected, |this| this.bg(c.selected))
                .when(!selected, |this| this.hover(move |style| style.bg(c.hover).text_color(c.text)))
                .when(locked && !selected, |this| this.opacity(0.5))
                .on_click(cx.listener(move |this, _, window, cx| this.open_role(id, Tab::Display, window, cx)))
                .child(div().size(px(12.)).flex_none().rounded_full().bg(color))
                .child(div().flex_1().truncate().child(if is_everyone(other, guild) { "@everyone".to_owned() } else { other.name.clone() }))
                .when(locked, |this| this.child(Icon::new(IconName::Lock).size(px(13.))))
        });
        let side = div()
            .id("role-editor-list")
            .w(px(212.))
            .flex_none()
            .h_full()
            .px(px(10.))
            .pt(px(24.))
            .pb(px(16.))
            .border_r_1()
            .border_color(c.border)
            .overflow_y_scroll()
            .flex()
            .flex_col()
            .gap(px(2.))
            .child(
                div()
                    .id("role-editor-back")
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(10.))
                    .pb(px(12.))
                    .text_size(px(13.))
                    .font_weight(FontWeight::BOLD)
                    .text_color(c.text_muted)
                    .cursor_pointer()
                    .hover(move |style| style.text_color(c.text))
                    .on_click(cx.listener(|this, _, _, cx| {
                        if this.dirty(cx) {
                            this.nag = true;
                        } else {
                            this.roles.close_editor();
                            this.error = None;
                        }
                        cx.notify();
                    }))
                    .child(Icon::new(IconName::ChevronLeft).size(px(16.)))
                    .child("BACK"),
            )
            .children(list);

        let tab = self.roles.tab;
        let tab_button = |id: &'static str, text: String, which: Tab| {
            let selected = tab == which;
            div()
                .id(id)
                .pb(px(12.))
                .border_b_2()
                .border_color(if selected { c.link } else { transparent_black() })
                .text_size(px(15.))
                .font_weight(FontWeight::MEDIUM)
                .text_color(if selected { c.text } else { c.text_muted })
                .cursor_pointer()
                .hover(move |style| style.text_color(c.text))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.roles.tab = which;
                    cx.notify();
                }))
                .child(text)
        };
        let draft_color: Hsla = match self.roles.draft.as_ref().map(|draft| draft.color) {
            Some(0) | None => role_color(&role, cx),
            Some(color) => rgb(color).into(),
        };
        let title = if everyone { "@everyone".to_owned() } else { role.name.to_uppercase() };
        let (menu_role, menu_entity) = (role.clone(), cx.entity().downgrade());
        let more_bounds: super::Spot = Default::default();
        let at = more_bounds.clone();
        let header = div()
            .flex_none()
            .pt(px(24.))
            .pl(px(32.))
            .pr(px(64.))
            .max_w(px(756.))
            .child(
                div()
                    .mb(px(18.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .gap(px(6.))
                            .text_size(px(16.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(div().flex_none().child("EDIT ROLE —"))
                            .child(div().min_w_0().truncate().text_color(draft_color).child(title)),
                    )
                    .child(
                        round_button("role-editor-more", IconName::Ellipsis, cx)
                            .on_click(move |_, window, cx| {
                                let Some(menu) = menu_entity.update(cx, |this, cx| this.role_menu(&menu_role, editable, cx)).ok() else { return };
                                if let Some(bounds) = at.get() {
                                    context_menu::open(menu, bounds.bottom_left(), window, cx);
                                }
                            })
                            .child(canvas(move |bounds, _, _| more_bounds.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0()),
                    ),
            )
            .child(
                div()
                    .flex()
                    .gap(px(28.))
                    .border_b_1()
                    .border_color(c.border)
                    .when(!everyone, |this| this.child(tab_button("role-tab-display", "Display".into(), Tab::Display)))
                    .child(tab_button("role-tab-permissions", "Permissions".into(), Tab::Permissions))
                    .when(!everyone && !role.managed, |this| this.child(tab_button("role-tab-members", format!("Manage Members ({})", members.len()), Tab::Members))),
            );

        let body = match tab {
            Tab::Display => self.render_role_display(&role, editable, cx).into_any_element(),
            Tab::Permissions => self.render_role_permissions(&role, editable, &powers, cx).into_any_element(),
            Tab::Members => self.render_role_members(guild, &role, editable && powers.can(Permissions::MANAGE_ROLES), members, &cache, cx).into_any_element(),
        };

        div()
            .size_full()
            .flex()
            .child(side)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .flex()
                    .flex_col()
                    .child(header)
                    .child(div().id("role-editor-body").flex_1().min_h_0().overflow_y_scroll().pt(px(20.)).pb(px(96.)).pl(px(32.)).pr(px(64.)).child(div().max_w(px(660.)).child(body))),
            )
            .into_any_element()
    }

    fn render_role_display(&self, role: &Role, editable: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let Some(draft) = self.roles.draft.clone() else { return div().into_any_element() };
        let entity = cx.entity().downgrade();
        let swatch = |color: u32| {
            let selected = draft.color == color;
            let fill: Hsla = if color == 0 { rgb(0x99aab5).into() } else { rgb(color).into() };
            let entity = entity.clone();
            div()
                .id(SharedString::from(format!("role-color-{color:06x}")))
                .size(px(if color == 0 { 66. } else { 30. }))
                .when(color == 0, |this| this.h(px(66.)))
                .rounded(px(6.))
                .bg(fill)
                .border_2()
                .border_color(if selected { c.text } else { transparent_black() })
                .flex()
                .items_center()
                .justify_center()
                .when(selected, |this| this.child(Icon::new(IconName::Check).size(px(16.)).text_color(white())))
                .when(editable, |this| {
                    this.cursor_pointer().on_click(move |_, _, cx| {
                        entity.update(cx, |this, cx| this.change_draft(cx, |draft| draft.color = color)).ok();
                    })
                })
        };
        let (top, bottom) = ROLE_COLORS.split_at(10);
        let hoist_entity = entity.clone();
        let mention_entity = entity.clone();
        div()
            .flex()
            .flex_col()
            .child(label("ROLE NAME", cx))
            .child(Input::new(&self.roles.name).h(px(40.)).disabled(!editable).aria_label("Role name"))
            .when(role.managed, |this| {
                this.child(div().mt(px(8.)).text_size(px(13.)).text_color(c.text_muted).child("This role belongs to an app or integration, so it can't be deleted or given to members by hand."))
            })
            .child(divider(cx))
            .child(label("ROLE COLOR", cx))
            .child(div().mb(px(12.)).text_size(px(14.)).text_color(c.text_muted).child("Members use the color of the highest role they have on the roles list."))
            .child(
                div()
                    .flex()
                    .gap(px(16.))
                    .items_start()
                    .child(div().flex().flex_col().items_center().gap(px(4.)).child(swatch(0)).child(div().text_size(px(12.)).text_color(c.text_muted).child("Default")))
                    .child(
                        div()
                            .w(px(110.))
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child({
                                // Opens a picker, like Discord's custom color.
                                let (entity, hex, color) = (entity.clone(), self.roles.hex.clone(), draft.color);
                                div()
                                    .id("role-custom-color")
                                    .relative()
                                    .h(px(66.))
                                    .rounded(px(6.))
                                    .bg(if draft.color == 0 { rgb(0x99aab5) } else { rgb(draft.color) })
                                    .child(div().absolute().top(px(4.)).right(px(4.)).child(Icon::new(IconName::Pipette).size(px(14.)).text_color(white())))
                                    .when(editable, |this| {
                                        this.cursor_pointer().on_click(move |event, window, cx| {
                                            let (entity, hex) = (entity.clone(), hex.clone());
                                            crate::ui::color_picker::open(event.position() + point(px(0.), px(12.)), (color != 0).then_some(color), move |color, window, cx| {
                                                hex.update(cx, |hex, cx| hex.set_value(format!("#{color:06X}"), window, cx));
                                                entity.update(cx, |this, cx| this.change_draft(cx, |draft| draft.color = color)).ok();
                                            }, window, cx);
                                        })
                                    })
                            })
                            .child(Input::new(&self.roles.hex).h(px(28.)).disabled(!editable).aria_label("Custom color")),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(div().flex().gap(px(6.)).children(top.iter().map(|color| swatch(*color))))
                            .child(div().flex().gap(px(6.)).children(bottom.iter().map(|color| swatch(*color)))),
                    ),
            )
            .child(divider(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .opacity(0.5)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .child(div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child("ROLE ICON"))
                            .child(div().text_size(px(14.)).text_color(c.text_muted).child("Needs Boost Level 2, and bots can't boost a server.")),
                    )
                    .child(solid_button("role-icon", "Choose Image", c.selected).text_color(c.text_muted).cursor_default()),
            )
            .child(divider(cx))
            .child(switch_row("role-hoist", "Display role members separately from online members", None, draft.hoist, editable, move |on, _, cx| {
                hoist_entity.update(cx, |this, cx| this.change_draft(cx, |draft| draft.hoist = on)).ok();
            }, cx))
            .child(div().h(px(1.)).my(px(20.)).bg(c.border))
            .child(switch_row(
                "role-mentionable",
                "Allow anyone to @mention this role",
                Some("Members with \"Mention @everyone, @here, and All Roles\" permission will always be able to ping this role."),
                draft.mentionable,
                editable,
                move |on, _, cx| {
                    mention_entity.update(cx, |this, cx| this.change_draft(cx, |draft| draft.mentionable = on)).ok();
                },
                cx,
            ))
            .into_any_element()
    }

    fn render_role_permissions(&self, role: &Role, editable: bool, powers: &Powers, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let Some(draft) = self.roles.draft.clone() else { return div().into_any_element() };
        let query = self.roles.permission_search.read(cx).value().trim().to_lowercase();
        let entity = cx.entity().downgrade();
        let mut groups: Vec<AnyElement> = Vec::new();
        for (title, list) in ROLE_PERMISSIONS {
            let shown: Vec<&PermissionInfo> = list.iter().filter(|info| query.is_empty() || info.name.to_lowercase().contains(&query) || info.description.to_lowercase().contains(&query)).collect();
            if shown.is_empty() {
                continue;
            }
            let flags = shown.iter().fold(Permissions::empty(), |all, info| all | info.flag);
            let clear = entity.clone();
            groups.push(
                div()
                    .mt(px(20.))
                    .mb(px(4.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .child(div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child(title.to_uppercase()))
                    .when(editable && draft.permissions.intersects(flags), |this| {
                        this.child(
                            div()
                                .id(SharedString::from(format!("role-clear-{title}")))
                                .text_size(px(13.))
                                .text_color(c.link)
                                .cursor_pointer()
                                .hover(|style| style.underline())
                                .on_click(move |_, _, cx| {
                                    clear.update(cx, |this, cx| this.change_draft(cx, |draft| draft.permissions.remove(flags))).ok();
                                })
                                .child("Clear permissions"),
                        )
                    })
                    .into_any_element(),
            );
            for info in shown {
                let flag = info.flag;
                let on = draft.permissions.contains(flag);
                // Turning one off is always allowed; on, only if the bot has it.
                let locked = !on && !powers.can_grant(flag);
                let toggle = entity.clone();
                groups.push(
                    div()
                        .py(px(14.))
                        .border_b_1()
                        .border_color(c.border)
                        .child(switch_row(SharedString::from(format!("role-perm-{}", flag.bits())), info.name, Some(info.description), on, editable && !locked, move |on, _, cx| {
                            toggle.update(cx, |this, cx| this.change_draft(cx, |draft| draft.permissions.set(flag, on))).ok();
                        }, cx))
                        .when(locked && editable, |this| {
                            this.child(
                                div()
                                    .mt(px(8.))
                                    .flex()
                                    .items_center()
                                    .gap(px(6.))
                                    .text_size(px(13.))
                                    .text_color(rgb(0xf0b232))
                                    .child(Icon::new(IconName::Lock).size(px(14.)))
                                    .child("The bot doesn't have this permission, so it can't grant it."),
                            )
                        })
                        .when(flag == Permissions::ADMINISTRATOR && on, |this| {
                            this.child(div().mt(px(8.)).text_size(px(13.)).text_color(c.danger).child("Members with this role can do anything, whatever their channel permissions say."))
                        })
                        .into_any_element(),
                );
            }
        }
        if groups.is_empty() {
            groups.push(div().py(px(24.)).text_size(px(14.)).text_color(c.text_muted).child("No permissions match your search.").into_any_element());
        }
        div()
            .flex()
            .flex_col()
            .when(is_everyone(role, self.guild.unwrap_or(role.id.cast())), |this| {
                this.child(div().mb(px(16.)).text_size(px(14.)).text_color(c.text_muted).child("These are what every member can do, unless a role or a channel says otherwise."))
            })
            .child(Input::new(&self.roles.permission_search).h(px(36.)).cleanable(true).prefix(Icon::new(IconName::Search).size(px(14.)).text_color(c.text_muted)).aria_label("Search permissions"))
            .children(groups)
            .into_any_element()
    }

    fn render_role_members(
        &self,
        guild: Id<GuildMarker>,
        role: &Role,
        can_assign: bool,
        members: Vec<(Id<UserMarker>, String, String, Option<String>)>,
        cache: &Cache,
        cx: &mut Context<Self>,
    ) -> impl IntoElement + use<> {
        let c = cx.colors();
        let query = self.roles.member_search.read(cx).value().trim().to_lowercase();
        let role_id = role.id;
        // Typing finds people without the role, to add.
        let candidates: Vec<(Id<UserMarker>, String, String, Option<String>)> = if query.is_empty() || !can_assign {
            Vec::new()
        } else {
            let mut found: Vec<_> = cache
                .guild_members(guild)
                .map(|ids| ids.iter().copied().collect::<Vec<_>>())
                .unwrap_or_default()
                .into_iter()
                .filter_map(|user| {
                    let member = cache.member(guild, user)?;
                    if member.roles().contains(&role_id) {
                        return None;
                    }
                    let account = cache.user(user)?;
                    let name = member.nick().map(str::to_owned).or_else(|| account.global_name.clone()).unwrap_or_else(|| account.name.clone());
                    (name.to_lowercase().contains(&query) || account.name.to_lowercase().contains(&query)).then(|| (user, name, account.name.clone(), Some(avatar_url(user, account.avatar, 64))))
                })
                .collect();
            found.sort_by_key(|(_, name, _, _)| name.to_lowercase());
            found.truncate(8);
            found
        };
        let shown: Vec<_> = members.iter().filter(|(_, name, username, _)| query.is_empty() || name.to_lowercase().contains(&query) || username.to_lowercase().contains(&query)).cloned().collect();
        let row = |(user, name, username, avatar): (Id<UserMarker>, String, String, Option<String>), add: bool, cx: &mut Context<Self>| {
            div()
                .id(SharedString::from(format!("role-member-{add}-{user}")))
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(8.))
                .py(px(8.))
                .rounded(px(6.))
                .hover(move |style| style.bg(c.card))
                .child(Avatar::new(avatar.unwrap_or_default(), name.clone(), user.get()).size(px(32.)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .flex()
                        .items_baseline()
                        .gap(px(8.))
                        .child(div().truncate().text_size(px(15.)).font_weight(FontWeight::MEDIUM).child(name))
                        .child(div().truncate().text_size(px(13.)).text_color(c.text_muted).child(username)),
                )
                .when(can_assign, |this| {
                    this.child(
                        round_button(SharedString::from(format!("role-member-action-{add}-{user}")), if add { IconName::Plus } else { IconName::X }, cx).on_click(cx.listener(move |this, _, window, cx| {
                            let Some(api) = this.session.read(cx).api() else { return };
                            let call = if add { api.add_role(guild, user, role_id) } else { api.remove_role(guild, user, role_id) };
                            this.run(call, |_, _, _, _| {}, window, cx);
                        })),
                    )
                })
        };
        let added: Vec<AnyElement> = candidates.into_iter().map(|member| row(member, true, cx).into_any_element()).collect();
        let listed: Vec<AnyElement> = shown.into_iter().map(|member| row(member, false, cx).into_any_element()).collect();
        let empty = listed.is_empty();
        div()
            .flex()
            .flex_col()
            .child(Input::new(&self.roles.member_search).h(px(36.)).cleanable(true).prefix(Icon::new(IconName::Search).size(px(14.)).text_color(c.text_muted)).aria_label("Search members"))
            .when(!can_assign, |this| {
                this.child(div().mt(px(12.)).text_size(px(13.)).text_color(c.text_muted).child("The bot can't give out or take away this role."))
            })
            .when(!added.is_empty(), |this| {
                this.child(div().mt(px(16.)).mb(px(4.)).text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child("ADD MEMBERS")).children(added)
            })
            .child(div().mt(px(16.)).mb(px(4.)).text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child("MEMBERS WITH THIS ROLE"))
            .children(listed)
            .when(empty, |this| {
                this.child(div().py(px(16.)).text_size(px(14.)).text_color(c.text_muted).child(if query.is_empty() { "No one has this role yet. Search for people to add." } else { "No one with this role matches your search." }))
            })
            .into_any_element()
    }
}

fn round_button(id: impl Into<ElementId>, icon: IconName, cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id(id)
        .relative()
        .size(px(28.))
        .flex_none()
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .text_color(c.text_muted)
        .cursor_pointer()
        .hover(move |style| style.bg(c.selected).text_color(c.text))
        .child(Icon::new(icon).size(px(16.)))
}
