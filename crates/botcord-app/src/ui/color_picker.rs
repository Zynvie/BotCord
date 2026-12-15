//! A Discord-style color picker: a square for how bright and how strong the
//! color is, a strip for its hue, and its hex code. It opens from a color's
//! swatch, beside a box where the hex code can also be typed.

use std::rc::Rc;

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use crate::theme::ActiveColors;

type OnChange = Rc<dyn Fn(u32, &mut Window, &mut App)>;

const WIDTH: f32 = 232.;
const SQUARE_HEIGHT: f32 = 150.;

struct Pickers(Entity<ColorPicker>);

impl Global for Pickers {}

#[derive(Clone, Copy, PartialEq)]
enum Part {
    Square,
    Hue,
}

struct Opened {
    at: Point<Pixels>,
    /// Hue (0 to 360), saturation and value (0 to 1). Kept apart from the
    /// color so the hue stays put when the color is black or gray.
    hsv: (f32, f32, f32),
    on_change: OnChange,
    dragging: Option<Part>,
    square: Bounds<Pixels>,
    hue: Bounds<Pixels>,
}

pub struct ColorPicker {
    opened: Option<Opened>,
    focus: FocusHandle,
}

impl ColorPicker {
    pub fn new(cx: &mut Context<Self>) -> Self {
        cx.set_global(Pickers(cx.entity()));
        Self { opened: None, focus: cx.focus_handle() }
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        self.opened = None;
        cx.notify();
    }

    /// Moves the knob of `part` to the pointer.
    fn drag(&mut self, part: Part, at: Point<Pixels>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(opened) = &mut self.opened else { return };
        let along = |bounds: Bounds<Pixels>, x: Pixels| (f32::from(x - bounds.left()) / f32::from(bounds.size.width).max(1.)).clamp(0., 1.);
        match part {
            Part::Square => {
                opened.hsv.1 = along(opened.square, at.x);
                opened.hsv.2 = 1. - (f32::from(at.y - opened.square.top()) / f32::from(opened.square.size.height).max(1.)).clamp(0., 1.);
            }
            Part::Hue => opened.hsv.0 = along(opened.hue, at.x) * 360.,
        }
        let (color, on_change) = (to_rgb(opened.hsv), opened.on_change.clone());
        cx.notify();
        on_change(color, window, cx);
    }
}

/// Opens the picker at `at`, starting from `color`; `on_change` gets every
/// color picked as it's dragged.
pub fn open(at: Point<Pixels>, color: Option<u32>, on_change: impl Fn(u32, &mut Window, &mut App) + 'static, window: &mut Window, cx: &mut App) {
    let Some(picker) = cx.try_global::<Pickers>().map(|pickers| pickers.0.clone()) else { return };
    picker.update(cx, |picker, cx| {
        picker.opened = Some(Opened { at, hsv: to_hsv(color.unwrap_or(0x5865f2)), on_change: Rc::new(on_change), dragging: None, square: Bounds::default(), hue: Bounds::default() });
        window.focus(&picker.focus, cx);
        cx.notify();
    });
}

/// A swatch that opens the picker when clicked.
pub fn swatch(id: impl Into<ElementId>, color: Option<u32>, enabled: bool, on_change: impl Fn(u32, &mut Window, &mut App) + 'static, cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    let on_change = Rc::new(on_change);
    div()
        .id(id)
        .size(px(18.))
        .flex_none()
        .rounded(px(4.))
        .border_1()
        .border_color(c.border)
        .when_some(color, |this, color| this.bg(rgb(color)))
        .when(enabled, |this| {
            this.cursor_pointer().hover(|style| style.border_color(c.text_muted)).on_click(move |event, window, cx| {
                let on_change = on_change.clone();
                open(event.position() + point(px(0.), px(12.)), color, move |color, window, cx| on_change(color, window, cx), window, cx);
            })
        })
}

pub fn to_hsv(color: u32) -> (f32, f32, f32) {
    let [r, g, b] = [(color >> 16) & 0xff, (color >> 8) & 0xff, color & 0xff].map(|part| part as f32 / 255.);
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let delta = max - min;
    let hue = if delta == 0. {
        0.
    } else if max == r {
        60. * ((g - b) / delta).rem_euclid(6.)
    } else if max == g {
        60. * ((b - r) / delta + 2.)
    } else {
        60. * ((r - g) / delta + 4.)
    };
    (hue, if max == 0. { 0. } else { delta / max }, max)
}

pub fn to_rgb((hue, saturation, value): (f32, f32, f32)) -> u32 {
    let chroma = value * saturation;
    let h = (hue.rem_euclid(360.)) / 60.;
    let x = chroma * (1. - (h.rem_euclid(2.) - 1.).abs());
    let (r, g, b) = match h as u32 {
        0 => (chroma, x, 0.),
        1 => (x, chroma, 0.),
        2 => (0., chroma, x),
        3 => (0., x, chroma),
        4 => (x, 0., chroma),
        _ => (chroma, 0., x),
    };
    let m = value - chroma;
    let [r, g, b] = [r, g, b].map(|part| ((part + m) * 255.).round().clamp(0., 255.) as u32);
    (r << 16) | (g << 8) | b
}

fn hue_color(hue: f32) -> Hsla {
    rgb(to_rgb((hue, 1., 1.))).into()
}

impl Render for ColorPicker {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(opened) = &self.opened else { return div().into_any_element() };
        let c = cx.colors();
        let (hue, saturation, value) = opened.hsv;
        let color = to_rgb(opened.hsv);
        let dragging = opened.dragging;
        let this = cx.entity();

        let knob = |left: f32, top: f32, fill: Hsla| {
            div().absolute().left(relative(left.clamp(0., 1.))).top(relative(top.clamp(0., 1.))).ml(px(-7.)).mt(px(-7.)).size(px(14.)).rounded_full().border_2().border_color(white()).bg(fill).shadow_md()
        };

        let watch = canvas(
            {
                let this = this.clone();
                move |_, _, _| this
            },
            move |_, this, window, _| {
                let Some(part) = dragging else { return };
                // Follows the pointer anywhere in the window until let go.
                let moved = this.clone();
                window.on_mouse_event(move |event: &MouseMoveEvent, phase, window, cx| {
                    if phase == DispatchPhase::Bubble && event.pressed_button == Some(MouseButton::Left) {
                        moved.update(cx, |picker, cx| picker.drag(part, event.position, window, cx));
                    }
                });
                window.on_mouse_event(move |event: &MouseUpEvent, phase, _, cx| {
                    if phase == DispatchPhase::Bubble && event.button == MouseButton::Left {
                        this.update(cx, |picker, cx| {
                            if let Some(opened) = &mut picker.opened {
                                opened.dragging = None;
                            }
                            cx.notify();
                        });
                    }
                });
            },
        )
        .absolute()
        .size_0();

        let press = |part: Part, this: Entity<Self>| {
            move |event: &MouseDownEvent, window: &mut Window, cx: &mut App| {
                cx.stop_propagation();
                this.update(cx, |picker, cx| {
                    if let Some(opened) = &mut picker.opened {
                        opened.dragging = Some(part);
                    }
                    picker.drag(part, event.position, window, cx);
                });
            }
        };

        let square = div()
            .id("color-square")
            .relative()
            .w_full()
            .h(px(SQUARE_HEIGHT))
            .rounded(px(6.))
            .bg(hue_color(hue))
            .cursor_crosshair()
            .on_mouse_down(MouseButton::Left, press(Part::Square, this.clone()))
            .child(div().absolute().inset_0().rounded(px(6.)).bg(linear_gradient(90., linear_color_stop(white(), 0.), linear_color_stop(white().opacity(0.), 1.))))
            .child(div().absolute().inset_0().rounded(px(6.)).bg(linear_gradient(180., linear_color_stop(black().opacity(0.), 0.), linear_color_stop(black(), 1.))))
            .child(
                canvas(
                    {
                        let this = this.clone();
                        move |bounds, _, cx| {
                            this.update(cx, |picker, _| {
                                if let Some(opened) = &mut picker.opened {
                                    opened.square = bounds;
                                }
                            })
                        }
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(knob(saturation, 1. - value, rgb(color).into()));

        // Six blends, red to red, as a gradient takes only two colors.
        let strip = div().absolute().inset_0().flex().rounded(px(6.)).overflow_hidden().children((0..6).map(|ix| {
            let (from, to) = (hue_color(ix as f32 * 60.), hue_color((ix + 1) as f32 * 60.));
            div().flex_1().h_full().bg(linear_gradient(90., linear_color_stop(from, 0.), linear_color_stop(to, 1.)))
        }));
        let hue_bar = div()
            .id("color-hue")
            .relative()
            .w_full()
            .h(px(12.))
            .mt_3()
            .cursor_pointer()
            .on_mouse_down(MouseButton::Left, press(Part::Hue, this.clone()))
            .child(strip)
            .child(
                canvas(
                    move |bounds, _, cx| {
                        this.update(cx, |picker, _| {
                            if let Some(opened) = &mut picker.opened {
                                opened.hue = bounds;
                            }
                        })
                    },
                    |_, _, _, _| {},
                )
                .absolute()
                .inset_0(),
            )
            .child(knob(hue / 360., 0.5, hue_color(hue)));

        let card = div()
            .id("color-picker")
            .occlude()
            .track_focus(&self.focus)
            .w(px(WIDTH))
            .p_3()
            .rounded(px(8.))
            .bg(c.card)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .on_mouse_down_out(cx.listener(|picker, _, _, cx| picker.close(cx)))
            .on_key_down(cx.listener(|picker, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" || event.keystroke.key == "enter" {
                    picker.close(cx);
                    cx.stop_propagation();
                }
            }))
            .child(watch)
            .child(square)
            .child(hue_bar)
            .child(
                div()
                    .mt_3()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(div().size(px(24.)).rounded(px(4.)).border_1().border_color(c.border).bg(rgb(color)))
                    .child(div().text_size(px(14.)).font_family(cx.theme().mono_font_family.clone()).text_color(c.text).child(format!("#{color:06X}"))),
            );
        deferred(anchored().position(opened.at).snap_to_window_with_margin(px(8.)).child(card)).with_priority(10).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::{to_hsv, to_rgb};

    #[test]
    fn converts_both_ways() {
        for color in [0x5865f2, 0xff0000, 0x00ff00, 0x0000ff, 0xffffff, 0x000000, 0x23a55a, 0xfee75c] {
            assert_eq!(to_rgb(to_hsv(color)), color, "{color:06x}");
        }
    }
}
