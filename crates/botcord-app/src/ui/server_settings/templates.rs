//! The Server Template page, and pausing invites and DMs on the Invites
//! page.

use botcord_core::templates::{self, DESCRIPTION_MAX, NAME_MAX, PAUSE_HOURS, Template};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::id::{Id, marker::GuildMarker};

use super::{ServerSettings, divider, label, solid_button};
use crate::{theme::ActiveColors, ui::context_menu::MenuItem};

pub(super) struct TemplatePage {
    name: Entity<InputState>,
    description: Entity<InputState>,
    /// None until they come in.
    list: Option<Vec<Template>>,
}

impl TemplatePage {
    pub fn new(window: &mut Window, cx: &mut Context<ServerSettings>) -> Self {
        let make = |placeholder: &'static str, window: &mut Window, cx: &mut Context<ServerSettings>| {
            let state = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
            cx.subscribe(&state, |_, _, event: &InputEvent, cx| {
                if let InputEvent::Change = event {
                    cx.notify();
                }
            })
            .detach();
            state
        };
        Self { name: make("Template title", window, cx), description: make("What is this template for? (optional)", window, cx), list: None }
    }
}

/// A local time like "Dec 16, 3:04 PM".
fn when(at: jiff::Timestamp) -> String {
    at.to_zoned(jiff::tz::TimeZone::system()).strftime("%b %-d, %-I:%M %p").to_string()
}

impl ServerSettings {
    pub(super) fn load_templates(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        self.template.list = None;
        if !self.allowed(super::Section::Template, cx) {
            return;
        }
        self.run(templates::templates(&api, guild), |this, list, window, cx| this.show_templates(list, window, cx), window, cx);
    }

    fn show_templates(&mut self, list: Vec<Template>, window: &mut Window, cx: &mut Context<Self>) {
        let (name, description) = list.first().map(|template| (template.name.clone(), template.description.clone().unwrap_or_default())).unwrap_or_default();
        self.template.name.update(cx, |input, cx| input.set_value(name, window, cx));
        self.template.description.update(cx, |input, cx| input.set_value(description, window, cx));
        self.template.list = Some(list);
    }

    fn typed_template(&self, cx: &App) -> Result<(String, String), &'static str> {
        let name = self.template.name.read(cx).value().trim().to_owned();
        let description = self.template.description.read(cx).value().trim().to_owned();
        if name.is_empty() {
            return Err("The template needs a title.");
        }
        if name.chars().count() > NAME_MAX {
            return Err("The title can be at most 100 characters.");
        }
        if description.chars().count() > DESCRIPTION_MAX {
            return Err("The description can be at most 120 characters.");
        }
        Ok((name, description))
    }

    /// Makes the template, or saves its title and description.
    fn save_template(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        let (name, description) = match self.typed_template(cx) {
            Ok(typed) => typed,
            Err(problem) => {
                self.error = Some(problem.into());
                cx.notify();
                return;
            }
        };
        let call = match self.template.list.as_ref().and_then(|list| list.first()) {
            Some(template) => templates::edit_template(&api, guild, &template.code, &name, &description),
            None => templates::create_template(&api, guild, &name, &description),
        };
        self.saving = true;
        self.error = None;
        self.run(call, |this, template, window, cx| this.show_templates(vec![template], window, cx), window, cx);
        cx.notify();
    }

    fn sync_template(&mut self, code: String, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        self.saving = true;
        self.run(templates::sync_template(&api, guild, &code), |this, template, window, cx| this.show_templates(vec![template], window, cx), window, cx);
        cx.notify();
    }

    fn delete_template(&mut self, code: String, cx: &mut Context<Self>) {
        self.ask("Delete Template", "Are you sure you want to delete this template? Its link stops working and people can't make servers from it anymore.", "Delete Template", move |this, window, cx| {
            let Some(guild) = this.guild else { return };
            let Some(api) = this.session.read(cx).api() else { return };
            this.run(templates::delete_template(&api, guild, &code), |this, _, window, cx| this.show_templates(Vec::new(), window, cx), window, cx);
        });
        cx.notify();
    }

    pub(super) fn render_template(&self, _guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let loading = allowed && self.template.list.is_none();
        let template = self.template.list.as_ref().and_then(|list| list.first()).cloned();
        let counter = |input: &Entity<InputState>, most: usize, cx: &App| {
            let count = input.read(cx).value().chars().count();
            div().mt(px(6.)).text_size(px(12.)).text_color(if count > most { c.danger } else { c.text_muted }).child(format!("{count} / {most}"))
        };
        let changed = template.as_ref().is_some_and(|template| {
            self.template.name.read(cx).value().trim() != template.name || self.template.description.read(cx).value().trim() != template.description.clone().unwrap_or_default()
        });

        let link = template.as_ref().map(|template| {
            let (url, code) = (template.link(), template.code.clone());
            let copied = url.clone();
            let updated = template.updated_at.as_deref().and_then(|at| at.parse::<jiff::Timestamp>().ok()).map(when);
            let dirty = template.is_dirty == Some(true);
            div()
                .flex()
                .flex_col()
                .child(label("TEMPLATE LINK", cx))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .p(px(4.))
                        .pl(px(12.))
                        .rounded(px(8.))
                        .bg(c.base)
                        .child(div().flex_1().min_w_0().truncate().text_size(px(15.)).child(url))
                        .child(solid_button("template-copy", "Copy", c.accent).on_click(cx.listener(move |_, _, _, cx| cx.write_to_clipboard(ClipboardItem::new_string(copied.clone()))))),
                )
                .child(
                    div()
                        .mt(px(8.))
                        .text_size(px(14.))
                        .text_color(c.text_muted)
                        .child(format!("Used {} time{}.{}", template.usage_count, if template.usage_count == 1 { "" } else { "s" }, updated.map(|at| format!(" Last synced {at}.")).unwrap_or_default())),
                )
                .when(dirty, |this| {
                    this.child(
                        div()
                            .mt(px(12.))
                            .px(px(12.))
                            .py(px(10.))
                            .rounded(px(8.))
                            .bg(c.sidebar)
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .child(Icon::new(IconName::TriangleAlert).size(px(16.)).text_color(c.warning))
                            .child(div().flex_1().text_size(px(14.)).child("The server changed since this template was last synced.")),
                    )
                })
                .when(allowed, |this| {
                    let sync_code = code.clone();
                    this.child(
                        div()
                            .mt(px(16.))
                            .flex()
                            .gap(px(8.))
                            .child(solid_button("template-sync", "Sync Template", c.accent).on_click(cx.listener(move |this, _, window, cx| this.sync_template(sync_code.clone(), window, cx))))
                            .child(solid_button("template-delete", "Delete Template", c.danger).on_click(cx.listener(move |this, _, _, cx| this.delete_template(code.clone(), cx)))),
                    )
                })
        });

        let save_label = if template.is_some() { "Save Changes" } else { "Generate Template" };
        let can_save = allowed && (template.is_none() || changed) && !self.saving;
        div()
            .flex()
            .flex_col()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).mb(px(8.)).child("Server Template"))
            .child(div().mb(px(20.)).text_size(px(14.)).text_color(c.text_muted).child(
                "A template copies this server's channels, roles, permissions and settings, without its members or messages. Anyone with the link can start a new server from it.",
            ))
            .when(loading, |this| this.child(div().py(px(20.)).text_size(px(14.)).text_color(c.text_muted).child("Loading…")))
            .when(!loading, |this| {
                this.children(link)
                    .when(template.is_some(), |this| this.child(divider(cx)))
                    .child(label("TEMPLATE TITLE", cx))
                    .child(Input::new(&self.template.name).h(px(40.)).disabled(!allowed).aria_label("Template title"))
                    .child(counter(&self.template.name, NAME_MAX, cx))
                    .child(div().mt(px(16.)).child(label("TEMPLATE DESCRIPTION", cx)))
                    .child(Input::new(&self.template.description).h(px(40.)).disabled(!allowed).aria_label("Template description"))
                    .child(counter(&self.template.description, DESCRIPTION_MAX, cx))
                    .child(
                        div().mt(px(16.)).flex().child(
                            solid_button("template-save", save_label, c.accent)
                                .when(!can_save, |this| this.opacity(0.5))
                                .when(can_save, |this| this.on_click(cx.listener(|this, _, window, cx| this.save_template(window, cx)))),
                        ),
                    )
            })
    }

    pub(super) fn load_incidents(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        self.incidents = None;
        self.run(templates::incidents(&api, guild), |this, incidents, _, _| this.incidents = Some(incidents), window, cx);
    }

    fn set_paused(&mut self, invites: Option<Option<i64>>, dms: Option<Option<i64>>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        let now = self.incidents.clone().unwrap_or_default();
        // Both go together; what isn't changing keeps its time.
        let keep = |until: Option<jiff::Timestamp>| until.map(|until| until.strftime("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string());
        let invites_until = match invites {
            Some(hours) => hours.map(templates::hours_from_now),
            None => keep(now.invites_paused()),
        };
        let dms_until = match dms {
            Some(hours) => hours.map(templates::hours_from_now),
            None => keep(now.dms_paused()),
        };
        self.saving = true;
        self.run(templates::set_incidents(&api, guild, invites_until, dms_until), |this, incidents, _, _| this.incidents = Some(incidents), window, cx);
        cx.notify();
    }

    /// "Pause Invites" and "Pause DMs" at the top of the Invites page.
    pub(super) fn render_pauses(&self, allowed: bool, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let Some(incidents) = self.incidents.clone() else { return div().into_any_element() };
        let entity = cx.entity().downgrade();
        let row = |id: &'static str, title: &'static str, note: &'static str, until: Option<jiff::Timestamp>, invites: bool, cx: &mut Context<Self>| {
            let action = match until {
                Some(_) => solid_button(SharedString::from(format!("{id}-resume")), "Resume", c.accent)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if invites { this.set_paused(Some(None), None, window, cx) } else { this.set_paused(None, Some(None), window, cx) }
                    }))
                    .into_any_element(),
                None => {
                    let entity = entity.clone();
                    self.select(
                        id,
                        "Pause for…",
                        move |_| {
                            PAUSE_HOURS
                                .iter()
                                .map(|(hours, name)| {
                                    let (hours, entity) = (*hours, entity.clone());
                                    MenuItem::action(*name, move |window, cx| {
                                        entity
                                            .update(cx, |this, cx| {
                                                if invites { this.set_paused(Some(Some(hours)), None, window, cx) } else { this.set_paused(None, Some(Some(hours)), window, cx) }
                                            })
                                            .ok();
                                    })
                                })
                                .collect()
                        },
                        allowed,
                        cx,
                    )
                    .into_any_element()
                }
            };
            div()
                .flex()
                .items_center()
                .gap(px(12.))
                .child(Icon::new(if until.is_some() { IconName::CirclePause } else { IconName::CircleCheck }).size(px(20.)).text_color(if until.is_some() { c.warning } else { c.success }))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_size(px(15.)).font_weight(FontWeight::MEDIUM).child(match until {
                            Some(at) => format!("{title} paused until {}", when(at)),
                            None => format!("{title} are on"),
                        }))
                        .child(div().text_size(px(13.)).text_color(c.text_muted).child(note)),
                )
                .child(div().w(px(140.)).flex_none().child(action))
        };
        let invites = row("pause-invites", "Invites", "While paused, nobody new can join with an invite.", incidents.invites_paused(), true, cx);
        let dms = row("pause-dms", "DMs", "While paused, members who aren't friends or moderators can't DM each other.", incidents.dms_paused(), false, cx);
        div()
            .mb(px(24.))
            .p(px(16.))
            .rounded(px(8.))
            .bg(c.sidebar)
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child("SECURITY ACTIONS"))
            .child(invites)
            .child(dms)
            .when(!allowed, |this| this.opacity(0.6))
            .into_any_element()
    }
}
