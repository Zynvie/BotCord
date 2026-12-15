//! Overview: the server's name and icon, where inactive members go, the
//! system messages channel and default notifications.

use std::path::PathBuf;

use botcord_core::{guilds, server_settings};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use serde_json::{Value, json};
use twilight_model::{
    channel::ChannelType,
    guild::{DefaultMessageNotificationLevel, SystemChannelFlags},
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker},
    },
};

use super::{ServerSettings, divider, label, switch_row};
use crate::{session::SessionModel, theme::ActiveColors, ui::context_menu::MenuItem};

/// How long someone can sit quietly in voice before being moved, in seconds.
const TIMEOUTS: [(u16, &str); 5] = [(60, "1 minute"), (300, "5 minutes"), (900, "15 minutes"), (1800, "30 minutes"), (3600, "1 hour")];

#[derive(Clone, PartialEq, Eq)]
pub(super) enum IconChange {
    Keep,
    Remove,
    /// A picked file: shown from the path, sent as a data URI.
    New(PathBuf, String),
}

/// What the page shows, and what Save sends where it differs from the
/// server.
#[derive(Clone, PartialEq, Eq)]
struct Values {
    afk_channel: Option<Id<ChannelMarker>>,
    afk_timeout: u16,
    system_channel: Option<Id<ChannelMarker>>,
    flags: SystemChannelFlags,
    all_messages: bool,
}

pub(super) struct Overview {
    name: Entity<InputState>,
    values: Option<Values>,
    icon: IconChange,
}

impl Overview {
    pub fn new(window: &mut Window, cx: &mut Context<ServerSettings>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe(&name, |_, _, event: &InputEvent, cx| {
            if let InputEvent::Change = event {
                cx.notify();
            }
        })
        .detach();
        Self { name, values: None, icon: IconChange::Keep }
    }

    fn current(guild: Id<GuildMarker>, session: &Entity<SessionModel>, cx: &App) -> Option<(String, Values)> {
        let cache = session.read(cx).cache()?.clone();
        let server = cache.guild(guild)?;
        Some((
            server.name().to_owned(),
            Values {
                afk_channel: server.afk_channel_id(),
                afk_timeout: server.afk_timeout().get(),
                system_channel: server.system_channel_id(),
                flags: server.system_channel_flags(),
                all_messages: server.default_message_notifications() == DefaultMessageNotificationLevel::All,
            },
        ))
    }

    /// Fills the page from the server as it is now.
    pub fn load(&mut self, guild: Id<GuildMarker>, session: &Entity<SessionModel>, window: &mut Window, cx: &mut Context<ServerSettings>) {
        let Some((name, values)) = Self::current(guild, session, cx) else { return };
        self.name.update(cx, |input, cx| input.set_value(name, window, cx));
        self.values = Some(values);
        self.icon = IconChange::Keep;
    }

    pub fn dirty(&self, guild: Id<GuildMarker>, session: &Entity<SessionModel>, cx: &App) -> bool {
        self.changes(guild, session, cx).is_some_and(|changes| !changes.as_object().is_some_and(|map| map.is_empty()))
    }

    /// The fields that differ from the server, as Discord takes them.
    fn changes(&self, guild: Id<GuildMarker>, session: &Entity<SessionModel>, cx: &App) -> Option<Value> {
        let (name, now) = Self::current(guild, session, cx)?;
        let values = self.values.as_ref()?;
        let mut changes = serde_json::Map::new();
        let typed = self.name.read(cx).value().trim().to_owned();
        if typed != name {
            changes.insert("name".into(), json!(typed));
        }
        match &self.icon {
            IconChange::Keep => {}
            IconChange::Remove => {
                changes.insert("icon".into(), Value::Null);
            }
            IconChange::New(_, data) => {
                changes.insert("icon".into(), json!(data));
            }
        }
        if values.afk_channel != now.afk_channel {
            changes.insert("afk_channel_id".into(), json!(values.afk_channel.map(|id| id.to_string())));
        }
        if values.afk_timeout != now.afk_timeout {
            changes.insert("afk_timeout".into(), json!(values.afk_timeout));
        }
        if values.system_channel != now.system_channel {
            changes.insert("system_channel_id".into(), json!(values.system_channel.map(|id| id.to_string())));
        }
        if values.flags != now.flags {
            changes.insert("system_channel_flags".into(), json!(values.flags.bits()));
        }
        if values.all_messages != now.all_messages {
            changes.insert("default_message_notifications".into(), json!(if values.all_messages { 0 } else { 1 }));
        }
        Some(Value::Object(changes))
    }

    pub fn save(&self, guild: Id<GuildMarker>, session: &Entity<SessionModel>, cx: &App) -> Option<botcord_core::session::ApiFuture<()>> {
        let changes = self.changes(guild, session, cx)?;
        let api = session.read(cx).api()?;
        Some(server_settings::edit_guild(&api, guild, changes))
    }
}

impl ServerSettings {
    fn overview_values(&mut self, cx: &mut Context<Self>, change: impl FnOnce(&mut Values)) {
        if let Some(values) = self.overview.values.as_mut() {
            change(values);
            self.error = None;
            cx.notify();
        }
    }

    fn pick_icon(&mut self, cx: &mut Context<Self>) {
        self.pick_image(cx, |this, icon| this.overview.icon = icon);
    }

    /// Asks for a picture under 10 MB and gives it to `set`.
    pub(super) fn pick_image(&mut self, cx: &mut Context<Self>, set: impl FnOnce(&mut Self, IconChange) + 'static) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Upload Image".into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let read = std::fs::read(&path);
            this.update(cx, |this, cx| {
                match read {
                    // Discord takes icons up to 10 MB.
                    Ok(bytes) if bytes.len() <= 10 * 1024 * 1024 => {
                        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
                        set(this, IconChange::New(path, server_settings::data_uri(&bytes, &name)));
                        this.error = None;
                    }
                    Ok(_) => this.error = Some("That image is too big. Pick one under 10 MB.".into()),
                    Err(error) => this.error = Some(format!("Couldn't read that file: {error}").into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_overview(&self, guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let model = self.session.read(cx);
        let Some(cache) = model.cache().cloned() else { return div().into_any_element() };
        let Some(server) = guilds::guild(&cache, guild) else { return div().into_any_element() };
        let Some(values) = self.overview.values.clone() else { return div().into_any_element() };
        // In the sidebar's order.
        let channels: Vec<(Id<ChannelMarker>, String, ChannelType)> = match model.viewer() {
            Some(viewer) => guilds::sidebar(&cache, guild, viewer).into_iter().flat_map(|group| group.channels).map(|channel| (channel.id, channel.name, channel.kind)).collect(),
            None => Vec::new(),
        };
        let name_of = |id: Option<Id<ChannelMarker>>| channels.iter().find(|(channel, _, _)| Some(*channel) == id).map(|(_, name, _)| name.clone());

        // The icon: the picked one, the server's, or its initials.
        let icon_url: Option<ImageSource> = match &self.overview.icon {
            IconChange::New(path, _) => Some(path.clone().into()),
            IconChange::Remove => None,
            IconChange::Keep => server.icon_url.clone().map(|url| SharedString::from(url).into()),
        };
        let has_icon = icon_url.is_some();
        let icon = div()
            .size(px(100.))
            .rounded_full()
            .bg(c.accent)
            .flex()
            .items_center()
            .justify_center()
            .overflow_hidden()
            .text_size(px(28.))
            .font_weight(FontWeight::SEMIBOLD)
            .map(|this| match icon_url {
                Some(source) => this.child(img(source).size_full().rounded_full().object_fit(ObjectFit::Cover)),
                None => this.child(guilds::initials(&server.name)),
            });

        let entity = cx.entity().downgrade();
        let pick = |list: Vec<(Option<Id<ChannelMarker>>, String)>, apply: fn(&mut Values, Option<Id<ChannelMarker>>)| {
            let entity = entity.clone();
            move |_: &mut App| {
                list.iter()
                    .map(|(id, name)| {
                        let (id, entity) = (*id, entity.clone());
                        MenuItem::action(name.clone(), move |_, cx| {
                            entity.update(cx, |this, cx| this.overview_values(cx, |values| apply(values, id))).ok();
                        })
                    })
                    .collect()
            }
        };
        let voice: Vec<(Option<Id<ChannelMarker>>, String)> = std::iter::once((None, "No Inactive Channel".to_owned()))
            .chain(channels.iter().filter(|(_, _, kind)| *kind == ChannelType::GuildVoice).map(|(id, name, _)| (Some(*id), name.clone())))
            .collect();
        let text: Vec<(Option<Id<ChannelMarker>>, String)> = std::iter::once((None, "No System Messages".to_owned()))
            .chain(channels.iter().filter(|(_, _, kind)| matches!(kind, ChannelType::GuildText | ChannelType::GuildAnnouncement)).map(|(id, name, _)| (Some(*id), format!("#{name}"))))
            .collect();
        let afk_select = self.select("overview-afk-channel", name_of(values.afk_channel).unwrap_or_else(|| "No Inactive Channel".into()), pick(voice, |values, id| values.afk_channel = id), allowed, cx);
        let system_select = self.select(
            "overview-system-channel",
            name_of(values.system_channel).map(|name| format!("#{name}")).unwrap_or_else(|| "No System Messages".into()),
            pick(text, |values, id| values.system_channel = id),
            allowed,
            cx,
        );
        let timeout_entity = entity.clone();
        let timeout_select = self.select(
            "overview-afk-timeout",
            TIMEOUTS.iter().find(|(secs, _)| *secs == values.afk_timeout).map(|(_, name)| *name).unwrap_or("5 minutes"),
            move |_| {
                TIMEOUTS
                    .iter()
                    .map(|(secs, name)| {
                        let (secs, entity) = (*secs, timeout_entity.clone());
                        MenuItem::action(*name, move |_, cx| {
                            entity.update(cx, |this, cx| this.overview_values(cx, |values| values.afk_timeout = secs)).ok();
                        })
                    })
                    .collect()
            },
            allowed,
            cx,
        );

        // The switches say what's sent, the flags what's held back.
        let flag_switch = |id: &'static str, title: &'static str, flag: SystemChannelFlags| {
            let entity = entity.clone();
            switch_row(
                id,
                title,
                None,
                !values.flags.contains(flag),
                allowed && values.system_channel.is_some(),
                move |on, _, cx| {
                    entity.update(cx, |this, cx| this.overview_values(cx, |values| values.flags.set(flag, !on))).ok();
                },
                cx,
            )
        };
        let radio = |id: &'static str, text: &'static str, all: bool| {
            let selected = values.all_messages == all;
            let entity = entity.clone();
            div()
                .id(id)
                .w_full()
                .flex()
                .items_center()
                .gap(px(12.))
                .px(px(14.))
                .py(px(12.))
                .rounded(px(8.))
                .bg(c.sidebar)
                .text_size(px(15.))
                .when(allowed, |this| {
                    this.cursor_pointer().hover(move |style| style.bg(c.card)).on_click(move |_, _, cx| {
                        entity.update(cx, |this, cx| this.overview_values(cx, |values| values.all_messages = all)).ok();
                    })
                })
                .child(div().size(px(20.)).flex_none().rounded_full().border(px(if selected { 6. } else { 2. })).border_color(if selected { c.accent } else { c.text_muted }))
                .child(text)
        };

        div()
            .flex()
            .flex_col()
            .child(div().mb(px(20.)).text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Server Overview"))
            .child(
                div()
                    .flex()
                    .gap(px(24.))
                    .items_start()
                    .child(
                        div()
                            .flex_none()
                            .flex()
                            .flex_col()
                            .items_center()
                            .gap(px(8.))
                            .child(icon)
                            .when(allowed && has_icon, |this| {
                                this.child(super::text_button("overview-remove-icon", "Remove", c.text_muted).h(px(24.)).px(px(4.)).text_size(px(13.)).on_click(cx.listener(|this, _, _, cx| {
                                    this.overview.icon = IconChange::Remove;
                                    cx.notify();
                                })))
                            }),
                    )
                    .child(
                        div()
                            .w(px(180.))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(div().text_size(px(14.)).text_color(c.text_muted).line_height(px(19.)).child("We recommend an image of at least 512x512 for the server."))
                            .child(
                                super::solid_button("overview-upload", "Upload Image", c.accent)
                                    .w(px(140.))
                                    .when(!allowed, |this| this.opacity(0.5))
                                    .when(allowed, |this| this.on_click(cx.listener(|this, _, _, cx| this.pick_icon(cx)))),
                            ),
                    )
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .child(label("SERVER NAME", cx))
                            .child(Input::new(&self.overview.name).h(px(40.)).disabled(!allowed).aria_label("Server Name")),
                    ),
            )
            .child(divider(cx))
            .child(
                div()
                    .flex()
                    .gap(px(16.))
                    .child(div().flex_1().flex().flex_col().child(label("INACTIVE CHANNEL", cx)).child(afk_select))
                    .child(div().flex_1().flex().flex_col().child(label("INACTIVE TIMEOUT", cx)).child(timeout_select)),
            )
            .child(div().mt(px(8.)).text_size(px(14.)).text_color(c.text_muted).child("Automatically move members to this channel and mute them when they have been idle for longer than the inactive timeout."))
            .child(divider(cx))
            .child(label("SYSTEM MESSAGES CHANNEL", cx))
            .child(system_select)
            .child(div().mt(px(8.)).mb(px(20.)).text_size(px(14.)).text_color(c.text_muted).child("This is the channel we send system event messages to. These can be turned off at any time."))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(16.))
                    .child(flag_switch("overview-join", "Send a random welcome message when someone joins this server.", SystemChannelFlags::SUPPRESS_JOIN_NOTIFICATIONS))
                    .child(flag_switch("overview-join-replies", "Prompt members to reply to welcome messages with a sticker.", SystemChannelFlags::SUPPRESS_JOIN_NOTIFICATION_REPLIES))
                    .child(flag_switch("overview-boosts", "Send a message when someone boosts this server.", SystemChannelFlags::SUPPRESS_PREMIUM_SUBSCRIPTIONS))
                    .child(flag_switch("overview-tips", "Send helpful tips for server setup.", SystemChannelFlags::SUPPRESS_GUILD_REMINDER_NOTIFICATIONS)),
            )
            .child(divider(cx))
            .child(label("DEFAULT NOTIFICATION SETTINGS", cx))
            .child(div().mb(px(12.)).text_size(px(14.)).text_color(c.text_muted).line_height(px(19.)).child("This will determine whether members who have not explicitly set their notification settings receive a notification for every message sent in this server or not."))
            .child(div().flex().flex_col().gap(px(8.)).child(radio("overview-all", "All Messages", true)).child(radio("overview-mentions", "Only @mentions", false)))
            .child(divider(cx))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .text_size(px(14.))
                    .text_color(c.text_muted)
                    .child(Icon::new(IconName::Info).size(px(16.)))
                    .child("Banners, splash images and vanity links need server boosts, which bots can't give."),
            )
            .into_any_element()
    }
}
