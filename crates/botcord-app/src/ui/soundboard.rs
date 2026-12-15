//! The soundboard popover: the call server's sounds, Discord's own, and
//! the bot's other servers', played into the call with a click or heard
//! here first. Opens above the user panel from the call's button.

use botcord_core::{messages, soundboard::Sound};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use twilight_model::{guild::Permissions, id::Id};

use super::tooltip::{Tooltip, TooltipExt as _};
use crate::{
    session::AppSession,
    soundboard::{AppSoundboard, Load, SoundboardModel},
    theme::ActiveColors,
    zoom::px,
};

const WIDTH: f32 = 440.;

struct Boards(Entity<SoundboardPopover>);

impl Global for Boards {}

pub struct SoundboardPopover {
    open: bool,
    search: Entity<InputState>,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

pub fn toggle(window: &mut Window, cx: &mut App) {
    let Some(board) = cx.try_global::<Boards>().map(|boards| boards.0.clone()) else { return };
    board.update(cx, |board, cx| {
        board.open = !board.open;
        if board.open {
            board.search.update(cx, |search, cx| {
                search.set_value("", window, cx);
                search.focus(window, cx);
            });
        }
        cx.notify();
    });
    // Only one popover above the panel at a time.
    if super::voice_player::is_open(cx) && is_open(cx) {
        super::voice_player::toggle(window, cx);
    }
}

pub fn is_open(cx: &App) -> bool {
    cx.try_global::<Boards>().is_some_and(|boards| boards.0.read(cx).open)
}

pub fn close(cx: &mut App) {
    if let Some(board) = cx.try_global::<Boards>().map(|boards| boards.0.clone()) {
        board.update(cx, |board, cx| {
            board.open = false;
            cx.notify();
        });
    }
}

impl SoundboardPopover {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Boards(cx.entity()));
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search sounds"));
        let mut subscriptions = vec![cx.subscribe(&search, |_, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                cx.notify();
            }
        })];
        if let Some(session) = cx.try_global::<AppSession>().map(|session| session.0.clone()) {
            subscriptions.push(cx.observe(&session, |this, session, cx| {
                if this.open && session.read(cx).call.is_none() {
                    this.open = false;
                    cx.notify();
                }
            }));
        }
        if let Some(board) = cx.try_global::<AppSoundboard>().map(|board| board.0.clone()) {
            subscriptions.push(cx.observe(&board, |_, _, cx| cx.notify()));
        }
        Self { open: false, search, focus: cx.focus_handle(), _subscriptions: subscriptions }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }
}

/// A heading, its sounds, and the server they're from (none for Discord's).
type Section = (String, Load<Vec<Sound>>, Option<Id<twilight_model::id::marker::GuildMarker>>);

/// A sound's emoji as a picture, if it has one.
pub(crate) fn emoji(sound: &Sound, size: f32) -> Option<AnyElement> {
    if let Some(id) = sound.emoji_id {
        return Some(img(messages::emoji_url(id, false, 48)).size(px(size)).flex_none().into_any_element());
    }
    let name = sound.emoji_name.as_deref().filter(|name| !name.is_empty())?;
    Some(super::chat::unicode_emoji(name, px(size)))
}

fn tile(sound: Sound, board: Entity<SoundboardModel>, usable: bool, previewing: bool, cx: &App) -> AnyElement {
    let c = cx.colors();
    let id = sound.sound_id;
    let (play, preview) = ((sound.clone(), board.clone()), (sound.clone(), board));
    let group: SharedString = format!("sound-{id}").into();
    div()
        .id(ElementId::Name(group.clone()))
        .group(group.clone())
        .relative()
        .h(px(40.))
        .px(px(10.))
        .flex()
        .items_center()
        .gap(px(8.))
        .rounded(px(8.))
        .bg(c.selected)
        .text_size(px(13.))
        .font_weight(FontWeight::MEDIUM)
        .when(!sound.available, |this| this.opacity(0.4))
        .when(usable && sound.available, |this| {
            this.cursor_pointer().hover(move |style| style.bg(c.hover)).on_click(move |_, _, cx| {
                let (sound, board) = (play.0.clone(), play.1.clone());
                board.update(cx, |board, cx| board.play(&sound, cx));
            })
        })
        .children(emoji(&sound, 20.))
        .child(div().flex_1().min_w_0().truncate().child(sound.name.clone()))
        .child(div().absolute().right(px(6.)).top(px(8.)).child(
            div()
                .id(ElementId::Name(format!("preview-{id}").into()))
                .size(px(24.))
                .bg(c.selected)
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .when(!previewing, |this| this.invisible())
                .group_hover(group.clone(), move |style| style.visible().bg(c.hover))
                .text_color(if previewing { c.accent } else { c.text_muted })
                .cursor_pointer()
                .hover(move |style| style.bg(c.base).text_color(c.text))
                .on_click(move |_, _, cx| {
                    cx.stop_propagation();
                    let (sound, board) = (preview.0.clone(), preview.1.clone());
                    board.update(cx, |board, cx| board.preview(&sound, cx));
                })
                .child(Icon::new(IconName::Volume2).size(px(14.)))
                .with_tooltip(ElementId::Name(format!("preview-tip-{id}").into()), Tooltip::text("Hear it here first")),
        ))
        .into_any_element()
}

impl Render for SoundboardPopover {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if !self.open {
            return div().into_any_element();
        }
        let Some(board) = cx.try_global::<AppSoundboard>().map(|board| board.0.clone()) else { return div().into_any_element() };
        let Some(session) = cx.try_global::<AppSession>().map(|session| session.0.clone()) else { return div().into_any_element() };
        let c = cx.colors();
        let model = session.read(cx);
        let Some(call) = model.call.as_ref().map(|call| (call.guild, call.channel)) else { return div().into_any_element() };
        let (guild, channel) = call;
        let cache = model.cache().cloned();
        let viewer = model.viewer();
        let (self_mute, self_deaf) = (model.self_mute, model.self_deaf);
        let permissions = cache.as_ref().zip(viewer).and_then(|(cache, viewer)| cache.permissions().in_channel(viewer, channel).ok()).unwrap_or(Permissions::empty());
        let others: Vec<(Id<twilight_model::id::marker::GuildMarker>, String)> = cache
            .as_ref()
            .map(|cache| cache.iter().guilds().filter(|other| other.id() != guild).map(|other| (other.id(), other.name().to_owned())).collect())
            .unwrap_or_default();
        let guild_name = cache.as_ref().and_then(|cache| cache.guild(guild).map(|guild| guild.name().to_owned())).unwrap_or_default();

        // Why sounds can't be played now, if they can't.
        let blocked = if !permissions.contains(Permissions::USE_SOUNDBOARD | Permissions::SPEAK) {
            Some("The bot needs the Use Soundboard and Speak permissions in this channel.")
        } else if self_mute || self_deaf {
            Some("Unmute the bot to play sounds.")
        } else {
            None
        };
        let external = permissions.contains(Permissions::USE_EXTERNAL_SOUNDS);
        let query = self.search.read(cx).value().trim().to_lowercase();
        let matches = |sound: &Sound| query.is_empty() || sound.name.to_lowercase().contains(&query);

        let mut sections: Vec<Section> = Vec::new();
        let (here, defaults) = board.update(cx, |board, cx| (board.guild(guild, cx), board.defaults(cx)));
        sections.push((guild_name, here, Some(guild)));
        sections.push(("Default".into(), defaults, None));
        if external {
            for (other, name) in others {
                let sounds = board.update(cx, |board, cx| board.guild(other, cx));
                sections.push((name, sounds, Some(other)));
            }
        }
        let (previewing, error) = {
            let board = board.read(cx);
            (board.previewing, board.error.clone())
        };
        let usable = blocked.is_none();
        let mut body: Vec<AnyElement> = Vec::new();
        for (name, sounds, from) in sections {
            let tiles: Vec<AnyElement> = match sounds {
                Load::Loading => vec![div().text_size(px(12.)).text_color(c.text_muted).child("Loading…").into_any_element()],
                Load::Failed(error) => {
                    let retry = board.clone();
                    vec![
                        div()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(12.))
                            .child(div().flex_1().text_color(c.danger).child(error))
                            .child(
                                div()
                                    .id(ElementId::Name(format!("sounds-retry-{}", from.map_or(0, |id| id.get())).into()))
                                    .cursor_pointer()
                                    .text_color(c.link)
                                    .hover(|style| style.underline())
                                    .child("Retry")
                                    .on_click(move |_, _, cx| retry.update(cx, |board, cx| board.refresh(from, cx))),
                            )
                            .into_any_element(),
                    ]
                }
                Load::Ready(sounds) => sounds
                    .into_iter()
                    .filter(|sound| matches(sound))
                    .map(|sound| {
                        let previewing = previewing == Some(sound.sound_id);
                        div().w(relative(1. / 3.)).p(px(3.)).child(tile(sound, board.clone(), usable, previewing, cx)).into_any_element()
                    })
                    .collect(),
            };
            if tiles.is_empty() {
                continue;
            }
            body.push(div().px(px(3.)).pt(px(10.)).pb(px(4.)).text_size(px(12.)).font_weight(FontWeight::BOLD).text_color(c.text_muted).truncate().child(name.to_uppercase()).into_any_element());
            body.push(div().flex().flex_wrap().children(tiles).into_any_element());
        }
        if body.is_empty() {
            body.push(div().py(px(24.)).text_center().text_size(px(13.)).text_color(c.text_muted).child("No sounds match.").into_any_element());
        }

        // As tall as it can be, up to 440, above the user panel.
        let room = window.viewport_size().height - px(super::left_column_bottom_space(cx)) - px(48.);
        let popout = div()
            .id("soundboard")
            .w(px(WIDTH))
            .h(px(440.).min(room))
            .rounded(px(10.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .text_size(px(14.))
            .track_focus(&self.focus)
            .occlude()
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                    cx.stop_propagation();
                }
            }))
            .flex()
            .flex_col()
            .child(
                div()
                    .px_3()
                    .pt_3()
                    .pb_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().flex_1().child(Input::new(&self.search).prefix(Icon::new(IconName::Search).size(px(14.))).cleanable(true)))
                    .child(
                        div()
                            .id("soundboard-close")
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(|style| style.text_color(c.text))
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                            .child(Icon::new(IconName::X).size(px(16.))),
                    ),
            )
            .when_some(blocked, |this, why| this.child(div().mx_3().mb_1().px_3().py_2().rounded(px(6.)).bg(c.warning.opacity(0.15)).text_size(px(12.)).text_color(c.warning).child(why)))
            .when_some(error, |this, error| this.child(div().mx_3().mb_1().text_size(px(12.)).text_color(c.danger).child(error)))
            .child(div().id("soundboard-sounds").flex_1().min_h_0().overflow_y_scroll().px(px(9.)).pb_3().children(body))
            .child(
                div()
                    .px_3()
                    .py_2()
                    .border_t_1()
                    .border_color(c.border)
                    .text_size(px(12.))
                    .text_color(c.text_muted)
                    .child(if external { "Click to play for everyone in the call. Sounds from the bot's other servers are below." } else { "Click to play for everyone in the call." }),
            );
        div().absolute().left(px(8.)).bottom(px(super::left_column_bottom_space(cx))).child(popout).into_any_element()
    }
}
