use gpui_kit::component::scroll::{Scrollbar, ScrollbarMode};
use gpui_kit::*;

/// A vertically scrolling area whose scrollbar shows while the mouse is
/// anywhere over it (and briefly while it scrolls), not only over the bar.
#[derive(IntoElement)]
pub struct ScrollList {
    id: ElementId,
    content: Div,
}

impl ScrollList {
    pub fn new(id: impl Into<ElementId>, content: Div) -> Self {
        Self {
            id: id.into(),
            content,
        }
    }
}

impl RenderOnce for ScrollList {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let id = self.id;
        let handle = window
            .use_keyed_state((id.clone(), "handle"), cx, |_, _| ScrollHandle::default())
            .read(cx)
            .clone();
        let hovered = window.use_keyed_state((id.clone(), "hovered"), cx, |_, _| false);
        let mode = if *hovered.read(cx) {
            ScrollbarMode::Always
        } else {
            ScrollbarMode::Scrolling
        };

        div()
            .id(id.clone())
            .relative()
            .size_full()
            .on_hover(move |is_hovered, _, cx| {
                hovered.update(cx, |hovered, cx| {
                    if *hovered != *is_hovered {
                        *hovered = *is_hovered;
                        cx.notify();
                    }
                })
            })
            .child(
                div()
                    .id((id.clone(), "area"))
                    .size_full()
                    .overflow_y_scroll()
                    .track_scroll(&handle)
                    .child(self.content),
            )
            .child(
                div().absolute().inset_0().child(
                    Scrollbar::vertical(&handle)
                        .id((id, "bar"))
                        .mode(mode)
                        .viewport_from_layout(),
                ),
            )
    }
}
