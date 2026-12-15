//! Playing audio into a call: what's on now, what's next, and adding files
//! or links. Opens above the user panel from the call's music button.

use std::time::{Duration, Instant};

use botcord_voice::Source;
use gpui_kit::assets::IconName;
use gpui_kit::component::{Icon, Sizable as _};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use super::{slider::Slider, tooltip::{Tooltip, TooltipExt as _}};
use crate::{theme::ActiveColors, voice::{AppVoice, VoiceModel}};

struct Players(Entity<VoicePlayer>);

impl Global for Players {}

pub struct VoicePlayer {
    open: bool,
    link: Entity<InputState>,
    /// Where the seek bar is held while it's dragged, from 0 to 1.
    scrub: Option<f32>,
    /// A time typed to jump to, shown in place of the clock.
    jump: Entity<InputState>,
    jumping: bool,
    /// The pointer is over the time bar, which then shows a knob to seek.
    over_bar: bool,
    focus: FocusHandle,
    _subscriptions: Vec<Subscription>,
}

/// Opens or closes the player; while it's popped out, brings its window
/// to the front.
pub fn toggle(window: &mut Window, cx: &mut App) {
    if super::player_window::is_open(cx) {
        super::player_window::open(cx);
        return;
    }
    let Some(player) = cx.try_global::<Players>().map(|players| players.0.clone()) else { return };
    player.update(cx, |player, cx| {
        player.open = !player.open;
        if player.open {
            player.link.update(cx, |link, cx| link.focus(window, cx));
        }
        cx.notify();
    });
    if is_open(cx) {
        super::soundboard::close(cx);
    }
}

/// Opens the small player again, once its window closes.
pub fn show(cx: &mut App) {
    let in_call = cx.try_global::<crate::session::AppSession>().is_some_and(|session| session.0.read(cx).call.is_some());
    let Some(player) = cx.try_global::<Players>().map(|players| players.0.clone()) else { return };
    player.update(cx, |player, cx| {
        player.open = in_call;
        cx.notify();
    });
}

pub fn is_open(cx: &App) -> bool {
    cx.try_global::<Players>().is_some_and(|players| players.0.read(cx).open)
}

impl VoicePlayer {
    pub fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        cx.set_global(Players(cx.entity()));
        let link = cx.new(|cx| InputState::new(window, cx).placeholder("Paste a link: YouTube, Spotify, SoundCloud, a playlist…"));
        let jump = cx.new(|cx| InputState::new(window, cx).placeholder("1:23"));
        let subscriptions = vec![
            cx.subscribe_in(&link, window, |this, _, event: &InputEvent, window, cx| {
                match event {
                    InputEvent::PressEnter { .. } => this.add_link(window, cx),
                    InputEvent::Change => cx.notify(),
                    _ => {}
                }
            }),
            cx.subscribe_in(&jump, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.jump(window, cx),
                InputEvent::Blur => {
                    this.jumping = false;
                    cx.notify();
                }
                _ => {}
            }),
        ];
        // Hanging up closes it.
        if let Some(session) = cx.try_global::<crate::session::AppSession>().map(|session| session.0.clone()) {
            cx.observe(&session, |this, session, cx| {
                if session.read(cx).call.is_none() {
                    if this.open {
                        this.open = false;
                        cx.notify();
                    }
                    super::player_window::close(cx);
                }
            })
            .detach();
        }
        Self { open: false, link, scrub: None, jump, jumping: false, over_bar: false, focus: cx.focus_handle(), _subscriptions: subscriptions }
    }

    fn voice(cx: &App) -> Option<Entity<VoiceModel>> {
        cx.try_global::<AppVoice>().map(|voice| voice.0.clone())
    }

    fn add_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.link.read(cx).value().trim().to_owned();
        if url.is_empty() {
            return;
        }
        let Some(voice) = Self::voice(cx) else { return };
        voice.update(cx, |voice, cx| voice.add(Source::Link(url), cx));
        self.link.update(cx, |link, cx| link.set_value("", window, cx));
    }

    /// Starts typing a time to jump to.
    fn start_jump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.jumping = true;
        self.jump.update(cx, |jump, cx| {
            jump.set_value("", window, cx);
            jump.focus(window, cx);
        });
        cx.notify();
    }

    fn jump(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = self.jump.read(cx).value().to_string();
        self.jumping = false;
        if let (Some(to), Some(voice)) = (parse_time(&typed), Self::voice(cx)) {
            voice.update(cx, |voice, cx| voice.seek(to, cx));
        }
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Play".into()) });
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            cx.update(|cx| {
                if let Some(voice) = Self::voice(cx) {
                    voice.update(cx, |voice, cx| voice.add_files(paths, cx));
                }
            });
        })
        .detach();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.open = false;
        cx.notify();
    }
}

/// Reads `1:23`, `1:02:03` or `83` (seconds).
fn parse_time(text: &str) -> Option<Duration> {
    let mut seconds = 0u64;
    let parts: Vec<&str> = text.trim().split(':').collect();
    if parts.len() > 3 || parts.iter().any(|part| part.trim().is_empty()) {
        return None;
    }
    for part in parts {
        seconds = seconds * 60 + part.trim().parse::<u64>().ok()?;
    }
    Some(Duration::from_secs(seconds))
}

fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    if seconds >= 3600 { format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60) } else { format!("{}:{:02}", seconds / 60, seconds % 60) }
}

fn control(id: &'static str, icon: IconName, tip: &'static str, enabled: bool, cx: &App, on_click: impl Fn(&mut App) + 'static) -> impl IntoElement {
    let c = cx.colors();
    div()
        .id(id)
        .size(px(32.))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .text_color(c.text)
        .when(!enabled, |this| this.opacity(0.4))
        .when(enabled, |this| this.cursor_pointer().hover(move |style| style.bg(c.hover)))
        .when(enabled, |this| this.on_click(move |_, _, cx| on_click(cx)))
        .child(Icon::new(icon).size(px(18.)))
        .with_tooltip(ElementId::Name(format!("{id}-tip").into()), Tooltip::text(tip))
}

impl Render for VoicePlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(voice_entity) = Self::voice(cx).filter(|_| self.open) else { return div().into_any_element() };
        let c = cx.colors();
        let voice = voice_entity.read(cx);
        let queue = &voice.queue;
        let now = Instant::now();
        let has_current = queue.current.is_some();

        let now_playing = match &queue.current {
            Some(track) => {
                let info = track.info.clone().unwrap_or_default();
                let loading = track.info.is_none();
                let duration = info.duration.filter(|duration| !duration.is_zero());
                let position = match (self.scrub, duration) {
                    (Some(at), Some(duration)) => duration.mul_f32(at),
                    _ => queue.position(now),
                };
                let progress = duration.map_or(0., |duration| position.as_secs_f32() / duration.as_secs_f32());
                let subtitle = if loading { "Loading…".to_owned() } else { info.artist.clone().unwrap_or_else(|| track.source.label()) };
                div()
                    .flex()
                    .flex_col()
                    .gap_1()
                    .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).truncate().child(track.title()))
                    .child(div().text_size(px(12.)).text_color(c.text_muted).truncate().child(subtitle))
                    .child(
                        div()
                            .id("player-progress")
                            .on_hover(cx.listener(|this, over: &bool, _, cx| {
                                this.over_bar = *over;
                                cx.notify();
                            }))
                            .mt_1()
                            .flex()
                            .items_center()
                            .gap_2()
                            .text_size(px(11.))
                            .text_color(c.text_muted)
                            .child(if self.jumping {
                                div().w(px(56.)).child(Input::new(&self.jump).small()).into_any_element()
                            } else {
                                div()
                                    .id("player-position")
                                    .min_w(px(28.))
                                    .when(duration.is_some() && !loading, |this| {
                                        this.cursor_pointer().hover(|style| style.text_color(c.text)).on_click(cx.listener(|this, _, window, cx| this.start_jump(window, cx)))
                                    })
                                    .child(clock(position))
                                    .with_tooltip("player-position-tip", Tooltip::text("Go to a Time"))
                                    .into_any_element()
                            })
                            .child(match duration.filter(|_| !loading && (self.over_bar || self.scrub.is_some())) {
                                Some(duration) => {
                                    let (scrub, seek, voice) = (cx.entity(), cx.entity(), voice_entity.clone());
                                    Slider::new("player-seek", progress, move |at, _, cx| {
                                        scrub.update(cx, |this, cx| {
                                            this.scrub = Some(at);
                                            cx.notify();
                                        });
                                    })
                                    .on_release(move |at, _, cx| {
                                        seek.update(cx, |this, cx| {
                                            this.scrub = None;
                                            cx.notify();
                                        });
                                        voice.update(cx, |voice, cx| voice.seek(duration.mul_f32(at), cx));
                                    })
                                    .into_any_element()
                                }
                                // A plain bar until hovered, then a slider to seek with.
                                None => div()
                                    .flex_1()
                                    .h(px(20.))
                                    .flex()
                                    .items_center()
                                    .child(div().w_full().h(px(4.)).rounded_full().bg(c.selected).child(div().h_full().w(relative(progress.clamp(0., 1.))).rounded_full().bg(c.accent)))
                                    .into_any_element(),
                            })
                            .child(duration.map_or_else(|| "--:--".to_owned(), clock)),
                    )
                    .into_any_element()
            }
            None => div()
                .py_2()
                .text_size(px(13.))
                .text_color(c.text_muted)
                .child("Nothing playing. Add a file or paste a link below.")
                .into_any_element(),
        };

        let (pause, skip, stop) = (voice_entity.clone(), voice_entity.clone(), voice_entity.clone());
        let paused = queue.paused;
        let controls = div()
            .flex()
            .items_center()
            .gap_1()
            .child(
                control("player-pause", if paused || !has_current { IconName::Play } else { IconName::Pause }, if paused { "Resume" } else { "Pause" }, has_current, cx, move |cx| pause.update(cx, |voice, cx| voice.toggle_pause(cx))),
            )
            .child(control("player-skip", IconName::SkipForward, "Skip", has_current, cx, move |cx| skip.update(cx, |voice, cx| voice.skip(cx))))
            .child(control("player-stop", IconName::Square, "Stop and Clear Queue", has_current, cx, move |cx| stop.update(cx, |voice, cx| voice.stop(cx))))
            .child(div().w(px(8.)))
            .child(Icon::new(if voice.volume == 0. { IconName::VolumeX } else { IconName::Volume2 }).size(px(16.)).text_color(c.text_muted))
            .child({
                let voice = voice_entity.clone();
                Slider::new("player-volume", voice_entity.read(cx).volume / 2., move |value, _, cx| {
                    // Snaps to 100% near the middle, like Discord's.
                    let volume = if (value - 0.5).abs() < 0.02 { 1. } else { value * 2. };
                    voice.update(cx, |voice, cx| voice.set_volume(volume, cx));
                })
            })
            .child(div().w(px(40.)).text_size(px(12.)).text_color(c.text_muted).text_right().child(format!("{}%", (voice.volume * 100.).round())));

        let upcoming: Vec<AnyElement> = queue
            .upcoming
            .iter()
            .enumerate()
            .map(|(ix, track)| {
                let (id, remove) = (track.id, voice_entity.clone());
                div()
                    .id(ElementId::Name(format!("queued-{id}").into()))
                    .group("queued")
                    .h(px(32.))
                    .px_2()
                    .flex()
                    .items_center()
                    .gap_2()
                    .rounded(px(6.))
                    .hover(|style| style.bg(c.hover))
                    .text_size(px(13.))
                    .child(div().w(px(16.)).flex_none().text_color(c.text_muted).child((ix + 1).to_string()))
                    .child(div().flex_1().truncate().child(track.title()))
                    .child(
                        div()
                            .id(ElementId::Name(format!("unqueue-{id}").into()))
                            .invisible()
                            .group_hover("queued", |style| style.visible())
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(|style| style.text_color(c.text))
                            .on_click(move |_, _, cx| remove.update(cx, |voice, cx| voice.remove(id, cx)))
                            .child(Icon::new(IconName::X).size(px(14.)))
                            .with_tooltip(ElementId::Name(format!("unqueue-tip-{id}").into()), Tooltip::text("Remove")),
                    )
                    .into_any_element()
            })
            .collect();

        let error = voice.error.clone();
        let opening = voice.opening_lists > 0;
        let link_empty = self.link.read(cx).value().trim().is_empty();
        // Without a Spotify account, Spotify songs are a guess from YouTube.
        let spotify_link = |source: &Source| matches!(source, Source::Link(url) if botcord_voice::spotify::is_spotify(url));
        let refused = botcord_voice::spotify_account::connected() && botcord_voice::spotify_account::refused();
        let guessing = (!botcord_voice::spotify_account::connected() || refused)
            && (botcord_voice::spotify::is_spotify(self.link.read(cx).value().trim()) || voice.queue.current.as_ref().is_some_and(|track| spotify_link(&track.source)));
        let room = window.viewport_size().height - px(super::left_column_bottom_space(cx)) - px(48.);

        let popout = div()
            .id("voice-player")
            .w_full()
            .max_h(px(520.).min(room))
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
                    .px_4()
                    .pt_3()
                    .pb_2()
                    .flex()
                    .items_center()
                    .gap_1()
                    .child(div().flex_1().font_weight(FontWeight::SEMIBOLD).text_size(px(12.)).text_color(c.text_muted).child("PLAY AUDIO"))
                    .child(
                        div()
                            .id("player-pop-out")
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .rounded(px(4.))
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(move |style| style.text_color(c.text).bg(c.hover))
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.close(cx);
                                super::player_window::open(cx);
                            }))
                            .child(Icon::new(IconName::ExternalLink).size(px(15.)))
                            .with_tooltip("player-pop-out-tip", Tooltip::text("Pop Out")),
                    )
                    .child(
                        div()
                            .id("player-close")
                            .size(px(24.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(|style| style.text_color(c.text))
                            .on_click(cx.listener(|this, _, _, cx| this.close(cx)))
                            .child(Icon::new(IconName::X).size(px(16.))),
                    ),
            )
            .child(div().px_4().child(now_playing))
            .child(div().px_3().pt_2().child(controls))
            .when(opening, |this| this.child(div().px_4().pt_2().text_size(px(12.)).text_color(c.text_muted).child("Reading the playlist…")))
            .when_some(error, |this, error| this.child(div().px_4().pt_2().text_size(px(12.)).text_color(c.danger).child(error)))
            .when(guessing, |this| {
                this.child(
                    div()
                        .mx_4()
                        .mt_2()
                        .p_2()
                        .flex()
                        .gap_2()
                        .rounded(px(6.))
                        .bg(c.warning.opacity(0.12))
                        .text_size(px(12.))
                        .text_color(c.warning)
                        .child(Icon::new(IconName::TriangleAlert).size(px(14.)).flex_none().mt(px(1.)))
                        .child(div().flex_1().min_w_0().child(if refused { super::player_window::REFUSED_WARNING } else { "Without Spotify connected, Spotify songs are found on YouTube and might be the wrong one. Connect Spotify Premium in Settings → Voice & Audio to play the real song, and albums and playlists." })),
                )
            })
            .when(!upcoming.is_empty(), |this| {
                this.child(div().px_4().pt_3().pb_1().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text_muted).child(format!("UP NEXT — {}", upcoming.len())))
                    .child(div().id("player-queue").px_2().max_h(px(200.)).overflow_y_scroll().children(upcoming))
            })
            .child(
                div()
                    .mt_3()
                    .p_3()
                    .border_t_1()
                    .border_color(c.border)
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div().flex().gap_2().items_center().child(div().flex_1().child(Input::new(&self.link).cleanable(true))).child(
                            div()
                                .id("player-add-link")
                                .px_3()
                                .h(px(32.))
                                .flex()
                                .items_center()
                                .rounded(px(6.))
                                .bg(c.accent)
                                .text_color(white())
                                .text_size(px(13.))
                                .font_weight(FontWeight::MEDIUM)
                                .when(link_empty, |this| this.opacity(0.5))
                                .when(!link_empty, |this| this.cursor_pointer().hover(|style| style.opacity(0.85)))
                                .on_click(cx.listener(|this, _, window, cx| this.add_link(window, cx)))
                                .child("Add"),
                        ),
                    )
                    .child(
                        div()
                            .id("player-add-files")
                            .h(px(32.))
                            .flex()
                            .items_center()
                            .justify_center()
                            .gap_2()
                            .rounded(px(6.))
                            .bg(c.selected)
                            .cursor_pointer()
                            .hover(|style| style.bg(c.hover))
                            .text_size(px(13.))
                            .font_weight(FontWeight::MEDIUM)
                            .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx)))
                            .child(Icon::new(IconName::Upload).size(px(16.)))
                            .child("Choose Files"),
                    ),
            );
        super::above_user_panel(popout, cx)
    }
}
