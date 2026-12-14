//! Text with inline links and clickable mentions.
//!
//! GPUI's own `InteractiveText` maps the mouse to a character without taking
//! centred or right-aligned text into account, so its links react in the
//! wrong place there. [`RichText`] does that mapping itself.

use std::{ops::Range, rc::Rc};

use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use crate::theme::ActiveColors;

/// What clicking a piece of text does.
pub type Action = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

enum Target {
    Url(SharedString),
    Action(Action),
}

/// A piece that reacts to the mouse.
struct Clickable {
    range: Range<usize>,
    target: Target,
    /// `None` for a link: link colour, underlined while hovered.
    styles: Option<(HighlightStyle, HighlightStyle)>,
}

/// A paragraph built from plain pieces and links, e.g.
/// `RichText::new("hint").text("See the ").link("docs", URL).text(".")`.
#[derive(IntoElement)]
pub struct RichText {
    id: ElementId,
    text: String,
    links: Vec<Clickable>,
    spans: Vec<(Range<usize>, HighlightStyle)>,
    align: TextAlign,
}

impl RichText {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), text: String::new(), links: Vec::new(), spans: Vec::new(), align: TextAlign::Left }
    }

    /// Text in `style`, or `hover` while the mouse is over it, that runs
    /// `action` when clicked. Mentions are made of these.
    pub fn action(mut self, text: &str, style: HighlightStyle, hover: HighlightStyle, action: Action) -> Self {
        let start = self.text.len();
        self.text.push_str(text);
        self.links.push(Clickable { range: start..self.text.len(), target: Target::Action(action), styles: Some((style, hover)) });
        self
    }

    pub fn text(mut self, text: &str) -> Self {
        self.text.push_str(text);
        self
    }

    pub fn link(mut self, text: &str, url: impl Into<SharedString>) -> Self {
        let start = self.text.len();
        self.text.push_str(text);
        self.links.push(Clickable { range: start..self.text.len(), target: Target::Url(url.into()), styles: None });
        self
    }

    /// Plain text in its own style, like a muted "(edited)".
    pub fn span(mut self, text: &str, style: HighlightStyle) -> Self {
        let start = self.text.len();
        self.text.push_str(text);
        self.spans.push((start..self.text.len(), style));
        self
    }

    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }
}

impl RenderOnce for RichText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let link_color = cx.colors().link;
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| State::default());
        let hovered_link = state.read(cx).hovered;
        // Where the text wrapped last frame. The underline only shows once the
        // mouse is over a link, so the previous layout is always there by then.
        let wraps = match (&state.read(cx).layout, hovered_link) {
            (Some(layout), Some(_)) => wrap_indices(layout),
            _ => Vec::new(),
        };

        let mut highlights = self.spans;
        for (ix, Clickable { range, styles, .. }) in self.links.iter().enumerate() {
            let hovered = hovered_link == Some(ix);
            if let Some((style, hover)) = styles {
                highlights.push((range.clone(), if hovered { *hover } else { *style }));
                continue;
            }
            let style = HighlightStyle {
                color: Some(link_color),
                underline: hovered.then(|| UnderlineStyle { thickness: px(1.), ..Default::default() }),
                ..Default::default()
            };
            // GPUI draws an underline that carries on past a line wrap from the
            // wrong x in centred text. One that ends at the wrap and starts again
            // is drawn right, so split the link there.
            // Equal neighbouring styles get merged back together, so every
            // other piece names the underline colour explicitly. It's the same
            // colour either way.
            let piece = |n: usize| HighlightStyle {
                underline: style.underline.map(|underline| UnderlineStyle {
                    color: (n % 2 == 1).then_some(link_color),
                    ..underline
                }),
                ..style
            };
            let mut start = range.start;
            let mut n = 0;
            for &wrap in wraps.iter().filter(|&&wrap| hovered && range.start < wrap && wrap < range.end) {
                highlights.push((start..wrap, piece(n)));
                start = wrap;
                n += 1;
            }
            highlights.push((start..range.end, piece(n)));
        }
        // GPUI fills a highlight's background the whole line high with square
        // corners. Mentions want a shorter, slightly rounded box, so those
        // backgrounds are drawn behind the text instead.
        let mut boxes = Vec::new();
        if self.align == TextAlign::Left {
            for (range, style) in &mut highlights {
                if let Some(color) = style.background_color.take() {
                    boxes.push((range.clone(), color));
                }
            }
        }
        // GPUI wants highlights in text order.
        highlights.sort_by_key(|(range, _)| range.start);
        let text = StyledText::new(self.text).with_highlights(highlights);
        let layout = text.layout().clone();
        let backgrounds = (!boxes.is_empty()).then(|| {
            let layout = layout.clone();
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    for (range, color) in &boxes {
                        for bounds in range_bounds(&layout, range.clone()) {
                            window.paint_quad(fill(bounds, *color).corner_radii(px(3.)));
                        }
                    }
                },
            )
            .absolute()
            .inset_0()
        });
        state.update(cx, |state, _| state.layout = Some(layout.clone()));
        let hovered = state;
        let align = self.align;
        let ranges: Vec<_> = self.links.iter().map(|link| link.range.clone()).collect();
        let targets: Rc<Vec<Target>> = Rc::new(self.links.into_iter().map(|link| link.target).collect());

        div()
            .id(self.id)
            .map(|this| match align {
                TextAlign::Left => this,
                TextAlign::Center => this.text_center(),
                TextAlign::Right => this.text_right(),
            })
            .when(hovered_link.is_some(), |this| this.cursor_pointer())
            .on_mouse_move({
                let hovered = hovered.clone();
                move |event, _, cx| {
                    let link = index_for_position(&layout, event.position, align)
                        .and_then(|index| ranges.iter().position(|range| range.contains(&index)));
                    set_hovered(&hovered, link, cx);
                }
            })
            .on_hover({
                let hovered = hovered.clone();
                move |is_hovered, _, cx| {
                    if !is_hovered {
                        set_hovered(&hovered, None, cx);
                    }
                }
            })
            .on_click(move |event, window, cx| {
                match hovered.read(cx).hovered.and_then(|ix| targets.get(ix)) {
                    Some(Target::Url(url)) => cx.open_url(url),
                    Some(Target::Action(action)) => action(event, window, cx),
                    None => {}
                }
            })
            .relative()
            .children(backgrounds)
            .child(text)
    }
}

/// How far a mention's box stays from the top and bottom of its line.
const BOX_INSET: Pixels = px(1.5);
/// How far it reaches past the text on either side.
const BOX_PAD: Pixels = px(2.);

/// The boxes behind a range of left-aligned text, one per row it's on.
fn range_bounds(layout: &TextLayout, range: Range<usize>) -> Vec<Bounds<Pixels>> {
    let mut out = Vec::new();
    let origin = layout.bounds().origin;
    let line_height = layout.line_height();
    let mut line_start = 0;
    let mut y = px(0.);
    for line in layout.line_layouts() {
        let line_end = line_start + line.len();
        let mut row_starts = vec![0];
        for boundary in &line.wrap_boundaries {
            row_starts.push(line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix].index);
        }
        for (row, &row_start) in row_starts.iter().enumerate() {
            let row_end = row_starts.get(row + 1).copied().unwrap_or(line.len());
            let start = range.start.max(line_start + row_start);
            let end = range.end.min(line_start + row_end);
            if start < end {
                let x = |ix: usize| line.unwrapped_layout.x_for_index(ix - line_start) - line.unwrapped_layout.x_for_index(row_start);
                let top = y + line_height * row as f32 + BOX_INSET;
                out.push(Bounds::from_corners(
                    origin + point(x(start) - BOX_PAD, top),
                    origin + point(x(end) + BOX_PAD, top + line_height - BOX_INSET * 2.),
                ));
            }
        }
        y += line_height * row_starts.len() as f32;
        line_start = line_end + 1;
        if line_start > range.end {
            break;
        }
    }
    out
}

#[derive(Default)]
struct State {
    /// The link under the mouse.
    hovered: Option<usize>,
    /// The text's layout from the last frame.
    layout: Option<TextLayout>,
}

fn set_hovered(state: &Entity<State>, link: Option<usize>, cx: &mut App) {
    state.update(cx, |state, cx| {
        if state.hovered != link {
            state.hovered = link;
            cx.notify();
        }
    });
}

/// Byte indices where a wrapped row starts, across all lines of the text.
fn wrap_indices(layout: &TextLayout) -> Vec<usize> {
    let mut indices = Vec::new();
    let mut line_start = 0;
    for line in layout.line_layouts() {
        for boundary in &line.wrap_boundaries {
            let glyph = &line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix];
            indices.push(line_start + glyph.index);
        }
        line_start += line.len() + 1;
    }
    indices
}

/// The byte index of the character under `position`, if any, for text laid
/// out with the given alignment.
fn index_for_position(layout: &TextLayout, position: Point<Pixels>, align: TextAlign) -> Option<usize> {
    let bounds = layout.bounds();
    let line_height = layout.line_height();
    if position.y < bounds.top() {
        return None;
    }

    // Find the visual row under the mouse, then undo that row's alignment
    // shift the same way GPUI applies it when painting.
    let mut line_top = bounds.top();
    for line in layout.line_layouts() {
        let rows = line.wrap_boundaries.len() + 1;
        let line_bottom = line_top + line_height * rows as f32;
        if position.y > line_bottom {
            line_top = line_bottom;
            continue;
        }

        let row = (((position.y - line_top) / line_height) as usize).min(rows - 1);
        let glyph_x = |boundary: &WrapBoundary| {
            line.unwrapped_layout.runs[boundary.run_ix].glyphs[boundary.glyph_ix].position.x
        };
        let row_start = if row == 0 { px(0.) } else { glyph_x(&line.wrap_boundaries[row - 1]) };
        let row_end = line
            .wrap_boundaries
            .get(row)
            .map(glyph_x)
            .unwrap_or(line.unwrapped_layout.width);
        let row_width = row_end - row_start;
        let shift = match align {
            TextAlign::Left => px(0.),
            TextAlign::Center => (bounds.size.width - row_width) / 2.,
            TextAlign::Right => bounds.size.width - row_width,
        };
        return layout.index_for_position(point(position.x - shift, position.y)).ok();
    }
    None
}
