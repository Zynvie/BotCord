//! Tooltips pinned to the side of the element they describe.
//!
//! ```ignore
//! div().child("ZD").with_tooltip("guild-1-tip", Tooltip::text("Zync Dev").side(Side::Right))
//! ```
//!
//! The tooltip moves to the opposite side when it wouldn't fit in the window,
//! so a tooltip asked for on the right of something at the window's right
//! edge shows up on its left instead.

use std::{rc::Rc, time::Duration};

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::ActiveColors;

/// Which side of its element a tooltip opens on.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Side {
    #[default]
    Top,
    #[allow(dead_code, reason = "not used anywhere yet")]
    Bottom,
    #[allow(dead_code, reason = "not used anywhere yet")]
    Left,
    Right,
}

type Content = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

pub struct Tooltip {
    content: Content,
    side: Side,
    delay: Duration,
    gap: Pixels,
}

impl Tooltip {
    /// A tooltip showing any content, built each time it opens.
    pub fn new<E: IntoElement>(content: impl Fn(&mut Window, &mut App) -> E + 'static) -> Self {
        Self {
            content: Rc::new(move |window, cx| content(window, cx).into_any_element()),
            side: Side::Top,
            delay: Duration::ZERO,
            gap: px(8.),
        }
    }

    /// The common case: one line (or a few, if long) of text.
    pub fn text(text: impl Into<SharedString>) -> Self {
        let text = text.into();
        Self::new(move |_, _| text.clone())
    }

    /// Text with an icon in front of it.
    #[allow(dead_code, reason = "not used anywhere yet")]
    pub fn icon_text(icon: IconName, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        Self::new(move |_, cx| {
            div()
                .flex()
                .items_center()
                .gap_2()
                .child(Icon::new(icon).size(px(16.)).text_color(cx.colors().text_muted))
                .child(text.clone())
        })
    }

    pub fn side(mut self, side: Side) -> Self {
        self.side = side;
        self
    }

    /// How long the mouse has to rest on the element first. None by default.
    pub fn delay(mut self, delay: Duration) -> Self {
        self.delay = delay;
        self
    }

    /// Space between the element and the tooltip.
    pub fn gap(mut self, gap: Pixels) -> Self {
        self.gap = gap;
        self
    }
}

pub trait TooltipExt: IntoElement + Sized {
    fn with_tooltip(self, id: impl Into<ElementId>, tooltip: Tooltip) -> WithTooltip {
        WithTooltip { id: id.into(), element: self.into_any_element(), tooltip }
    }
}

impl<E: IntoElement> TooltipExt for E {}

#[derive(IntoElement)]
pub struct WithTooltip {
    id: ElementId,
    element: AnyElement,
    tooltip: Tooltip,
}

#[derive(Default)]
struct State {
    open: bool,
    /// Counts openings, so the fade-in replays each time.
    opened: usize,
    /// Where the element was last painted, in window coordinates.
    bounds: Bounds<Pixels>,
    pending: Option<Task<()>>,
}

impl RenderOnce for WithTooltip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| State::default());
        let Tooltip { content, side, delay, gap } = self.tooltip;
        let (open, opened, bounds) = {
            let state = state.read(cx);
            (state.open, state.opened, state.bounds)
        };

        let track_bounds = {
            let state = state.clone();
            canvas(
                move |bounds, _, cx| state.update(cx, |state, _| state.bounds = bounds),
                |_, _, _, _| {},
            )
            .absolute()
            .top_0()
            .left_0()
            .size_full()
        };

        div()
            .id(self.id.clone())
            .relative()
            .child(self.element)
            .child(track_bounds)
            .on_hover({
                let state = state.clone();
                move |hovered, _, cx| set_hovered(&state, *hovered, delay, cx)
            })
            .when(open, |this| {
                let c = cx.colors();
                let card = div()
                    .max_w(px(320.))
                    .px_3()
                    .py_2()
                    .rounded(px(8.))
                    .bg(c.tooltip)
                    .border_1()
                    .border_color(c.border)
                    .shadow_lg()
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.text)
                    .child(content(window, cx))
                    .with_animation(
                        SharedString::from(format!("tooltip-fade-{opened}")),
                        Animation::new(Duration::from_millis(120)).with_easing(ease_out_quint()),
                        |card, t| card.opacity(t),
                    );
                let (corner, anchor, offset) = match side {
                    Side::Top => (Anchor::TopCenter, Anchor::BottomCenter, point(px(0.), -gap)),
                    Side::Bottom => (Anchor::BottomCenter, Anchor::TopCenter, point(px(0.), gap)),
                    Side::Left => (Anchor::LeftCenter, Anchor::RightCenter, point(-gap, px(0.))),
                    Side::Right => (Anchor::RightCenter, Anchor::LeftCenter, point(gap, px(0.))),
                };
                this.child(
                    deferred(anchored().attach(bounds, corner).anchor(anchor).offset(offset).child(card))
                        .with_priority(10),
                )
            })
    }
}

fn set_hovered(state: &Entity<State>, hovered: bool, delay: Duration, cx: &mut App) {
    if !hovered {
        state.update(cx, |state, cx| {
            state.pending = None;
            if state.open {
                state.open = false;
                cx.notify();
            }
        });
        return;
    }
    if delay.is_zero() {
        state.update(cx, open);
        return;
    }
    let handle = state.downgrade();
    let task = cx.spawn(async move |cx| {
        cx.background_executor().timer(delay).await;
        handle.update(cx, open).ok();
    });
    state.update(cx, |state, _| state.pending = Some(task));
}

fn open(state: &mut State, cx: &mut Context<State>) {
    state.pending = None;
    if !state.open {
        state.open = true;
        state.opened += 1;
        cx.notify();
    }
}
