//! Integrations: the server's webhooks, and the apps added to it.

use botcord_core::{
    integrations::{self, Integration, Webhook},
    messages,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use jiff::tz::TimeZone;
use twilight_model::{
    guild::Permissions,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker},
    },
};

use super::{ServerSettings, label, safety::text_channels, solid_button, text_button};
use crate::{theme::ActiveColors, ui::context_menu::MenuItem};

pub(super) struct IntegrationsPage {
    webhooks: Option<Vec<Webhook>>,
    apps: Option<Vec<Integration>>,
    /// The webhook shown open.
    open: Option<String>,
    name: Entity<InputState>,
    /// The webhook whose URL was just copied.
    copied: Option<String>,
    /// The webhook getting a new picture.
    uploading: Option<String>,
    /// Pictures just uploaded, shown before the CDN has them.
    uploaded: std::collections::HashMap<String, std::sync::Arc<Image>>,
}

/// The biggest picture Discord takes for a webhook.
const AVATAR_MAX_BYTES: usize = 8 * 1024 * 1024;

impl IntegrationsPage {
    pub fn new(window: &mut Window, cx: &mut Context<ServerSettings>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&name, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } | InputEvent::Blur => this.rename_webhook(window, cx),
            _ => {}
        })
        .detach();
        Self { webhooks: None, apps: None, open: None, name, copied: None, uploading: None, uploaded: Default::default() }
    }

    pub fn clear(&mut self) {
        self.webhooks = None;
        self.apps = None;
        self.open = None;
        self.copied = None;
    }
}

impl ServerSettings {
    pub(super) fn load_integrations(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(guild), Some(api)) = (self.guild, self.session.read(cx).api()) else { return };
        self.integrations.clear();
        // A channel's settings show its own webhooks, which its overwrites may allow.
        if let Some(channel) = self.channel {
            if self.channel_can(Permissions::MANAGE_WEBHOOKS, cx) {
                self.run(integrations::channel_webhooks(&api, channel), |this, mut hooks, _, _| {
                    hooks.sort_by_key(|hook| hook.id.parse::<u64>().unwrap_or(0));
                    this.integrations.webhooks = Some(hooks);
                }, window, cx);
            }
            return;
        }
        let can_hooks = self.powers(cx).is_some_and(|powers| powers.can(Permissions::MANAGE_WEBHOOKS));
        if can_hooks {
            self.run(integrations::webhooks(&api, guild), |this, mut hooks, _, _| {
                hooks.sort_by_key(|hook| hook.id.parse::<u64>().unwrap_or(0));
                this.integrations.webhooks = Some(hooks);
            }, window, cx);
        }
        if self.powers(cx).is_some_and(|powers| powers.can(Permissions::MANAGE_GUILD)) {
            self.run(integrations::integrations(&api, guild), |this, apps, _, _| this.integrations.apps = Some(apps), window, cx);
        }
    }

    fn open_webhook(&mut self, hook: &Webhook, window: &mut Window, cx: &mut Context<Self>) {
        if self.integrations.open.as_deref() == Some(&hook.id) {
            self.integrations.open = None;
        } else {
            self.integrations.open = Some(hook.id.clone());
            let name = hook.name().to_owned();
            self.integrations.name.update(cx, |input, cx| input.set_value(name, window, cx));
        }
        cx.notify();
    }

    fn rename_webhook(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(api) = self.session.read(cx).api() else { return };
        let Some(id) = self.integrations.open.clone() else { return };
        let typed = self.integrations.name.read(cx).value().trim().to_owned();
        let Some(hook) = self.integrations.webhooks.as_ref().and_then(|hooks| hooks.iter().find(|hook| hook.id == id)) else { return };
        if typed.is_empty() || hook.name.as_deref() == Some(typed.as_str()) {
            return;
        }
        if typed.eq_ignore_ascii_case("clyde") || typed.to_lowercase().contains("discord") {
            self.error = Some("Discord doesn't allow webhook names with \"clyde\" or \"discord\" in them.".into());
            cx.notify();
            return;
        }
        self.run(integrations::rename_webhook(&api, &id, &typed), |this, hook, _, _| this.replace_webhook(hook), window, cx);
    }

    fn replace_webhook(&mut self, hook: Webhook) {
        if let Some(known) = self.integrations.webhooks.as_mut().and_then(|hooks| hooks.iter_mut().find(|known| known.id == hook.id)) {
            // A webhook from an edit has no token in some answers; keep the one we had.
            let token = known.token.take();
            *known = Webhook { token: hook.token.clone().or(token), ..hook };
        }
    }

    fn create_webhook(&mut self, guild: Id<GuildMarker>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(api) = self.session.read(cx).api() else { return };
        let channel = match self.channel.or_else(|| text_channels(self, guild, cx).first().map(|(id, _)| *id)) {
            Some(channel) => channel,
            None => {
                self.error = Some("The server needs a text channel for a webhook to post in.".into());
                cx.notify();
                return;
            }
        };
        let name = integrations::new_name(self.integrations.webhooks.as_deref().unwrap_or_default());
        self.run(integrations::create_webhook(&api, channel, &name), |this, hook, window, cx| {
            let opened = hook.clone();
            if let Some(hooks) = this.integrations.webhooks.as_mut() {
                hooks.push(hook);
            }
            this.integrations.open = None;
            this.open_webhook(&opened, window, cx);
        }, window, cx);
    }

    fn move_webhook(&mut self, id: String, channel: Id<ChannelMarker>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(api) = self.session.read(cx).api() else { return };
        self.run(integrations::move_webhook(&api, &id, channel), |this, hook, _, _| this.replace_webhook(hook), window, cx);
    }

    /// Picks a picture for the webhook and puts it on.
    fn upload_webhook_avatar(&mut self, id: String, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Webhook Avatar".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let file_name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let read = cx.background_spawn(async move { std::fs::read(&path) }).await;
            this.update(cx, |this, cx| {
                let lower = file_name.to_lowercase();
                let checked = match read {
                    Err(error) => Err(format!("Couldn't read that file: {error}")),
                    Ok(_) if ![".png", ".jpg", ".jpeg", ".gif", ".webp"].iter().any(|ext| lower.ends_with(ext)) => Err("That file type can't be used. Use PNG, JPG, GIF or WEBP.".to_owned()),
                    Ok(bytes) if bytes.len() > AVATAR_MAX_BYTES => Err(format!("That picture is too big. The limit is {} MB.", AVATAR_MAX_BYTES / 1024 / 1024)),
                    Ok(bytes) => Ok(bytes),
                };
                match checked {
                    Ok(bytes) => this.set_webhook_avatar(id, Some((bytes, file_name)), cx),
                    Err(error) => {
                        this.error = Some(error.into());
                        cx.notify();
                    }
                }
            })
            .ok();
        })
        .detach();
    }

    fn set_webhook_avatar(&mut self, id: String, image: Option<(Vec<u8>, String)>, cx: &mut Context<Self>) {
        let Some(api) = self.session.read(cx).api() else { return };
        let call = integrations::set_webhook_avatar(&api, &id, image.as_ref().map(|(bytes, name)| (bytes.as_slice(), name.as_str())));
        let picture = image.and_then(|(bytes, name)| crate::ui::uploads::picture_format(&name).map(|format| std::sync::Arc::new(Image::from_bytes(format, bytes))));
        self.integrations.uploading = Some(id);
        self.error = None;
        // The window isn't at hand after a file prompt, so this runs like `run`.
        let task = botcord_core::session::runtime().spawn(call);
        cx.spawn(async move |this, cx| {
            let result = task.await;
            this.update(cx, |this, cx| {
                this.integrations.uploading = None;
                match result {
                    Ok(Ok(hook)) => {
                        match picture {
                            Some(picture) => drop(this.integrations.uploaded.insert(hook.id.clone(), picture)),
                            None => drop(this.integrations.uploaded.remove(&hook.id)),
                        }
                        this.replace_webhook(hook);
                    }
                    Ok(Err(error)) => this.error = Some(super::describe(&error).into()),
                    Err(_) => this.error = Some("Something went wrong.".into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn delete_webhook(&mut self, id: String, name: String) {
        self.ask("Delete Webhook", format!("Are you sure you want to delete {name}? Anything that posts with it will stop working."), "Delete", move |this, window, cx| {
            let Some(api) = this.session.read(cx).api() else { return };
            let id = id.clone();
            this.run(integrations::delete_webhook(&api, &id), move |this, _, _, _| {
                if let Some(hooks) = this.integrations.webhooks.as_mut() {
                    hooks.retain(|hook| hook.id != id);
                }
            }, window, cx);
        });
    }

    pub(super) fn render_integrations(&self, guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let tz = TimeZone::system();
        let channels = text_channels(self, guild, cx);
        let can_guild = self.powers(cx).is_some_and(|powers| powers.can(Permissions::MANAGE_GUILD));
        let hooks = self.integrations.webhooks.clone();
        let count = hooks.as_ref().map(|hooks| match hooks.len() {
            1 => "1 webhook".to_owned(),
            n => format!("{n} webhooks"),
        });
        let rows: Vec<AnyElement> = hooks.iter().flatten().map(|hook| self.webhook_row(hook, &channels, &tz, cx).into_any_element()).collect();
        let empty = hooks.as_ref().is_some_and(Vec::is_empty);
        let webhooks = div()
            .p(px(16.))
            .rounded(px(8.))
            .bg(c.sidebar)
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .child(div().size(px(40.)).rounded_full().bg(c.base).flex().items_center().justify_center().child(Icon::new(IconName::Webhook).size(px(20.)).text_color(c.text)))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Webhooks"))
                            .child(div().text_size(px(14.)).text_color(c.text_muted).child(count.unwrap_or_else(|| if allowed { "Loading…".into() } else { "Hidden".into() }))),
                    )
                    .child(
                        solid_button("webhook-new", "New Webhook", c.accent)
                            .when(!allowed || hooks.is_none(), |this| this.opacity(0.5))
                            .when(allowed && hooks.is_some(), |this| this.on_click(cx.listener(move |this, _, window, cx| this.create_webhook(guild, window, cx)))),
                    ),
            )
            .children(rows)
            .when(empty, |this| this.child(div().py(px(8.)).text_size(px(14.)).text_color(c.text_muted).child("No webhooks yet. They let other apps and services post messages here.")));
        let apps: Vec<AnyElement> = self
            .integrations
            .apps
            .iter()
            .flatten()
            .filter(|app| app.kind == "discord")
            .map(|app| {
                let icon = app.icon_url();
                let initial = app.name.chars().next().map(String::from).unwrap_or_default();
                div()
                    .px(px(12.))
                    .py(px(10.))
                    .rounded(px(8.))
                    .bg(c.base)
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .child(match icon {
                        Some(url) => img(url).size(px(32.)).rounded_full().into_any_element(),
                        None => div().size(px(32.)).rounded_full().bg(c.accent).flex().items_center().justify_center().text_size(px(14.)).text_color(white()).child(initial).into_any_element(),
                    })
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .child(div().text_size(px(15.)).font_weight(FontWeight::MEDIUM).truncate().child(app.application.as_ref().map(|app| app.name.clone()).unwrap_or_else(|| app.name.clone())))
                            .children(app.user.as_ref().map(|user| div().text_size(px(13.)).text_color(c.text_muted).child(format!("Added by {}", user.name())))),
                    )
                    .into_any_element()
            })
            .collect();
        let no_apps = self.integrations.apps.is_some() && apps.is_empty();
        if self.channel.is_some() {
            return div()
                .flex()
                .flex_col()
                .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).mb(px(8.)).child("Integrations"))
                .child(div().text_size(px(14.)).text_color(c.text_muted).mb(px(20.)).child("Webhooks that post in this channel."))
                .child(webhooks)
                .into_any_element();
        }
        div()
            .flex()
            .flex_col()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).mb(px(8.)).child("Integrations"))
            .child(div().text_size(px(14.)).text_color(c.text_muted).mb(px(20.)).child("Webhooks and apps that can post in this server."))
            .child(webhooks)
            .child(div().h(px(28.)))
            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).mb(px(12.)).child("Bots and Apps"))
            .child(div().flex().flex_col().gap(px(8.)).children(apps))
            .when(no_apps, |this| this.child(div().text_size(px(14.)).text_color(c.text_muted).child("No apps added.")))
            .when(!can_guild, |this| this.child(div().text_size(px(14.)).text_color(c.text_muted).child("The bot needs the Manage Server permission to see these.")))
            .into_any_element()
    }

    fn webhook_row(&self, hook: &Webhook, channels: &[(Id<ChannelMarker>, String)], tz: &TimeZone, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let open = self.integrations.open.as_deref() == Some(&hook.id);
        let created = hook.created_ms().map(|ms| messages::format_date(ms * 1000, tz));
        let by = hook.user.as_ref().map(|user| user.name().to_owned());
        let subtitle = match (hook.kind, created, by) {
            (2, _, _) => "Posts what a followed channel posts".to_owned(),
            (3, _, _) => "Belongs to an app".to_owned(),
            (_, Some(created), Some(by)) => format!("Created on {created} by {by}"),
            (_, Some(created), None) => format!("Created on {created}"),
            _ => String::new(),
        };
        let avatar = match (self.integrations.uploaded.get(&hook.id).filter(|_| hook.avatar.is_some()), hook.avatar_url()) {
            (Some(picture), _) => img(picture.clone()).size(px(40.)).rounded_full().into_any_element(),
            (None, Some(url)) => img(url).size(px(40.)).rounded_full().into_any_element(),
            (None, None) => div().size(px(40.)).rounded_full().bg(c.accent).flex().items_center().justify_center().child(Icon::new(IconName::Webhook).size(px(20.)).text_color(white())).into_any_element(),
        };
        let clicked = hook.clone();
        let header = div()
            .id(SharedString::from(format!("webhook-{}", hook.id)))
            .px(px(12.))
            .py(px(10.))
            .flex()
            .items_center()
            .gap(px(12.))
            .cursor_pointer()
            .on_click(cx.listener(move |this, _, window, cx| this.open_webhook(&clicked, window, cx)))
            .child(avatar)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .child(div().text_size(px(15.)).font_weight(FontWeight::MEDIUM).truncate().child(hook.name().to_owned()))
                    .child(div().text_size(px(13.)).text_color(c.text_muted).truncate().child(subtitle)),
            )
            .child(Icon::new(if open { IconName::ChevronDown } else { IconName::ChevronRight }).size(px(18.)).text_color(c.text_muted));
        let mut card = div().rounded(px(8.)).bg(c.base).flex().flex_col().child(header);
        if open {
            let ordinary = hook.kind == 1;
            let channel = hook.channel();
            let shown = channel.and_then(|id| channels.iter().find(|(known, _)| *known == id)).map(|(_, name)| format!("#{name}")).unwrap_or_else(|| "Unknown channel".into());
            let options: Vec<(Id<ChannelMarker>, String)> = channels.iter().map(|(id, name)| (*id, format!("#{name}"))).collect();
            let entity = cx.entity().downgrade();
            let id = hook.id.clone();
            let select = self.select(
                "webhook-channel",
                shown,
                move |_| {
                    options
                        .iter()
                        .map(|(channel, name)| {
                            let (channel, entity, id) = (*channel, entity.clone(), id.clone());
                            MenuItem::action(name.clone(), move |window, cx| {
                                entity.update(cx, |this, cx| this.move_webhook(id.clone(), channel, window, cx)).ok();
                            })
                        })
                        .collect()
                },
                ordinary,
                cx,
            );
            let url = hook.url();
            let copied = self.integrations.copied.as_deref() == Some(&hook.id);
            let copy_id = hook.id.clone();
            let (delete_id, delete_name) = (hook.id.clone(), hook.name().to_owned());
            card = card.child(
                div()
                    .px(px(12.))
                    .pb(px(14.))
                    .pt(px(4.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().h(px(1.)).bg(c.border).mb(px(8.)))
                    .when(ordinary, |this| {
                        let uploading = self.integrations.uploading.as_deref() == Some(&hook.id);
                        let has_avatar = hook.avatar.is_some();
                        let (upload_id, remove_id) = (hook.id.clone(), hook.id.clone());
                        this.child(
                            div()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(label("AVATAR", cx))
                                .child(div().flex_1())
                                .child(
                                    solid_button(SharedString::from(format!("webhook-avatar-{}", hook.id)), if uploading { "Uploading…" } else if has_avatar { "Change Avatar" } else { "Upload Avatar" }, c.accent)
                                        .when(uploading, |this| this.opacity(0.5))
                                        .when(!uploading, |this| this.on_click(cx.listener(move |this, _, _, cx| this.upload_webhook_avatar(upload_id.clone(), cx)))),
                                )
                                .when(has_avatar && !uploading, |this| {
                                    this.child(text_button(SharedString::from(format!("webhook-avatar-remove-{}", hook.id)), "Remove", c.text_muted).on_click(cx.listener(move |this, _, _, cx| this.set_webhook_avatar(remove_id.clone(), None, cx))))
                                }),
                        )
                    })
                    .child(
                        div()
                            .flex()
                            .gap(px(16.))
                            .child(div().flex_1().flex().flex_col().gap(px(8.)).child(label("NAME", cx)).child(Input::new(&self.integrations.name).h(px(40.)).disabled(!ordinary).aria_label("Webhook name")))
                            .child(div().flex_1().flex().flex_col().gap(px(8.)).child(label("CHANNEL", cx)).child(select)),
                    )
                    .child(
                        div()
                            .mt(px(8.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .when_some(url, |this, url| {
                                this.child(solid_button(SharedString::from(format!("webhook-copy-{}", hook.id)), if copied { "Copied!" } else { "Copy Webhook URL" }, if copied { c.success } else { rgb(0x4e5058).into() }).on_click(cx.listener(move |this, _, _, cx| {
                                    cx.write_to_clipboard(ClipboardItem::new_string(url.clone()));
                                    this.integrations.copied = Some(copy_id.clone());
                                    cx.notify();
                                })))
                            })
                            .child(div().flex_1())
                            .child(text_button(SharedString::from(format!("webhook-delete-{}", hook.id)), "Delete Webhook", c.danger).on_click(cx.listener(move |this, _, _, cx| {
                                this.delete_webhook(delete_id.clone(), delete_name.clone());
                                cx.notify();
                            }))),
                    ),
            );
        }
        card
    }
}
