//! Emoji and Stickers: what a server has, uploading more, renaming by
//! clicking a name, and deleting.

use botcord_core::{
    expressions::{self, EMOJI_MAX_BYTES, STICKER_MAX_BYTES},
    messages,
    session::Cache,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::{
    guild::{Permissions, PremiumTier},
    id::{Id, marker::GuildMarker},
};

use super::{ServerSettings, audit_log::person, solid_button};
use crate::theme::ActiveColors;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Emoji,
    Sticker,
}

pub(super) struct ExpressionsPage {
    rename: Entity<InputState>,
    /// The emoji or sticker whose name is being typed.
    editing: Option<(Kind, u64)>,
    /// An upload on its way.
    uploading: bool,
}

impl ExpressionsPage {
    pub fn new(window: &mut Window, cx: &mut Context<ServerSettings>) -> Self {
        let rename = cx.new(|cx| InputState::new(window, cx));
        cx.subscribe_in(&rename, window, |this, _, event: &InputEvent, window, cx| match event {
            InputEvent::PressEnter { .. } => this.commit_rename(window, cx),
            InputEvent::Blur => {
                this.expressions.editing = None;
                cx.notify();
            }
            _ => {}
        })
        .detach();
        Self { rename, editing: None, uploading: false }
    }

    pub fn clear(&mut self) {
        self.editing = None;
    }
}

struct Item {
    id: u64,
    name: String,
    image: String,
    animated: bool,
    by: Option<(String, String, u64)>,
}

fn emoji(cache: &Cache, guild: Id<GuildMarker>) -> Vec<Item> {
    let mut list: Vec<Item> = cache
        .guild_emojis(guild)
        .map(|ids| ids.iter().copied().collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|id| cache.emoji(id))
        .map(|emoji| Item {
            id: emoji.id().get(),
            name: emoji.name().to_owned(),
            image: messages::emoji_url(emoji.id().get(), emoji.animated(), 64),
            animated: emoji.animated(),
            by: emoji.user_id().map(|user| {
                let (name, _, avatar) = person(cache, guild, &Default::default(), user);
                (name, avatar, user.get())
            }),
        })
        .collect();
    list.sort_by_key(|item| item.id);
    list
}

fn stickers(cache: &Cache, guild: Id<GuildMarker>) -> Vec<Item> {
    let mut list: Vec<Item> = cache
        .guild_stickers(guild)
        .map(|ids| ids.iter().copied().collect::<Vec<_>>())
        .unwrap_or_default()
        .into_iter()
        .filter_map(|id| cache.sticker(id))
        .map(|sticker| Item {
            id: sticker.id().get(),
            name: sticker.name().to_owned(),
            image: messages::sticker_url(sticker.id().get(), messages::sticker_format(sticker.format_type())),
            animated: false,
            by: None,
        })
        .collect();
    list.sort_by_key(|item| item.id);
    list
}

impl ServerSettings {
    fn premium_tier(&self, cx: &App) -> PremiumTier {
        let model = self.session.read(cx);
        self.guild.and_then(|guild| model.cache()?.guild(guild).map(|guild| guild.premium_tier())).unwrap_or(PremiumTier::None)
    }

    fn start_rename(&mut self, kind: Kind, id: u64, name: String, window: &mut Window, cx: &mut Context<Self>) {
        self.expressions.editing = Some((kind, id));
        self.expressions.rename.update(cx, |input, cx| {
            input.set_value(name, window, cx);
            input.focus(window, cx);
        });
        cx.notify();
    }

    fn commit_rename(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(guild), Some((kind, id))) = (self.guild, self.expressions.editing.take()) else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        let typed = self.expressions.rename.read(cx).value().trim().to_owned();
        match kind {
            Kind::Emoji => self.run(expressions::rename_emoji(&api, guild, Id::new(id), &expressions::emoji_name(&typed)), |_, _, _, _| {}, window, cx),
            Kind::Sticker => {
                let Some(sticker) = self.session.read(cx).cache().and_then(|cache| cache.sticker(Id::new(id)).map(|sticker| (sticker.description().to_owned(), sticker.tags().to_owned()))) else { return };
                if typed.chars().count() < 2 {
                    self.error = Some("A sticker's name needs at least 2 characters.".into());
                    return;
                }
                self.run(expressions::edit_sticker(&api, guild, Id::new(id), &typed, &sticker.0, &sticker.1), |_, _, _, _| {}, window, cx);
            }
        }
        cx.notify();
    }

    fn delete_expression(&mut self, kind: Kind, id: u64, name: String) {
        let Some(guild) = self.guild else { return };
        let (title, body) = match kind {
            Kind::Emoji => ("Delete Emoji", format!("Are you sure you want to delete :{name}:? It will disappear from every message it's in.")),
            Kind::Sticker => ("Delete Sticker", format!("Are you sure you want to delete the sticker '{name}'?")),
        };
        self.ask(title, body, "Delete", move |this, window, cx| {
            let Some(api) = this.session.read(cx).api() else { return };
            let call = match kind {
                Kind::Emoji => expressions::delete_emoji(&api, guild, Id::new(id)),
                Kind::Sticker => expressions::delete_sticker(&api, guild, Id::new(id)),
            };
            this.run(call, |_, _, _, _| {}, window, cx);
        });
    }

    fn upload(&mut self, kind: Kind, cx: &mut Context<Self>) {
        let prompt = if kind == Kind::Emoji { "Upload Emoji" } else { "Upload Sticker" };
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some(prompt.into()) });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let read = std::fs::read(&path);
            let file_name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            this.update(cx, |this, cx| {
                let (Some(guild), Some(api)) = (this.guild, this.session.read(cx).api()) else { return };
                let lower = file_name.to_lowercase();
                let limit = if kind == Kind::Emoji { EMOJI_MAX_BYTES } else { STICKER_MAX_BYTES };
                let kinds: &[&str] = if kind == Kind::Emoji { &[".png", ".jpg", ".jpeg", ".gif", ".webp"] } else { &[".png", ".apng", ".gif"] };
                let bytes = match read {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        this.error = Some(format!("Couldn't read that file: {error}").into());
                        cx.notify();
                        return;
                    }
                };
                if !kinds.iter().any(|ext| lower.ends_with(ext)) {
                    this.error = Some(format!("That file type can't be used. Use {}.", kinds.join(", ")).into());
                } else if bytes.len() > limit {
                    this.error = Some(format!("That file is too big. The limit is {} KB.", limit / 1024).into());
                } else {
                    let name = expressions::emoji_name(&file_name);
                    let call = match kind {
                        Kind::Emoji => {
                            let call = expressions::create_emoji(&api, guild, &name, &bytes, &file_name);
                            Box::pin(async move { call.await.map(drop) }) as botcord_core::session::ApiFuture<()>
                        }
                        Kind::Sticker => api.create_sticker(guild, name.replace('_', " ").trim().to_owned(), String::new(), name.clone(), bytes),
                    };
                    this.expressions.uploading = true;
                    this.error = None;
                    // The window isn't at hand here, so this runs like `run`.
                    let task = botcord_core::session::runtime().spawn(call);
                    cx.spawn(async move |this, cx| {
                        let result = task.await;
                        this.update(cx, |this, cx| {
                            this.expressions.uploading = false;
                            match result {
                                Ok(Ok(())) => {}
                                Ok(Err(error)) => this.error = Some(super::describe(&error).into()),
                                Err(_) => this.error = Some("Something went wrong.".into()),
                            }
                            cx.notify();
                        })
                        .ok();
                    })
                    .detach();
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn render_emoji(&self, guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let Some(cache) = self.session.read(cx).cache().cloned() else { return div().into_any_element() };
        let can_manage = self.allowed_permission(Permissions::MANAGE_GUILD_EXPRESSIONS, cx);
        let slots = expressions::emoji_slots(self.premium_tier(cx));
        let all = emoji(&cache, guild);
        let (animated, still): (Vec<Item>, Vec<Item>) = all.into_iter().partition(|item| item.animated);
        let header = |text: &'static str| div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child(text);
        let section = |title: &'static str, items: Vec<Item>, cx: &mut Context<Self>| {
            let free = slots.saturating_sub(items.len());
            let rows: Vec<AnyElement> = items.into_iter().map(|item| self.emoji_row(item, can_manage, cx).into_any_element()).collect();
            let empty = rows.is_empty();
            div()
                .mt(px(28.))
                .flex()
                .flex_col()
                .child(div().mb(px(12.)).flex().items_baseline().gap(px(8.)).child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(title)).child(div().text_size(px(13.)).text_color(c.text_muted).child(format!("{free} slots available"))))
                .child(div().px(px(12.)).pb(px(8.)).flex().gap(px(12.)).border_b_1().border_color(c.border).child(div().w(px(56.)).child(header("IMAGE"))).child(div().flex_1().child(header("NAME"))).child(div().w(px(200.)).child(header("UPLOADED BY"))).child(div().w(px(28.))))
                .children(rows)
                .when(empty, |this| this.child(div().py(px(20.)).text_size(px(14.)).text_color(c.text_muted).child("None yet.")))
        };
        let still_section = section("Emoji", still, cx);
        let animated_section = section("Animated Emoji", animated, cx);
        div()
            .flex()
            .flex_col()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).mb(px(8.)).child("Emoji"))
            .child(div().text_size(px(14.)).text_color(c.text_muted).child(format!("Add up to {slots} custom emoji that anyone can use in this server. Animated emoji have {slots} slots of their own.")))
            .child(
                div()
                    .mt(px(20.))
                    .p(px(16.))
                    .rounded(px(8.))
                    .bg(c.sidebar)
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .text_size(px(13.))
                            .text_color(c.text_muted)
                            .child(div().text_size(px(12.)).font_weight(FontWeight::BOLD).child("UPLOAD REQUIREMENTS"))
                            .child("• PNG, JPG, GIF or WEBP, up to 256 KB")
                            .child("• 128×128 pixels works best")
                            .child("• Names are letters, numbers and underscores, 2 to 32 long"),
                    )
                    .child(self.upload_button("emoji-upload", "Upload Emoji", allowed, Kind::Emoji, cx)),
            )
            .child(still_section)
            .child(animated_section)
            .into_any_element()
    }

    fn upload_button(&self, id: &'static str, text: &'static str, allowed: bool, kind: Kind, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let busy = self.expressions.uploading;
        solid_button(id, if busy { "Uploading…" } else { text }, c.accent)
            .when(!allowed || busy, |this| this.opacity(0.5))
            .when(allowed && !busy, |this| this.on_click(cx.listener(move |this, _, _, cx| this.upload(kind, cx))))
    }

    /// Whether the bot has `permission` in the server.
    pub(super) fn allowed_permission(&self, permission: Permissions, cx: &App) -> bool {
        self.powers(cx).is_some_and(|powers| powers.can(permission))
    }

    fn name_cell(&self, kind: Kind, id: u64, shown: String, raw: String, can_manage: bool, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        if self.expressions.editing == Some((kind, id)) {
            return div().flex_1().min_w_0().child(Input::new(&self.expressions.rename).h(px(32.)).aria_label("New name")).into_any_element();
        }
        div()
            .id(SharedString::from(format!("expression-name-{id}")))
            .flex_1()
            .min_w_0()
            .px(px(8.))
            .py(px(4.))
            .rounded(px(6.))
            .text_size(px(14.))
            .when(kind == Kind::Sticker, |this| this.text_center())
            .child(div().truncate().child(shown))
            .when(can_manage, |this| {
                this.cursor_text().hover(move |style| style.bg(c.base)).on_click(cx.listener(move |this, _, window, cx| this.start_rename(kind, id, raw.clone(), window, cx)))
            })
            .into_any_element()
    }

    fn delete_button(&self, kind: Kind, id: u64, name: String, group: &'static str, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        div()
            .id(SharedString::from(format!("expression-delete-{id}")))
            .invisible()
            .group_hover(group, |style| style.visible())
            .size(px(24.))
            .rounded(px(6.))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(cx.colors().text_muted)
            .hover(|style| style.bg(rgb(0xda373c)).text_color(rgb(0xffffff)))
            .on_click(cx.listener(move |this, _, _, cx| {
                cx.stop_propagation();
                this.delete_expression(kind, id, name.clone());
                cx.notify();
            }))
            .child(Icon::new(IconName::X).size(px(14.)))
    }

    fn emoji_row(&self, item: Item, can_manage: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let name_cell = self.name_cell(Kind::Emoji, item.id, format!(":{}:", item.name), item.name.clone(), can_manage, cx);
        div()
            .id(SharedString::from(format!("emoji-row-{}", item.id)))
            .group("emoji-row")
            .px(px(12.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(c.border)
            .hover(move |style| style.bg(c.hover))
            .child(div().w(px(56.)).child(img(item.image).size(px(32.)).object_fit(ObjectFit::Contain)))
            .child(name_cell)
            .child(
                div()
                    .w(px(200.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(14.))
                    .text_color(c.text_muted)
                    .map(|this| match item.by {
                        Some((name, avatar, seed)) => this.child(crate::ui::avatar::Avatar::new(avatar, name.clone(), seed).size(px(24.))).child(div().truncate().child(name)),
                        None => this.child("Unknown"),
                    }),
            )
            .child(div().w(px(28.)).flex().justify_center().when(can_manage, |this| this.child(self.delete_button(Kind::Emoji, item.id, item.name.clone(), "emoji-row", cx))))
    }

    pub(super) fn render_stickers(&self, guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let Some(cache) = self.session.read(cx).cache().cloned() else { return div().into_any_element() };
        let can_manage = self.allowed_permission(Permissions::MANAGE_GUILD_EXPRESSIONS, cx);
        let slots = expressions::sticker_slots(self.premium_tier(cx));
        let items = stickers(&cache, guild);
        let free = slots.saturating_sub(items.len());
        let cards: Vec<AnyElement> = items
            .into_iter()
            .map(|item| {
                let name_cell = self.name_cell(Kind::Sticker, item.id, item.name.clone(), item.name.clone(), can_manage, cx);
                div()
                    .id(SharedString::from(format!("sticker-card-{}", item.id)))
                    .group("sticker-card")
                    .relative()
                    .w(px(150.))
                    .p(px(10.))
                    .rounded(px(8.))
                    .bg(c.sidebar)
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(8.))
                    .child(img(item.image).size(px(100.)).object_fit(ObjectFit::Contain))
                    .child(div().w_full().flex().justify_center().child(name_cell))
                    .when(can_manage, |this| this.child(div().absolute().top(px(6.)).right(px(6.)).child(self.delete_button(Kind::Sticker, item.id, item.name.clone(), "sticker-card", cx))))
                    .into_any_element()
            })
            .collect();
        let empty = cards.is_empty();
        div()
            .flex()
            .flex_col()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).mb(px(8.)).child("Stickers"))
            .child(div().text_size(px(14.)).text_color(c.text_muted).child("Stickers are big pictures people can send instead of a message. Click a name to rename it."))
            .child(
                div()
                    .mt(px(20.))
                    .p(px(16.))
                    .rounded(px(8.))
                    .bg(c.sidebar)
                    .flex()
                    .items_center()
                    .gap(px(20.))
                    .child(
                        div()
                            .flex_1()
                            .flex()
                            .flex_col()
                            .gap(px(4.))
                            .text_size(px(13.))
                            .text_color(c.text_muted)
                            .child(div().text_size(px(12.)).font_weight(FontWeight::BOLD).child("UPLOAD REQUIREMENTS"))
                            .child("• PNG, APNG or GIF, up to 512 KB")
                            .child("• Exactly 320×320 pixels"),
                    )
                    .child(self.upload_button("sticker-upload", "Upload Sticker", allowed && free > 0, Kind::Sticker, cx)),
            )
            .child(div().mt(px(28.)).mb(px(12.)).flex().items_baseline().gap(px(8.)).child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Server Stickers")).child(div().text_size(px(13.)).text_color(c.text_muted).child(format!("{free} of {slots} slots available"))))
            .child(div().flex().flex_wrap().gap(px(12.)).children(cards))
            .when(empty, |this| this.child(div().py(px(20.)).text_size(px(14.)).text_color(c.text_muted).child("No stickers yet.")))
            .into_any_element()
    }
}
