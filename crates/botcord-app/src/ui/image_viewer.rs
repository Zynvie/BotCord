//! A picture or video opened from chat, as big as the window allows, like
//! Discord's viewer. Escape or a click outside it closes it.

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::*;
use crate::zoom::px;

use super::video_player::{Action, VideoPlayer};
use super::link_modal::open_link;
use crate::theme::ActiveColors;

/// A picture to show: where it is, and its size if known.
#[derive(Clone)]
pub struct Picture {
    pub url: SharedString,
    /// Opened by "Open in Browser": the original, not a resized copy.
    pub original: SharedString,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

enum Shown {
    Picture(Picture),
    /// Keeps playing where it was, just bigger.
    Video(Entity<VideoPlayer>),
}

pub struct ImageViewer {
    shown: Option<Shown>,
    focus: FocusHandle,
    /// Draws the viewer again with each new frame of the video shown.
    _watching: Option<Subscription>,
}

impl ImageViewer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self { shown: None, focus: cx.focus_handle(), _watching: None }
    }

    pub fn show(&mut self, picture: Picture, window: &mut Window, cx: &mut Context<Self>) {
        self.close(cx);
        self.shown = Some(Shown::Picture(picture));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    pub fn show_video(&mut self, player: Entity<VideoPlayer>, window: &mut Window, cx: &mut Context<Self>) {
        self.close(cx);
        player.update(cx, |player, cx| {
            player.fullscreen = true;
            cx.notify();
        });
        self._watching = Some(cx.observe(&player, |_, _, cx| cx.notify()));
        self.shown = Some(Shown::Video(player));
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self._watching = None;
        match self.shown.take() {
            Some(Shown::Video(player)) => player.update(cx, |player, cx| {
                player.fullscreen = false;
                cx.notify();
            }),
            Some(Shown::Picture(_)) => {}
            None => return,
        }
        cx.notify();
    }
}

/// `width` × `height` shrunk to fit in `max`, and never grown.
fn fit(width: Option<u32>, height: Option<u32>, max: Size<Pixels>, grow: bool) -> Size<Pixels> {
    match (width, height) {
        (Some(width), Some(height)) if width > 0 && height > 0 => {
            let (width, height) = (width as f32, height as f32);
            let scale = (f32::from(max.width) / width).min(f32::from(max.height) / height);
            let scale = if grow { scale } else { scale.min(1.) };
            size(px(width * scale), px(height * scale))
        }
        _ => max,
    }
}

impl Render for ImageViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(shown) = &self.shown else {
            return div().into_any_element();
        };
        let c = cx.colors();
        // Fits in 90% of the window across and 80% down, leaving room for
        // the link under it.
        let window_size = window.viewport_size();
        let max = size(window_size.width * 0.9, window_size.height * 0.8);

        let content = match shown {
            Shown::Picture(picture) => {
                let size = fit(picture.width, picture.height, max, false);
                let original = picture.original.clone();
                div()
                    .flex()
                    .flex_col()
                    .gap_2()
                    .child(
                        div()
                            .id("image-viewer-picture")
                            .w(size.width)
                            .h(size.height)
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(img(picture.url.clone()).w(size.width).h(size.height).object_fit(ObjectFit::Contain)),
                    )
                    .child(
                        div()
                            .id("image-viewer-open")
                            .w(size.width)
                            .text_size(px(14.))
                            .text_color(c.text_muted)
                            .cursor_pointer()
                            .hover(|style| style.text_color(gpui_kit::white()).underline())
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(move |_, window, cx| open_link(&original, window, cx))
                            .child("Open in Browser"),
                    )
                    .into_any_element()
            }
            Shown::Video(player) => {
                let media = player.read(cx).media().clone();
                // Videos fill the space, even small ones.
                let max = size(window_size.width * 0.9, window_size.height * 0.9);
                let size = fit(media.width, media.height, max, true);
                let viewer = cx.entity();
                let back: Action =
                    Rc::new(move |_, cx| viewer.update(cx, |viewer, cx| viewer.close(cx)));
                div()
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(player.read(cx).view(player.clone(), size, Some((IconName::Minimize, back)), window, cx))
                    .into_any_element()
            }
        };

        div()
            .id("image-viewer")
            .absolute()
            .inset_0()
            .occlude()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                    cx.stop_propagation();
                }
            }))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, _, _, cx| this.close(cx)))
            .bg(hsla(0., 0., 0., 0.85))
            .flex()
            .items_center()
            .justify_center()
            .child(content)
            .into_any_element()
    }
}
