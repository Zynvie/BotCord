//! Stickers in messages, drawn 160px like Discord: PNG and GIF ones as plain
//! pictures, animated PNGs decoded frame by frame, and Lottie ones (Discord's
//! own) played with rlottie.

use std::{
    collections::HashMap,
    io::Cursor,
    sync::{Arc, mpsc::Receiver},
    time::{Duration, Instant},
};

use botcord_core::messages::{ChatMessage, Sticker, StickerFormat};
use futures::AsyncReadExt as _;
use gpui_kit::http_client::AsyncBody;
use gpui_kit::*;
use crate::zoom::px;
use image::{
    AnimationDecoder as _,
    codecs::{gif::GifDecoder, png::PngDecoder},
};

use super::chat::RowContext;
use super::tooltip::{Tooltip, TooltipExt as _};
use crate::lottie;
use crate::theme::ActiveColors;

/// How big a sticker is drawn.
pub const STICKER_SIZE: f32 = 160.;
/// Lottie stickers are drawn at twice their size, to stay sharp on screens
/// that scale.
const LOTTIE_PIXELS: u32 = 320;
/// How often a playing sticker looks for its next frame.
const FRAME_CHECK: Duration = Duration::from_millis(1000 / 60);
/// Sticker views not drawn for this long are dropped, and stop playing.
const FORGET_AFTER: Duration = Duration::from_secs(10);

/// The stickers shown lately, by message and place.
#[derive(Default)]
pub struct Stickers(HashMap<String, (Entity<StickerView>, Instant)>);

impl Stickers {
    pub fn forget_unseen(&mut self) {
        self.0.retain(|_, (_, seen)| seen.elapsed() < FORGET_AFTER);
    }

    fn get(&mut self, key: &str) -> Option<Entity<StickerView>> {
        self.0.get_mut(key).map(|(view, seen)| {
            *seen = Instant::now();
            view.clone()
        })
    }
}

fn key(message: &ChatMessage, ix: usize) -> String {
    format!("{}-s{ix}", message.id)
}

/// Makes views for the message's stickers that don't have one yet.
pub fn prepare(message: &ChatMessage, context: &RowContext, cx: &mut App) {
    for (ix, sticker) in message.stickers.iter().enumerate() {
        let key = key(message, ix);
        let mut stickers = context.stickers.borrow_mut();
        if stickers.get(&key).is_none() {
            let view = cx.new(|cx| StickerView::new(sticker.clone(), px(STICKER_SIZE), cx));
            stickers.0.insert(key, (view, Instant::now()));
        }
    }
}

/// A message's stickers, in a row.
pub fn stickers(message: &ChatMessage, context: &RowContext, cx: &App) -> Option<AnyElement> {
    if message.stickers.is_empty() {
        return None;
    }
    let items = message.stickers.iter().enumerate().map(|(ix, sticker)| {
        let picture = match context.stickers.borrow_mut().get(&key(message, ix)) {
            Some(view) => view.into_any_element(),
            None => missing(sticker, px(STICKER_SIZE), cx),
        };
        div().flex_none().child(picture).with_tooltip(SharedString::from(format!("sticker-{}-{ix}", message.id)), Tooltip::text(sticker.name.clone()))
    });
    Some(div().flex().flex_wrap().gap(px(4.)).children(items.map(IntoElement::into_any_element)).into_any_element())
}

fn picture(element: impl Styled + IntoElement, size: Pixels) -> AnyElement {
    element.size(size).into_any_element()
}

/// Shown when a sticker can't be drawn: its name, like Discord shows one it
/// doesn't know.
fn missing(sticker: &Sticker, size: Pixels, cx: &App) -> AnyElement {
    let c = cx.colors();
    name_box(sticker.name.clone().into(), size, c.sidebar, c.text_muted)
}

fn name_box(name: SharedString, size: Pixels, background: Hsla, color: Hsla) -> AnyElement {
    div()
        .size(size)
        .p_1()
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(8.))
        .bg(background)
        .text_size(px(13.))
        .text_color(color)
        .child(name)
        .into_any_element()
}

/// A sticker: a picture, or an animated PNG or GIF decoded to frames GPUI
/// plays itself, or a Lottie one played on a thread of its own. Fetched and
/// decoded here rather than by GPUI's image element, so a sticker that
/// can't be shown shows its name.
pub struct StickerView {
    sticker: Sticker,
    size: Pixels,
    shown: Shown,
    _task: Option<Task<()>>,
}

enum Shown {
    Loading,
    Failed,
    /// All frames, played by GPUI's image element.
    Frames(Arc<RenderImage>),
    /// The frame now, and the one before it, freed once it's no longer drawn.
    Playing { frame: Arc<RenderImage>, old: Option<Arc<RenderImage>> },
}

impl StickerView {
    pub fn new(sticker: Sticker, size: Pixels, cx: &mut Context<Self>) -> Self {
        // Frames left on the GPU are freed with the view.
        cx.on_release(|this, cx| {
            match std::mem::replace(&mut this.shown, Shown::Failed) {
                Shown::Frames(frames) => cx.drop_image(frames, None),
                Shown::Playing { frame, old } => {
                    for frame in [Some(frame), old].into_iter().flatten() {
                        cx.drop_image(frame, None);
                    }
                }
                Shown::Loading | Shown::Failed => {}
            }
        })
        .detach();
        let sticker_format = sticker.format;
        let lottie = sticker_format == StickerFormat::Lottie;
        let task = if lottie && !lottie::available() {
            None
        } else {
            let url = sticker.url();
            let client = cx.http_client();
            Some(cx.spawn(async move |this, cx| {
                let bytes = match fetch(client, &url).await {
                    Ok(bytes) => bytes,
                    Err(error) => {
                        tracing::warn!(%error, url, "couldn't fetch a sticker");
                        this.update(cx, |this, cx| this.fail(cx)).ok();
                        return;
                    }
                };
                if lottie {
                    let frames = cx.background_spawn(async move { lottie::play(&bytes, LOTTIE_PIXELS) }).await;
                    match frames {
                        Some(frames) => Self::play(this, frames, cx).await,
                        None => {
                            this.update(cx, |this, cx| this.fail(cx)).ok();
                        }
                    }
                } else {
                    let gif = sticker_format == StickerFormat::Gif;
                    let frames = cx.background_spawn(async move { if gif { decode_gif(&bytes) } else { decode_apng(&bytes) } }).await;
                    this.update(cx, |this, cx| match frames {
                        Some(frames) => {
                            this.shown = Shown::Frames(frames);
                            cx.notify();
                        }
                        None => this.fail(cx),
                    })
                    .ok();
                }
            }))
        };
        let shown = if task.is_some() { Shown::Loading } else { Shown::Failed };
        Self { sticker, size, shown, _task: task }
    }

    fn fail(&mut self, cx: &mut Context<Self>) {
        self.shown = Shown::Failed;
        cx.notify();
    }

    /// Shows each frame the player thread draws, until the view is dropped,
    /// which drops the receiver and so stops the thread.
    async fn play(this: WeakEntity<Self>, frames: Receiver<lottie::Frame>, cx: &mut AsyncApp) {
        loop {
            cx.background_executor().timer(FRAME_CHECK).await;
            let Some(frame) = frames.try_iter().last() else { continue };
            let Some(buffer) = image::ImageBuffer::from_raw(frame.size, frame.size, frame.bgra) else { continue };
            let image = Arc::new(RenderImage::new(vec![image::Frame::new(buffer)]));
            let alive = this.update(cx, |this, cx| {
                let old = match std::mem::replace(&mut this.shown, Shown::Loading) {
                    Shown::Playing { frame, old } => {
                        if let Some(old) = old {
                            cx.drop_image(old, None);
                        }
                        Some(frame)
                    }
                    _ => None,
                };
                this.shown = Shown::Playing { frame: image, old };
                cx.notify();
            });
            if alive.is_err() {
                return;
            }
        }
    }
}

impl Render for StickerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        match &self.shown {
            Shown::Loading => div().size(self.size).into_any_element(),
            Shown::Failed => missing(&self.sticker, self.size, cx),
            Shown::Frames(frames) => picture(img(ImageSource::Render(frames.clone())).id("sticker"), self.size),
            Shown::Playing { frame, .. } => picture(img(ImageSource::Render(frame.clone())), self.size),
        }
    }
}

pub(crate) async fn fetch(client: Arc<dyn http_client::HttpClient>, url: &str) -> anyhow::Result<Vec<u8>> {
    let mut response = client.get(url, AsyncBody::empty(), true).await?;
    anyhow::ensure!(response.status().is_success(), "HTTP {}", response.status());
    let mut bytes = Vec::new();
    response.body_mut().read_to_end(&mut bytes).await?;
    Ok(bytes)
}

/// An animated GIF's frames, as BGRA for GPUI.
fn decode_gif(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let frames = GifDecoder::new(Cursor::new(bytes)).ok()?.into_frames().collect_frames().ok()?;
    to_render_image(frames)
}

/// An animated PNG's frames, or its one picture if it isn't animated, as
/// BGRA for GPUI.
pub(crate) fn decode_apng(bytes: &[u8]) -> Option<Arc<RenderImage>> {
    let decoder = PngDecoder::new(Cursor::new(bytes)).ok()?;
    let frames = if decoder.is_apng().ok()? {
        decoder.apng().ok()?.into_frames().collect_frames().ok()?
    } else {
        let picture = image::load_from_memory_with_format(bytes, image::ImageFormat::Png).ok()?;
        vec![image::Frame::new(picture.into_rgba8())]
    };
    to_render_image(frames)
}

/// Frames in RGBA, turned into the BGRA GPUI draws.
fn to_render_image(mut frames: Vec<image::Frame>) -> Option<Arc<RenderImage>> {
    if frames.is_empty() {
        return None;
    }
    for frame in &mut frames {
        for pixel in frame.buffer_mut().pixels_mut() {
            pixel.0.swap(0, 2);
        }
    }
    Some(Arc::new(RenderImage::new(frames)))
}

#[cfg(test)]
mod tests {
    use super::decode_apng;

    #[test]
    fn decodes_animated_pngs() {
        // Two 4x4 frames, red then green.
        let apng = include_bytes!("../../tests/two-frames.png");
        let frames = decode_apng(apng).expect("decodes");
        assert_eq!(frames.frame_count(), 2);
        // Red, as BGRA.
        assert_eq!(&frames.as_bytes(0).unwrap()[..4], &[0, 0, 255, 255]);
    }
}
