//! A picture opened from chat, as big as the window allows, like Discord's
//! image viewer. Escape or a click outside the picture closes it.

use gpui_kit::*;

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

pub struct ImageViewer {
    picture: Option<Picture>,
    focus: FocusHandle,
}

impl ImageViewer {
    pub fn new(cx: &mut Context<Self>) -> Self {
        Self { picture: None, focus: cx.focus_handle() }
    }

    pub fn show(&mut self, picture: Picture, window: &mut Window, cx: &mut Context<Self>) {
        self.picture = Some(picture);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.picture.take().is_some() {
            cx.notify();
        }
    }
}

impl Render for ImageViewer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(picture) = self.picture.clone() else {
            return div().into_any_element();
        };
        let c = cx.colors();
        // Fits in 90% of the window across and 80% down, leaving room for
        // the link under it, and never bigger than the picture itself.
        let window_size = window.viewport_size();
        let (max_w, max_h) = (f32::from(window_size.width) * 0.9, f32::from(window_size.height) * 0.8);
        let size = match (picture.width, picture.height) {
            (Some(width), Some(height)) if width > 0 && height > 0 => {
                let (width, height) = (width as f32, height as f32);
                let scale = (max_w / width).min(max_h / height).min(1.);
                size(px(width * scale), px(height * scale))
            }
            _ => size(px(max_w), px(max_h)),
        };
        let original = picture.original.clone();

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
            .flex_col()
            .items_center()
            .justify_center()
            .gap_2()
            .child(
                div()
                    .id("image-viewer-picture")
                    .w(size.width)
                    .h(size.height)
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .child(img(picture.url).w(size.width).h(size.height).object_fit(ObjectFit::Contain)),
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
                    .on_click(move |_, _, cx| cx.open_url(&original))
                    .child("Open in Browser"),
            )
            .into_any_element()
    }
}
