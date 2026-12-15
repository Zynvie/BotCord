//! Videos, GIFs and sounds playing in chat, with controls like Discord's.
//! Without libmpv they show their picture and open in the browser.

use std::{cell::Cell, rc::Rc, sync::Arc, time::Duration, time::Instant};

use botcord_core::embeds;
use futures::StreamExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use super::rich_text::RichText;
use super::link_modal::open_link;
use crate::{
    theme::ActiveColors,
    video::{self, Options, Player, Update, Volume},
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaKind {
    Video,
    /// Plays by itself, muted and looping, with no controls.
    Gif,
    Audio,
}

/// What to play and how to show it before it plays.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    pub kind: MediaKind,
    /// What mpv plays.
    pub url: String,
    /// Opened in the browser when it can't play here.
    pub page: String,
    pub poster: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// A page like YouTube's, which mpv plays through yt-dlp.
    pub needs_ytdl: bool,
    /// For sounds, shown on their card.
    pub name: String,
    pub size: Option<u64>,
    /// A voice message's length and waveform, drawn instead of a card.
    pub voice: Option<botcord_core::embeds::Voice>,
}

impl Media {
    /// Whether it can play in the app.
    pub fn playable(&self) -> bool {
        video::available() && (!self.needs_ytdl || video::can_play_pages())
    }
}

/// What a button does when clicked.
pub type Action = Rc<dyn Fn(&mut Window, &mut App)>;

/// Opens a player full screen.
pub type Expand = Rc<dyn Fn(Entity<VideoPlayer>, &mut Window, &mut App)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Drag {
    Seek,
    Volume,
}

/// How long a GIF goes undrawn before it's paused.
const OFF_SCREEN_PAUSE: Duration = Duration::from_secs(1);

pub struct VideoPlayer {
    media: Media,
    /// The size it's shown at in chat.
    size: Size<Pixels>,
    expand: Option<Expand>,
    player: Option<Player>,
    frame: Option<Arc<RenderImage>>,
    /// The frame before, freed from the GPU once the new one is drawn.
    old_frame: Option<Arc<RenderImage>>,
    time: f64,
    duration: Option<f64>,
    paused: bool,
    ended: bool,
    buffering: bool,
    error: Option<SharedString>,
    /// Shown in the viewer rather than in chat, which sizes its frames.
    pub fullscreen: bool,
    dragging: Option<Drag>,
    seek_bar: Rc<Cell<Option<Bounds<Pixels>>>>,
    volume_bar: Rc<Cell<Option<Bounds<Pixels>>>>,
    /// When it was last drawn, to pause GIFs scrolled away.
    drawn: Cell<Instant>,
    paused_off_screen: Cell<bool>,
    _updates: Option<Task<()>>,
}

impl VideoPlayer {
    pub fn new(media: Media, size: Size<Pixels>, expand: Option<Expand>, cx: &mut Context<Self>) -> Self {
        // Frames left on the GPU are freed with the player.
        cx.on_release(|this, cx| {
            for frame in [this.frame.take(), this.old_frame.take()].into_iter().flatten() {
                cx.drop_image(frame, None);
            }
        })
        .detach();
        let mut this = Self {
            media,
            size,
            expand,
            player: None,
            frame: None,
            old_frame: None,
            time: 0.,
            duration: None,
            paused: false,
            ended: false,
            buffering: false,
            error: None,
            fullscreen: false,
            dragging: None,
            seek_bar: Rc::default(),
            volume_bar: Rc::default(),
            drawn: Cell::new(Instant::now()),
            paused_off_screen: Cell::new(false),
            _updates: None,
        };
        if this.media.kind == MediaKind::Gif && this.media.playable() {
            this.start(cx);
        }
        this
    }

    pub fn media(&self) -> &Media {
        &self.media
    }

    /// Plays it, which it can: see `toggle` for one that can't.
    fn start(&mut self, cx: &mut Context<Self>) {
        let volume = Volume::get(cx);
        let gif = self.media.kind == MediaKind::Gif;
        let options = Options {
            volume: volume.level,
            muted: gif || volume.muted,
            looping: gif,
            audio_only: self.media.kind == MediaKind::Audio,
            ytdl: self.media.needs_ytdl,
        };
        let (updates, mut received) = futures::channel::mpsc::unbounded();
        match Player::start(&self.media.url, options, updates) {
            Ok(player) => {
                self.player = Some(player);
                self.error = None;
                self.paused = false;
                self.buffering = true;
                self._updates = Some(cx.spawn(async move |this, cx| {
                    while let Some(update) = received.next().await {
                        if this.update(cx, |this, cx| this.apply(update, cx)).is_err() {
                            break;
                        }
                    }
                }));
            }
            Err(error) => {
                tracing::warn!(%error, "couldn't play a video");
                self.error = Some(error.into());
            }
        }
        cx.notify();
    }

    fn apply(&mut self, update: Update, cx: &mut Context<Self>) {
        match update {
            Update::Frame => {
                let Some(frame) = self.player.as_ref().and_then(Player::take_frame) else { return };
                let Some(buffer) = image::ImageBuffer::from_raw(frame.width, frame.height, frame.bgra) else { return };
                let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
                if let Some(old) = self.old_frame.take() {
                    cx.drop_image(old, None);
                }
                self.old_frame = self.frame.replace(image);
                self.buffering = false;
                // A GIF nobody can see stops until it's back in view.
                if self.media.kind == MediaKind::Gif
                    && !self.fullscreen
                    && self.drawn.get().elapsed() > OFF_SCREEN_PAUSE
                    && let Some(player) = &self.player
                {
                    player.set_paused(true);
                    self.paused_off_screen.set(true);
                }
            }
            Update::Time(time) => {
                self.time = time;
                self.buffering = false;
            }
            Update::Duration(duration) => self.duration = Some(duration),
            Update::Paused(paused) => self.paused = paused,
            Update::Ended(ended) => {
                self.ended = ended;
                // The last time reported is a little short of the end.
                if let (true, Some(duration)) = (ended, self.duration) {
                    self.time = duration;
                }
            }
            Update::Buffering(buffering) => self.buffering = buffering,
            Update::Failed(error) => {
                tracing::warn!(%error, url = %self.media.url, "a video stopped with an error");
                self.error = Some(error.into());
                self.buffering = false;
            }
        }
        cx.notify();
    }

    /// Plays or pauses it, or opens its page if it can't play here.
    fn toggle(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match &self.player {
            None if !self.media.playable() => open_link(&self.media.page, window, cx),
            None => self.start(cx),
            Some(player) if self.ended => {
                player.replay();
                self.ended = false;
                self.paused = false;
            }
            Some(player) => {
                self.paused = !self.paused;
                player.set_paused(self.paused);
            }
        }
        cx.notify();
    }

    /// Jumps to `fraction` of the way through.
    fn seek(&mut self, fraction: f32, cx: &mut Context<Self>) {
        if let (Some(player), Some(duration)) = (&self.player, self.duration) {
            self.time = duration * f64::from(fraction.clamp(0., 1.));
            player.seek(self.time);
            self.ended = false;
            cx.notify();
        }
    }

    fn set_volume(&mut self, fraction: f32, cx: &mut Context<Self>) {
        let level = f64::from(fraction.clamp(0., 1.)) * 100.;
        cx.set_global(Volume { level, muted: level == 0. });
        if let Some(player) = &self.player {
            player.set_volume(level);
            player.set_muted(level == 0.);
        }
        cx.notify();
    }

    fn toggle_mute(&mut self, cx: &mut Context<Self>) {
        let mut volume = Volume::get(cx);
        volume.muted = !volume.muted;
        if !volume.muted && volume.level == 0. {
            volume.level = 50.;
        }
        cx.set_global(volume);
        if let Some(player) = &self.player {
            player.set_volume(volume.level);
            player.set_muted(volume.muted);
        }
        cx.notify();
    }

    /// Moves a seek or volume drag along to where the mouse is.
    fn drag_to(&mut self, position: Point<Pixels>, cx: &mut Context<Self>) {
        let (bar, drag) = match self.dragging {
            Some(Drag::Seek) => (self.seek_bar.get(), Drag::Seek),
            Some(Drag::Volume) => (self.volume_bar.get(), Drag::Volume),
            None => return,
        };
        let Some(bar) = bar else { return };
        let fraction = f32::from(position.x - bar.left()) / f32::from(bar.size.width).max(1.);
        match drag {
            Drag::Seek => self.seek(fraction, cx),
            Drag::Volume => self.set_volume(fraction, cx),
        }
    }

    /// Draws it at `size`. `corner` is the button in the bottom right:
    /// full screen in chat, back in the viewer.
    pub fn view(
        &self,
        this: Entity<Self>,
        size: Size<Pixels>,
        corner: Option<(IconName, Action)>,
        window: &mut Window,
        cx: &App,
    ) -> AnyElement {
        self.drawn.set(Instant::now());
        if self.paused_off_screen.replace(false)
            && let Some(player) = &self.player
        {
            player.set_paused(false);
        }
        if let Some(player) = &self.player {
            let scale = window.scale_factor();
            player.set_max_size((f32::from(size.width) * scale) as u32, (f32::from(size.height) * scale) as u32);
        }
        match self.media.kind {
            MediaKind::Audio if self.media.voice.is_some() => self.voice_view(this, window, cx),
            MediaKind::Audio => self.audio_view(this, window, cx),
            MediaKind::Gif => self.gif_view(size, cx),
            MediaKind::Video => self.video_view(this, size, corner, window, cx),
        }
    }

    /// The newest frame, else the poster.
    fn picture(&self, size: Size<Pixels>, radius: Pixels) -> Option<AnyElement> {
        let source: ImageSource = match (&self.frame, &self.media.poster) {
            (Some(frame), _) => frame.clone().into(),
            (None, Some(poster)) => SharedString::from(poster.clone()).into(),
            (None, None) => return None,
        };
        Some(
            img(source)
                .w(size.width)
                .h(size.height)
                .aspect_ratio(f32::from(size.width) / f32::from(size.height))
                .rounded(radius)
                .object_fit(ObjectFit::Contain)
                .into_any_element(),
        )
    }

    fn gif_view(&self, size: Size<Pixels>, cx: &App) -> AnyElement {
        let page = self.media.page.clone();
        let playing = self.player.is_some();
        div()
            .id("gif")
            .relative()
            .w(size.width)
            .h(size.height)
            .rounded(px(8.))
            .bg(cx.colors().sidebar)
            .children(self.picture(size, px(8.)))
            // Without libmpv it's only the still picture, which links to it.
            .when(!playing, |this| {
                this.cursor_pointer()
                    .on_click(move |_, window, cx| open_link(&page, window, cx))
                    .child(badge("GIF"))
            })
            .into_any_element()
    }

    fn video_view(
        &self,
        this: Entity<Self>,
        size: Size<Pixels>,
        corner: Option<(IconName, Action)>,
        window: &mut Window,
        cx: &App,
    ) -> AnyElement {
        let id = this.entity_id().as_u64();
        let group: SharedString = format!("video-{id}").into();
        let started = self.player.is_some();
        let toggle = {
            let this = this.clone();
            move |_: &ClickEvent, window: &mut Window, cx: &mut App| this.update(cx, |this, cx| this.toggle(window, cx))
        };
        let center = if let Some(error) = &self.error {
            let page = self.media.page.clone();
            Some(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap_1()
                    .p_3()
                    .rounded(px(8.))
                    .bg(hsla(0., 0., 0., 0.7))
                    .text_size(px(13.))
                    .text_color(white())
                    .child("Couldn't play this video")
                    .child(div().text_color(hsla(0., 0., 1., 0.6)).child(error.clone()))
                    .child(
                        div()
                            .id(("video-open", id))
                            .text_color(cx.colors().link)
                            .cursor_pointer()
                            .hover(|style| style.underline())
                            .on_click(move |_, window, cx| {
                                cx.stop_propagation();
                                open_link(&page, window, cx)
                            })
                            .child("Open in Browser"),
                    )
                    .into_any_element(),
            )
        } else if !started {
            Some(round_button(IconName::Play, px(56.)).into_any_element())
        } else if self.ended {
            Some(round_button(IconName::RotateCcw, px(56.)).into_any_element())
        } else if self.buffering {
            Some(spinner(id).into_any_element())
        } else {
            None
        };
        // Always shown while paused or being dragged; else on hover.
        let pinned = self.paused || self.ended || self.dragging.is_some();
        let controls = (started && self.error.is_none()).then(|| {
            div()
                .absolute()
                .left_0()
                .right_0()
                .bottom_0()
                .when(!pinned, |this| {
                    this.invisible().group_hover(group.clone(), |mut style| {
                        style.visibility = Some(Visibility::Visible);
                        style
                    })
                })
                .child(self.controls(this.clone(), corner, true, cx))
        });

        div()
            .id(("video", id))
            .group(group)
            .relative()
            .flex_none()
            .w(size.width)
            .h(size.height)
            .rounded(px(8.))
            .bg(black())
            .cursor_pointer()
            .on_click(toggle)
            .children(self.picture(size, px(8.)))
            .children(center.map(|center| div().absolute().inset_0().flex().items_center().justify_center().child(center)))
            .children(controls)
            .children(self.drag_listener(this, window))
            .into_any_element()
    }

    /// While dragging a bar, follows the mouse anywhere in the window.
    fn drag_listener(&self, this: Entity<Self>, _window: &mut Window) -> Option<impl IntoElement> {
        self.dragging?;
        Some(
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    let moved = this.clone();
                    window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            moved.update(cx, |this, cx| this.drag_to(event.position, cx));
                        }
                    });
                    let released = this.clone();
                    window.on_mouse_event(move |_: &MouseUpEvent, phase, _, cx| {
                        if phase == DispatchPhase::Capture {
                            released.update(cx, |this, cx| {
                                this.dragging = None;
                                cx.notify();
                            });
                        }
                    });
                },
            )
            .absolute()
            .size_0(),
        )
    }

    /// Play, time, seek bar, volume and the corner button.
    fn controls(
        &self,
        this: Entity<Self>,
        corner: Option<(IconName, Action)>,
        over_video: bool,
        cx: &App,
    ) -> impl IntoElement {
        let c = cx.colors();
        let id = this.entity_id().as_u64();
        let fraction = self.duration.filter(|duration| *duration > 0.).map_or(0., |duration| (self.time / duration) as f32);
        let volume = Volume::get(cx);
        let volume_fraction = if volume.muted { 0. } else { (volume.level / 100.) as f32 };
        let play_icon = if self.ended {
            IconName::RotateCcw
        } else if self.paused || self.player.is_none() {
            IconName::Play
        } else {
            IconName::Pause
        };
        let volume_icon = match volume_fraction {
            0. => IconName::VolumeX,
            level if level < 0.5 => IconName::Volume1,
            _ => IconName::Volume2,
        };
        let time = format!(
            "{} / {}",
            clock(self.time),
            self.duration.map_or_else(|| "-:--".to_owned(), clock)
        );
        let text = if over_video { white() } else { c.text };

        let button = |name: &'static str, icon: IconName| {
            div()
                .id((name, id))
                .flex_none()
                .size(px(28.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(4.))
                .cursor_pointer()
                .text_color(text.opacity(0.85))
                .hover(|style| style.text_color(text))
                .child(Icon::new(icon).size(px(18.)))
        };
        let play = {
            let this = this.clone();
            button("video-play", play_icon).on_click(move |_, window, cx| {
                cx.stop_propagation();
                this.update(cx, |this, cx| this.toggle(window, cx));
            })
        };
        let seek = bar(
            ("video-seek", id),
            fraction,
            c.accent,
            self.seek_bar.clone(),
            this.clone(),
            Drag::Seek,
        )
        .flex_1();
        let mute = {
            let this = this.clone();
            button("video-mute", volume_icon).on_click(move |_, _, cx| {
                cx.stop_propagation();
                this.update(cx, |this, cx| this.toggle_mute(cx));
            })
        };
        let volume_group: SharedString = format!("video-volume-{id}").into();
        let volume_bar = div()
            .w(px(64.))
            .when(self.dragging != Some(Drag::Volume), |this| {
                this.invisible().group_hover(volume_group.clone(), |mut style| {
                    style.visibility = Some(Visibility::Visible);
                    style
                })
            })
            .child(bar(("video-volume-bar", id), volume_fraction, text, self.volume_bar.clone(), this.clone(), Drag::Volume));
        let corner = corner.map(|(icon, action)| {
            button("video-corner", icon).on_click(move |_, window, cx| {
                cx.stop_propagation();
                action(window, cx);
            })
        });

        div()
            .h(px(40.))
            .px_2()
            .flex()
            .items_center()
            .gap_2()
            .when(over_video, |this| {
                this.rounded_b(px(8.)).bg(linear_gradient(
                    0.,
                    linear_color_stop(hsla(0., 0., 0., 0.75), 0.),
                    linear_color_stop(hsla(0., 0., 0., 0.), 1.),
                ))
            })
            // Clicks here are for the controls, not play and pause.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(play)
            .child(
                div()
                    .flex_none()
                    .text_size(px(12.))
                    .font_family("monospace")
                    .text_color(text)
                    .child(time),
            )
            .child(seek)
            .child(div().id(("video-volume", id)).group(volume_group).flex().items_center().child(mute).child(volume_bar))
            .children(corner)
    }

    /// A sound: its file card with a player bar under it, like Discord's.
    /// A voice message, as Discord draws one: a round play button, the
    /// waveform filling in as it plays, and the time left.
    fn voice_view(&self, this: Entity<Self>, window: &mut Window, cx: &App) -> AnyElement {
        const BARS: usize = 40;
        let c = cx.colors();
        let id = this.entity_id().as_u64();
        let Some(voice) = &self.media.voice else { return div().into_any_element() };
        let length = self.duration.unwrap_or(voice.seconds).max(0.1);
        let played = if self.player.is_some() { (self.time / length).clamp(0., 1.) as f32 } else { 0. };
        let playing = self.player.is_some() && !self.paused && !self.ended;
        // The samples, squeezed or stretched to the bars drawn.
        let samples = &voice.waveform;
        let heights: Vec<f32> = (0..BARS)
            .map(|bar| {
                if samples.is_empty() {
                    return 0.2;
                }
                let from = bar * samples.len() / BARS;
                let to = ((bar + 1) * samples.len() / BARS).max(from + 1).min(samples.len());
                let peak = samples[from..to].iter().copied().max().unwrap_or(0);
                (f32::from(peak) / 255.).clamp(0.12, 1.)
            })
            .collect();
        let left = if self.player.is_some() { (length - self.time).max(0.) } else { voice.seconds };
        let toggle = this.clone();
        let seek = this.clone();
        let recorded = self.seek_bar.clone();
        div()
            .w(px(320.))
            .max_w_full()
            .h(px(56.))
            .px_3()
            .flex()
            .items_center()
            .gap_3()
            .rounded(px(28.))
            .bg(c.sidebar)
            .border_1()
            .border_color(c.border)
            .child(
                div()
                    .id(("voice-play", id))
                    .flex_none()
                    .size(px(36.))
                    .rounded_full()
                    .bg(c.accent)
                    .flex()
                    .items_center()
                    .justify_center()
                    .cursor_pointer()
                    .hover(|style| style.opacity(0.85))
                    .on_click(move |_, window, cx| {
                        cx.stop_propagation();
                        toggle.update(cx, |this, cx| this.toggle(window, cx));
                    })
                    .child(Icon::new(if playing { IconName::Pause } else { IconName::Play }).size(px(16.)).text_color(white())),
            )
            .child(
                div()
                    .id(("voice-wave", id))
                    .relative()
                    .flex_1()
                    .h(px(28.))
                    .flex()
                    .items_center()
                    .justify_between()
                    .cursor_pointer()
                    .on_mouse_down(MouseButton::Left, move |event, _, cx| {
                        cx.stop_propagation();
                        seek.update(cx, |this, cx| {
                            if this.player.is_none() {
                                return;
                            }
                            this.dragging = Some(Drag::Seek);
                            this.drag_to(event.position, cx);
                        });
                    })
                    .children(heights.iter().enumerate().map(|(bar, height)| {
                        let lit = (bar as f32 + 0.5) / BARS as f32 <= played;
                        div().w(px(3.)).h(relative(*height)).rounded_full().bg(if lit { c.text } else { c.text_muted.opacity(0.45) })
                    }))
                    .child(canvas(move |bounds, _, _| recorded.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0()),
            )
            .child(div().flex_none().w(px(36.)).text_size(px(12.)).text_color(c.text_muted).child(clock(left)))
            .when_some(self.error.clone(), |this, _| this.border_color(c.danger))
            .children(self.drag_listener(this, window))
            .into_any_element()
    }

    fn audio_view(&self, this: Entity<Self>, window: &mut Window, cx: &App) -> AnyElement {
        let c = cx.colors();
        let id = this.entity_id().as_u64();
        let url = self.media.page.clone();
        let size = self.media.size.map(embeds::format_size).unwrap_or_default();
        div()
            .w(px(432.))
            .max_w_full()
            .p_3()
            .rounded(px(8.))
            .border_1()
            .border_color(c.border)
            .bg(c.sidebar)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_3()
                    .child(Icon::new(IconName::Music).size(px(30.)).text_color(c.text_muted))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div().truncate().text_size(px(16.)).child(
                                    RichText::new(SharedString::from(format!("audio-name-{id}")))
                                        .link(&self.media.name, self.media.page.clone()),
                                ),
                            )
                            .child(div().text_size(px(12.)).text_color(c.text_muted).child(size)),
                    )
                    .child(
                        div()
                            .id(("audio-download", id))
                            .p_1()
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(|style| style.text_color(c.text))
                            .on_click(move |_, window, cx| open_link(&url, window, cx))
                            .child(Icon::new(IconName::Download).size(px(24.))),
                    ),
            )
            .child(
                div()
                    .mt_2()
                    .rounded(px(6.))
                    .bg(c.chat)
                    .child(self.controls(this.clone(), None, false, cx)),
            )
            .when_some(self.error.clone(), |this, error| {
                this.child(div().mt_1().text_size(px(12.)).text_color(c.danger).child(format!("Couldn't play this: {error}")))
            })
            .children(self.drag_listener(this, window))
            .into_any_element()
    }
}

impl Render for VideoPlayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        let corner = self.expand.clone().map(|expand| {
            let this = this.clone();
            let action: Action = Rc::new(move |window, cx| expand(this.clone(), window, cx));
            (IconName::Maximize, action)
        });
        // While full screen, the viewer sizes the frames.
        if self.fullscreen {
            return self.picture(self.size, px(8.)).unwrap_or_else(|| div().w(self.size.width).h(self.size.height).into_any_element());
        }
        self.view(this, self.size, corner, window, cx)
    }
}

/// A seek or volume bar: a thin line, filled up to `fraction`, that can be
/// clicked or dragged.
fn bar(
    id: impl Into<ElementId>,
    fraction: f32,
    fill: Hsla,
    bounds: Rc<Cell<Option<Bounds<Pixels>>>>,
    this: Entity<VideoPlayer>,
    drag: Drag,
) -> Stateful<Div> {
    let recorded = bounds.clone();
    div()
        .id(id)
        .relative()
        .h(px(16.))
        .flex()
        .items_center()
        .cursor_pointer()
        .on_mouse_down(MouseButton::Left, move |event, _, cx| {
            cx.stop_propagation();
            this.update(cx, |this, cx| {
                this.dragging = Some(drag);
                this.drag_to(event.position, cx);
            });
        })
        .child(
            div()
                .relative()
                .w_full()
                .h(px(4.))
                .rounded_full()
                .bg(hsla(0., 0., 1., 0.25))
                .child(div().absolute().left_0().top_0().bottom_0().w(relative(fraction.clamp(0., 1.))).rounded_full().bg(fill)),
        )
        .child(canvas(move |bounds, _, _| recorded.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0())
}

fn round_button(icon: IconName, size: Pixels) -> Div {
    div()
        .size(size)
        .rounded_full()
        .bg(hsla(0., 0., 0., 0.6))
        .flex()
        .items_center()
        .justify_center()
        .child(Icon::new(icon).size(size * 0.45).text_color(white()))
}

fn spinner(id: u64) -> impl IntoElement {
    Icon::new(IconName::LoaderCircle).size(px(40.)).text_color(white()).with_animation(
        ("video-spinner", id),
        Animation::new(Duration::from_secs(1)).repeat(),
        |icon, delta| icon.transform(Transformation::rotate(percentage(delta))),
    )
}

pub fn badge(text: &'static str) -> impl IntoElement {
    div()
        .absolute()
        .top(px(6.))
        .left(px(6.))
        .px_1()
        .rounded(px(4.))
        .bg(hsla(0., 0., 0., 0.6))
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .text_color(white())
        .child(text)
}

/// Seconds as Discord writes them: 1:05, or 1:02:03.
fn clock(seconds: f64) -> String {
    let seconds = seconds.max(0.).floor() as u64;
    let (hours, minutes, seconds) = (seconds / 3600, seconds / 60 % 60, seconds % 60);
    if hours > 0 { format!("{hours}:{minutes:02}:{seconds:02}") } else { format!("{minutes}:{seconds:02}") }
}

#[cfg(test)]
mod tests {
    use super::clock;

    #[test]
    fn writes_times_like_discord() {
        assert_eq!(clock(0.4), "0:00");
        assert_eq!(clock(65.9), "1:05");
        assert_eq!(clock(3723.), "1:02:03");
    }
}
