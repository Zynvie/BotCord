//! A Discord-style slider: a track filled up to a round knob, set by
//! clicking or dragging anywhere along it.

use std::rc::Rc;

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use crate::theme::ActiveColors;

type OnChange = Rc<dyn Fn(f32, &mut Window, &mut App)>;

#[derive(IntoElement)]
pub struct Slider {
    id: ElementId,
    /// From 0 to 1.
    value: f32,
    on_change: OnChange,
    /// Called once with where it was let go.
    on_release: Option<OnChange>,
    /// Drawn inside the track, under the fill, like a live input level.
    behind: Option<AnyElement>,
    fill: bool,
}

#[derive(Default)]
struct SliderState {
    bounds: Bounds<Pixels>,
    dragging: bool,
}

impl Slider {
    pub fn new(id: impl Into<ElementId>, value: f32, on_change: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        Self { id: id.into(), value: value.clamp(0., 1.), on_change: Rc::new(on_change), on_release: None, behind: None, fill: true }
    }

    /// Calls `on_release` when the knob is let go, for changes too slow to
    /// make on every move, like seeking.
    pub fn on_release(mut self, on_release: impl Fn(f32, &mut Window, &mut App) + 'static) -> Self {
        self.on_release = Some(Rc::new(on_release));
        self
    }

    /// Draws `element` inside the track, in place of the fill: the knob
    /// then marks a point on it, like a threshold over a live level.
    pub fn behind(mut self, element: impl IntoElement) -> Self {
        self.behind = Some(element.into_any_element());
        self.fill = false;
        self
    }
}

fn value_at(bounds: Bounds<Pixels>, x: Pixels) -> f32 {
    (f32::from(x - bounds.left()) / f32::from(bounds.size.width).max(1.)).clamp(0., 1.)
}

impl RenderOnce for Slider {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| SliderState::default());
        let dragging = state.read(cx).dragging;
        let on_change = self.on_change.clone();
        let down_state = state.clone();
        let canvas_state = state.clone();
        div()
            .id(self.id)
            .h(px(20.))
            .flex_1()
            .relative()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                cx.stop_propagation();
                let bounds = down_state.update(cx, |state, cx| {
                    state.dragging = true;
                    cx.notify();
                    state.bounds
                });
                on_change(value_at(bounds, event.position.x), window, cx);
            })
            .child(
                canvas(
                    move |bounds, _, cx| canvas_state.update(cx, |state, _| state.bounds = bounds),
                    move |_, _, window, _| {
                        if !dragging {
                            return;
                        }
                        // Follows the pointer anywhere in the window until let go.
                        let (moved, on_change) = (state.clone(), self.on_change.clone());
                        window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble && event.pressed_button == Some(MouseButton::Left) {
                                let bounds = moved.read(cx).bounds;
                                on_change(value_at(bounds, event.position.x), window, cx);
                            }
                        });
                        let (released, on_release) = (state.clone(), self.on_release.clone());
                        window.on_mouse_event(move |event: &MouseUpEvent, phase, window, cx| {
                            if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                                let bounds = released.update(cx, |state, cx| {
                                    state.dragging = false;
                                    cx.notify();
                                    state.bounds
                                });
                                if let Some(on_release) = &on_release {
                                    on_release(value_at(bounds, event.position.x), window, cx);
                                }
                            }
                        });
                    },
                )
                .absolute()
                .inset_0(),
            )
            .child(div().absolute().left_0().right_0().top(px(7.)).h(px(6.)).rounded_full().bg(c.selected).overflow_hidden().children(self.behind))
            .when(self.fill, |this| this.child(div().absolute().left_0().top(px(7.)).h(px(6.)).w(relative(self.value)).rounded_full().bg(c.accent)))
            .child(div().absolute().top(px(2.)).left(relative(self.value)).ml(px(-8.)).size(px(16.)).rounded_full().bg(white()).shadow_md())
    }
}
