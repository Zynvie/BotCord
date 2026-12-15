//! Soundboard: a server's sounds, uploading more, changing a sound's name,
//! emoji and volume, hearing it, and deleting it.

use std::sync::Arc;

use botcord_core::soundboard::{self, Sound};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::{
    guild::Permissions,
    id::{Id, marker::GuildMarker},
};

use super::{ServerSettings, solid_button};
use crate::soundboard::{AppSoundboard, Load};
use crate::theme::ActiveColors;
use crate::ui::{
    slider::Slider,
    tooltip::{Tooltip, TooltipExt as _},
};

/// A file picked to upload, waiting for its name and emoji.
pub(super) struct Upload {
    bytes: Arc<Vec<u8>>,
    file_name: String,
    seconds: f64,
}

/// What the form under the list is for.
pub(super) enum Form {
    New(Upload),
    Edit(u64),
}

pub(super) struct SoundsPage {
    name: Entity<InputState>,
    emoji: Entity<InputState>,
    volume: f32,
    pub form: Option<Form>,
    busy: bool,
}

impl SoundsPage {
    pub fn new(window: &mut Window, cx: &mut Context<ServerSettings>) -> Self {
        let name = cx.new(|cx| InputState::new(window, cx).placeholder("Sound name"));
        let emoji = cx.new(|cx| InputState::new(window, cx).placeholder("An emoji, like 🎉, :tada: or <:name:id>"));
        Self { name, emoji, volume: 1., form: None, busy: false }
    }

    pub fn clear(&mut self) {
        self.form = None;
        self.busy = false;
    }
}

impl ServerSettings {
    fn open_form(&mut self, form: Form, name: String, emoji: String, volume: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.sounds.form = Some(form);
        self.sounds.volume = volume;
        self.sounds.name.update(cx, |input, cx| {
            input.set_value(name, window, cx);
            input.focus(window, cx);
        });
        self.sounds.emoji.update(cx, |input, cx| input.set_value(emoji, window, cx));
        self.error = None;
        cx.notify();
    }

    fn pick_sound(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Upload Sound".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let file_name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
            let lower = file_name.to_lowercase();
            // Read and decoded off the main thread: the length is checked
            // here, since Discord turns long sounds away.
            let checked = cx
                .background_spawn(async move {
                    if !lower.ends_with(".mp3") && !lower.ends_with(".ogg") {
                        return Err("That file type can't be used. Use MP3 or OGG.".to_owned());
                    }
                    let bytes = std::fs::read(&path).map_err(|error| format!("Couldn't read that file: {error}"))?;
                    if bytes.len() > soundboard::MAX_BYTES {
                        return Err(format!("That file is too big. The limit is {} KB.", soundboard::MAX_BYTES / 1024));
                    }
                    let clip = botcord_voice::decode_clip(bytes.clone()).map_err(|error| format!("Couldn't read that sound: {error}"))?;
                    if clip.seconds() > soundboard::MAX_SECONDS {
                        return Err(format!("That sound is {:.1} seconds long. Sounds can be up to {} seconds.", clip.seconds(), soundboard::MAX_SECONDS));
                    }
                    Ok((bytes, clip.seconds()))
                })
                .await;
            this.update_in(cx, |this, window, cx| match checked {
                Ok((bytes, seconds)) => {
                    let name = soundboard::name_from_file(&file_name);
                    this.open_form(Form::New(Upload { bytes: Arc::new(bytes), file_name, seconds }), name, String::new(), 1., window, cx);
                }
                Err(error) => {
                    this.error = Some(error.into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn submit_sound(&mut self, guild: Id<GuildMarker>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(form) = &self.sounds.form else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        let name = self.sounds.name.read(cx).value().trim().to_owned();
        let emoji = self.sounds.emoji.read(cx).value().trim().to_owned();
        if !(2..=32).contains(&name.chars().count()) {
            self.error = Some("A sound's name needs 2 to 32 characters.".into());
            cx.notify();
            return;
        }
        let volume = (self.sounds.volume as f64 * 100.).round() / 100.;
        let call = match form {
            Form::New(upload) => soundboard::create(&api, guild, &name, &upload.bytes, &upload.file_name, volume, &emoji),
            Form::Edit(id) => soundboard::edit(&api, guild, *id, &name, volume, &emoji),
        };
        self.sounds.busy = true;
        self.error = None;
        self.run(call, move |this, value, _, cx| {
            this.sounds.busy = false;
            this.sounds.form = None;
            if let (Ok(sound), Some(board)) = (serde_json::from_value::<Sound>(value), cx.try_global::<AppSoundboard>().map(|board| board.0.clone())) {
                board.update(cx, |board, cx| board.upsert(guild, sound, cx));
            }
        }, window, cx);
        cx.notify();
    }

    fn delete_sound(&mut self, guild: Id<GuildMarker>, sound: u64, name: String) {
        self.ask("Delete Sound", format!("Are you sure you want to delete the sound '{name}'?"), "Delete", move |this, window, cx| {
            let Some(api) = this.session.read(cx).api() else { return };
            if matches!(this.sounds.form, Some(Form::Edit(id)) if id == sound) {
                this.sounds.form = None;
            }
            this.run(soundboard::delete(&api, guild, sound), move |_, _, _, cx| {
                if let Some(board) = cx.try_global::<AppSoundboard>().map(|board| board.0.clone()) {
                    board.update(cx, |board, cx| board.remove(guild, sound, cx));
                }
            }, window, cx);
        });
    }

    pub(super) fn render_sounds(&mut self, guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let Some(board) = cx.try_global::<AppSoundboard>().map(|board| board.0.clone()) else { return div().into_any_element() };
        let sounds = board.update(cx, |board, cx| board.guild(guild, cx));
        let (previewing, board_error) = (board.read(cx).previewing, board.read(cx).error.clone());
        let manage_all = self.allowed_permission(Permissions::MANAGE_GUILD_EXPRESSIONS, cx);
        let me = self.session.read(cx).viewer().map(|viewer| viewer.get());
        let tier = self.session.read(cx).cache().and_then(|cache| cache.guild(guild).map(|guild| guild.premium_tier())).unwrap_or(twilight_model::guild::PremiumTier::None);
        let slots = soundboard::slots(tier);
        let header = |text: &'static str| div().text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child(text);

        let (list, count): (AnyElement, usize) = match sounds {
            Load::Loading => (div().py(px(20.)).text_size(px(14.)).text_color(c.text_muted).child("Loading…").into_any_element(), 0),
            Load::Failed(error) => (
                div()
                    .py(px(20.))
                    .flex()
                    .gap(px(12.))
                    .text_size(px(14.))
                    .child(div().text_color(c.danger).child(error))
                    .child(
                        div()
                            .id("sounds-page-retry")
                            .cursor_pointer()
                            .text_color(c.link)
                            .hover(|style| style.underline())
                            .child("Retry")
                            .on_click(move |_, _, cx| board.update(cx, |board, cx| board.refresh(Some(guild), cx))),
                    )
                    .into_any_element(),
                0,
            ),
            Load::Ready(sounds) => {
                let count = sounds.len();
                let rows: Vec<AnyElement> = sounds
                    .into_iter()
                    .map(|sound| {
                        let mine = sound.uploader().is_some_and(|(id, _)| Some(id) == me);
                        let can_manage = manage_all || (allowed && mine);
                        self.sound_row(guild, sound, can_manage, &board, previewing, cx)
                    })
                    .collect();
                let empty = rows.is_empty();
                (
                    div()
                        .flex()
                        .flex_col()
                        .child(div().px(px(12.)).pb(px(8.)).flex().gap(px(12.)).border_b_1().border_color(c.border).child(div().w(px(40.)).child(header("EMOJI"))).child(div().flex_1().child(header("NAME"))).child(div().w(px(70.)).child(header("VOLUME"))).child(div().w(px(180.)).child(header("UPLOADED BY"))).child(div().w(px(84.))))
                        .children(rows)
                        .when(empty, |this| this.child(div().py(px(20.)).text_size(px(14.)).text_color(c.text_muted).child("No sounds yet.")))
                        .into_any_element(),
                    count,
                )
            }
        };
        let free = slots.saturating_sub(count);
        let form = self.sounds.form.is_some().then(|| self.sound_form(guild, cx));
        let busy = self.sounds.busy;
        let can_upload = allowed && free > 0 && !busy;

        div()
            .flex()
            .flex_col()
            .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).mb(px(8.)).child("Soundboard"))
            .child(div().text_size(px(14.)).text_color(c.text_muted).child("Sounds anyone in a voice channel here can play for everyone. Members with Use External Sounds can play them in other servers too."))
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
                            .child(format!("• MP3 or OGG, up to {} KB", soundboard::MAX_BYTES / 1024))
                            .child(format!("• Up to {} seconds long", soundboard::MAX_SECONDS)),
                    )
                    .child(
                        solid_button("sound-upload", "Upload Sound", c.accent)
                            .when(!can_upload, |this| this.opacity(0.5))
                            .when(can_upload, |this| this.on_click(cx.listener(|this, _, window, cx| this.pick_sound(window, cx)))),
                    ),
            )
            .children(form)
            .child(div().mt(px(28.)).mb(px(12.)).flex().items_baseline().gap(px(8.)).child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Server Sounds")).child(div().text_size(px(13.)).text_color(c.text_muted).child(format!("{free} of {slots} slots available"))))
            .children(board_error.map(|error| div().mb(px(8.)).text_size(px(13.)).text_color(c.danger).child(error)))
            .child(list)
            .into_any_element()
    }

    fn sound_row(&self, guild: Id<GuildMarker>, sound: Sound, can_manage: bool, board: &Entity<crate::soundboard::SoundboardModel>, previewing: Option<u64>, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let id = sound.sound_id;
        let editing = matches!(self.sounds.form, Some(Form::Edit(open)) if open == id);
        let hear = (board.clone(), sound.clone());
        let edit = sound.clone();
        let name = sound.name.clone();
        div()
            .id(SharedString::from(format!("sound-row-{id}")))
            .px(px(12.))
            .py(px(8.))
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(c.border)
            .when(editing, |this| this.bg(c.hover))
            .hover(move |style| style.bg(c.hover))
            .child(div().w(px(40.)).flex().justify_center().child(crate::ui::soundboard::emoji(&sound, 24.).unwrap_or_else(|| Icon::new(IconName::Volume2).size(px(20.)).text_color(c.text_muted).into_any_element())))
            .child(div().flex_1().min_w_0().truncate().text_size(px(14.)).child(sound.name.clone()))
            .child(div().w(px(70.)).text_size(px(14.)).text_color(c.text_muted).child(format!("{}%", (sound.volume * 100.).round())))
            .child(
                div()
                    .w(px(180.))
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(14.))
                    .text_color(c.text_muted)
                    .map(|this| match sound.uploader() {
                        Some((user, name)) => {
                            let avatar = sound.user.as_ref().and_then(|user| user.get("avatar")).and_then(|avatar| avatar.as_str()).and_then(|hash| hash.parse().ok());
                            let avatar = botcord_core::messages::avatar_url(Id::new(user), avatar, 64);
                            this.child(crate::ui::avatar::Avatar::new(avatar, name.clone(), user).size(px(24.))).child(div().truncate().child(name))
                        }
                        None => this.child("Unknown"),
                    }),
            )
            .child(
                div()
                    .w(px(84.))
                    .flex()
                    .justify_end()
                    .gap(px(0.))
                    .child(
                        icon_button(id, "hear", if previewing == Some(id) { IconName::AudioLines } else { IconName::Play }, "Preview", cx, move |_, _, cx| hear.0.update(cx, |board, cx| board.preview(&hear.1, cx))),
                    )
                    .when(can_manage, |this| {
                        let edit_click = cx.listener(move |this, _, window, cx| this.open_form(Form::Edit(id), edit.name.clone(), edit.emoji().unwrap_or_default(), edit.volume as f32, window, cx));
                        let delete_click = cx.listener(move |this, _, _, cx| {
                            this.delete_sound(guild, id, name.clone());
                            cx.notify();
                        });
                        this.child(icon_button(id, "edit", IconName::Pencil, "Edit", cx, edit_click)).child(icon_button(id, "delete", IconName::Trash, "Delete", cx, delete_click))
                    }),
            )
            .into_any_element()
    }

    /// The form for a sound being uploaded or changed.
    fn sound_form(&self, guild: Id<GuildMarker>, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let busy = self.sounds.busy;
        let (title, button, detail) = match &self.sounds.form {
            Some(Form::New(upload)) => ("Upload a Sound", "Upload", Some(format!("{} · {:.1} seconds · {} KB", upload.file_name, upload.seconds, upload.bytes.len().div_ceil(1024)))),
            _ => ("Edit Sound", "Save", None),
        };
        let volume = self.sounds.volume;
        let page = cx.entity();
        let label = |text: &'static str| div().mb(px(6.)).text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).child(text);
        div()
            .mt(px(16.))
            .p(px(16.))
            .rounded(px(8.))
            .border_1()
            .border_color(c.border)
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(div().flex().items_baseline().gap(px(10.)).child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(title)).children(detail.map(|detail| div().text_size(px(13.)).text_color(c.text_muted).child(detail))))
            .child(div().flex().gap(px(16.)).child(div().flex_1().child(label("NAME")).child(Input::new(&self.sounds.name).h(px(36.)).aria_label("Sound name"))).child(div().flex_1().child(label("EMOJI")).child(Input::new(&self.sounds.emoji).h(px(36.)).aria_label("Sound emoji"))))
            .child(
                div()
                    .child(div().flex().justify_between().child(label("VOLUME")).child(div().text_size(px(13.)).text_color(c.text_muted).child(format!("{}%", (volume * 100.).round()))))
                    .child(div().flex().child(Slider::new("sound-volume", volume, move |value, _, cx| {
                        page.update(cx, |this, cx| {
                            this.sounds.volume = (value * 20.).round() / 20.;
                            cx.notify();
                        })
                    }))),
            )
            .child(
                div()
                    .flex()
                    .justify_end()
                    .gap(px(10.))
                    .child(
                        div()
                            .id("sound-form-cancel")
                            .h(px(32.))
                            .px(px(16.))
                            .flex()
                            .items_center()
                            .cursor_pointer()
                            .text_size(px(14.))
                            .hover(|style| style.underline())
                            .child("Cancel")
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.sounds.form = None;
                                cx.notify();
                            })),
                    )
                    .child(
                        solid_button("sound-form-submit", if busy { "Working…" } else { button }, c.accent)
                            .when(busy, |this| this.opacity(0.5))
                            .when(!busy, |this| this.on_click(cx.listener(move |this, _, window, cx| this.submit_sound(guild, window, cx)))),
                    ),
            )
            .into_any_element()
    }
}

fn icon_button(id: u64, key: &str, icon: IconName, tip: &'static str, cx: &App, on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static) -> impl IntoElement {
    let c = cx.colors();
    div()
        .id(SharedString::from(format!("sound-{key}-{id}")))
        .size(px(28.))
        .rounded(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .text_color(c.text_muted)
        .hover(|style| style.bg(c.base).text_color(c.text))
        .on_click(on_click)
        .child(Icon::new(icon).size(px(16.)))
        .with_tooltip(SharedString::from(format!("sound-{key}-tip-{id}")), Tooltip::text(tip))
}
