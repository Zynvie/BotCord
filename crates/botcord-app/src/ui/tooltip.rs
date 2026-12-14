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
use crate::zoom::px;

use crate::{
    assets::{ARROW_DOWN, ARROW_LEFT, ARROW_RIGHT, ARROW_UP},
    theme::ActiveColors,
};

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
type OnOpen = Rc<dyn Fn(&mut App)>;

pub struct Tooltip {
    content: Content,
    side: Side,
    delay: Duration,
    gap: Pixels,
    /// Run when the mouse comes onto the element, to fetch what it shows.
    on_open: Option<OnOpen>,
}

impl Tooltip {
    /// A tooltip showing any content, built each time it opens.
    pub fn new<E: IntoElement>(content: impl Fn(&mut Window, &mut App) -> E + 'static) -> Self {
        Self {
            content: Rc::new(move |window, cx| content(window, cx).into_any_element()),
            side: Side::Top,
            delay: Duration::ZERO,
            gap: px(8.),
            on_open: None,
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

    /// Runs `f` each time the mouse comes onto the element.
    pub fn on_open(mut self, f: impl Fn(&mut App) + 'static) -> Self {
        self.on_open = Some(Rc::new(f));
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
    /// The tooltip's size when it was last shown, arrow included.
    size: Size<Pixels>,
    pending: Option<Task<()>>,
}

impl RenderOnce for WithTooltip {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| State::default());
        let Tooltip { content, side, delay, gap, on_open } = self.tooltip;
        let (open, opened, bounds, tooltip_size) = {
            let state = state.read(cx);
            (state.open, state.opened, state.bounds, state.size)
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
                move |hovered, _, cx| {
                    if *hovered && let Some(on_open) = &on_open {
                        on_open(cx);
                    }
                    set_hovered(&state, *hovered, delay, cx)
                }
            })
            // Clicking the element hides it, as tooltips do.
            .on_mouse_down(MouseButton::Left, {
                let state = state.clone();
                move |_, _, cx| set_hovered(&state, false, delay, cx)
            })
            .when(open, |this| {
                let side = fitting_side(side, bounds, tooltip_size + Size::new(gap, gap), window.viewport_size());
                let c = cx.colors();
                let card = div()
                    .max_w(px(320.))
                    .px_3()
                    .py_2()
                    .rounded(px(8.))
                    .bg(c.tooltip)
                    .text_size(px(14.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.text)
                    .child(content(window, cx));
                let (arrow, arrow_size) = match side {
                    Side::Top => (ARROW_DOWN, size(px(12.), px(6.))),
                    Side::Bottom => (ARROW_UP, size(px(12.), px(6.))),
                    Side::Left => (ARROW_RIGHT, size(px(6.), px(12.))),
                    Side::Right => (ARROW_LEFT, size(px(6.), px(12.))),
                };
                let arrow = svg().path(arrow).flex_none().w(arrow_size.width).h(arrow_size.height).text_color(c.tooltip);
                let measure = {
                    let state = state.clone();
                    let close = state.clone();
                    canvas(
                        move |bounds, _, cx| {
                            state.update(cx, |state, cx| {
                                if state.size != bounds.size {
                                    state.size = bounds.size;
                                    cx.notify();
                                }
                            })
                        },
                        // An element that stops being drawn under the mouse,
                        // like a toolbar that hides, never hears the mouse
                        // leave; the tooltip watches for that itself.
                        move |_, _, window, cx| {
                            // Or that moves away from under a still mouse.
                            let now = close.read(cx).bounds;
                            if !now.contains(&window.mouse_position()) {
                                let close = close.clone();
                                cx.defer(move |cx| set_hovered(&close, false, delay, cx));
                            }
                            window.on_mouse_event(move |event: &MouseMoveEvent, phase, _, cx| {
                                if phase == DispatchPhase::Bubble && !bounds.contains(&event.position) {
                                    set_hovered(&close, false, delay, cx);
                                }
                            });
                        },
                    )
                    .absolute()
                    .top_0()
                    .left_0()
                    .size_full()
                };
                // The arrow sits between the card and the element, pointing at it.
                let tooltip = div()
                    .relative()
                    .flex()
                    .items_center()
                    .map(|this| match side {
                        Side::Top => this.flex_col().child(card).child(arrow),
                        Side::Bottom => this.flex_col().child(arrow).child(card),
                        Side::Left => this.child(card).child(arrow),
                        Side::Right => this.child(arrow).child(card),
                    })
                    .child(measure)
                    .with_animation(
                        SharedString::from(format!("tooltip-fade-{opened}")),
                        Animation::new(Duration::from_millis(120)).with_easing(ease_out_quint()),
                        |tooltip, t| tooltip.opacity(t),
                    );
                let (corner, anchor, offset) = match side {
                    Side::Top => (Anchor::TopCenter, Anchor::BottomCenter, point(px(0.), -gap)),
                    Side::Bottom => (Anchor::BottomCenter, Anchor::TopCenter, point(px(0.), gap)),
                    Side::Left => (Anchor::LeftCenter, Anchor::RightCenter, point(-gap, px(0.))),
                    Side::Right => (Anchor::RightCenter, Anchor::LeftCenter, point(gap, px(0.))),
                };
                this.child(
                    deferred(anchored().attach(bounds, corner).anchor(anchor).offset(offset).child(tooltip))
                        .with_priority(10),
                )
            })
    }
}

/// `side`, or the opposite side when the tooltip only fits there.
fn fitting_side(side: Side, target: Bounds<Pixels>, needed: Size<Pixels>, window: Size<Pixels>) -> Side {
    let room = |side: Side| match side {
        Side::Top => target.top() - needed.height,
        Side::Bottom => window.height - target.bottom() - needed.height,
        Side::Left => target.left() - needed.width,
        Side::Right => window.width - target.right() - needed.width,
    };
    let opposite = match side {
        Side::Top => Side::Bottom,
        Side::Bottom => Side::Top,
        Side::Left => Side::Right,
        Side::Right => Side::Left,
    };
    if room(side) < px(0.) && room(opposite) >= px(0.) { opposite } else { side }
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

#[cfg(test)]
mod tests {
    use gpui_kit::{Bounds, point, px, size};

    use super::{Side, fitting_side};

    #[test]
    fn flips_only_when_the_other_side_fits() {
        let window = size(px(1000.), px(800.));
        let tooltip = size(px(200.), px(40.));
        let at = |x: f32, y: f32| Bounds::new(point(px(x), px(y)), size(px(48.), px(48.)));

        assert_eq!(fitting_side(Side::Right, at(10., 300.), tooltip, window), Side::Right);
        assert_eq!(fitting_side(Side::Right, at(900., 300.), tooltip, window), Side::Left);
        assert_eq!(fitting_side(Side::Top, at(500., 10.), tooltip, window), Side::Bottom);
        assert_eq!(fitting_side(Side::Bottom, at(500., 790.), tooltip, window), Side::Top);
        // Too wide for either side: stay where it was asked for.
        assert_eq!(fitting_side(Side::Left, at(500., 300.), size(px(900.), px(40.)), window), Side::Left);
    }
}
