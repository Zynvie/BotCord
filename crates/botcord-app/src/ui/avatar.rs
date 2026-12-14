//! Round pictures of people, with their initial standing in until the image
//! has downloaded, or if it can't be.

use gpui_kit::*;

/// Discord's colours for accounts without a picture of their own.
const COLORS: [u32; 6] = [0x5865f2, 0x757e8a, 0x3ba55c, 0xfaa61a, 0xed4245, 0xeb459f];

/// The colour someone without a picture gets, the same every time.
pub fn fallback_color(seed: u64) -> Hsla {
    rgb(COLORS[((seed >> 22) % 6) as usize]).into()
}

#[derive(IntoElement)]
pub struct Avatar {
    url: SharedString,
    name: SharedString,
    /// Picks the fallback colour, so one person always gets the same one.
    seed: u64,
    size: Pixels,
}

impl Avatar {
    pub fn new(url: impl Into<SharedString>, name: impl Into<SharedString>, seed: u64) -> Self {
        Self {
            url: url.into(),
            name: name.into(),
            seed,
            size: px(40.),
        }
    }

    pub fn size(mut self, size: Pixels) -> Self {
        self.size = size;
        self
    }
}

impl RenderOnce for Avatar {
    fn render(self, _window: &mut Window, _cx: &mut App) -> impl IntoElement {
        let size = self.size;
        let initial: SharedString = self
            .name
            .chars()
            .next()
            .map(|c| c.to_uppercase().collect::<String>())
            .unwrap_or_default()
            .into();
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

        img(self.url)
            .size(size)
            .flex_none()
            .rounded_full()
            .overflow_hidden()
            .object_fit(ObjectFit::Cover)
            .with_loading(fallback.clone())
            .with_fallback(fallback)
    }
}
