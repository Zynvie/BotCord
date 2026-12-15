//! Round pictures of people, with their initial standing in until the image
//! has downloaded, or if it can't be.

use std::{collections::HashMap, sync::Arc};

use gpui_kit::*;
use crate::zoom::px;

/// Avatar decorations' animations: Discord's CDN sends them as APNG, which
/// GPUI only shows the first frame of, so they're decoded here.
#[derive(Default)]
struct Decorations(HashMap<SharedString, Option<Arc<RenderImage>>>);

impl Global for Decorations {}

/// The animated decoration for the still one at `url`, once it's loaded.
fn animated(url: &SharedString, cx: &mut App) -> Option<Arc<RenderImage>> {
    if let Some(loaded) = cx.default_global::<Decorations>().0.get(url) {
        return loaded.clone();
    }
    // Loading, or failed: the still one shows.
    cx.global_mut::<Decorations>().0.insert(url.clone(), None);
    let (key, link, client) = (url.clone(), url.replace("passthrough=false", "passthrough=true"), cx.http_client());
    cx.spawn(async move |cx| {
        let bytes = match super::stickers::fetch(client, &link).await {
            Ok(bytes) => bytes,
            Err(error) => {
                tracing::debug!(%error, "couldn't fetch an avatar decoration");
                return;
            }
        };
        let Some(frames) = cx.background_spawn(async move { super::stickers::decode_apng(&bytes) }).await else { return };
        cx.update(|cx| {
            cx.global_mut::<Decorations>().0.insert(key, Some(frames));
            cx.refresh_windows();
        });
    })
    .detach();
    None
}

/// Discord's colors for accounts without a picture of their own.
const COLORS: [u32; 6] = [0x5865f2, 0x757e8a, 0x3ba55c, 0xfaa61a, 0xed4245, 0xeb459f];

/// The color someone without a picture gets, the same every time.
pub fn fallback_color(seed: u64) -> Hsla {
    rgb(COLORS[((seed >> 22) % 6) as usize]).into()
}

#[derive(IntoElement)]
pub struct Avatar {
    url: SharedString,
    name: SharedString,
    /// Picks the fallback color, so one person always gets the same one.
    seed: u64,
    size: Pixels,
    /// A frame drawn over it, a little bigger than the picture.
    decoration: Option<SharedString>,
}

impl Avatar {
    pub fn new(url: impl Into<SharedString>, name: impl Into<SharedString>, seed: u64) -> Self {
        Self { url: url.into(), name: name.into(), seed, size: px(40.), decoration: None }
    }

    pub fn decoration(mut self, url: Option<impl Into<SharedString>>) -> Self {
        self.decoration = url.map(Into::into);
        self
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for Avatar {
    fn render(self, _window: &mut Window, cx: &mut App) -> impl IntoElement {
        let size = self.size;
        let initial: SharedString = self.name.chars().next().map(|c| c.to_uppercase().collect::<String>()).unwrap_or_default().into();
        let color = fallback_color(self.seed);
        let fallback = move || {
            div()
                .size(size)
                .rounded_full()
                .bg(color)
                .flex()
                .items_center()
                .justify_center()
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(size * 0.4)
                .text_color(white())
                .child(initial.clone())
                .into_any_element()
        };

        let picture = img(self.url)
            .size(size)
            .flex_none()
            .rounded_full()
            .overflow_hidden()
            .object_fit(ObjectFit::Cover)
            .with_loading(fallback.clone())
            .with_fallback(fallback);
        let Some(decoration) = self.decoration else { return picture.into_any_element() };
        div()
            .relative()
            .flex_none()
            .size(size)
            .child(picture)
            // An id keeps its place in the animation between frames.
            .child(img(animated(&decoration, cx).map_or_else(|| ImageSource::from(decoration), ImageSource::Render)).id(ElementId::Name(format!("decoration-{}", self.seed).into())).absolute().left(size * -0.1).top(size * -0.1).size(size * 1.2).object_fit(ObjectFit::Contain))
            .into_any_element()
    }
}
