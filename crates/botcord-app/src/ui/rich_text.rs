//! Text with inline links, clickable mentions and markdown.
//!
//! GPUI's own `InteractiveText` maps the mouse to a character without taking
//! centered or right-aligned text into account, so its links react in the
//! wrong place there. [`RichText`] does that mapping itself.

use std::{collections::HashSet, ops::Range, rc::Rc};

use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use super::link_modal::open_link;
use crate::assets::{EMOJI_GAP, EMOJI_GAP_FONT};
use crate::theme::ActiveColors;

/// What clicking a piece of text does.
pub type Action = Rc<dyn Fn(&ClickEvent, &mut Window, &mut App)>;

/// Markdown around the pieces added next: bold and the like, code, or a
/// spoiler, which hides them until clicked.
#[derive(Clone, Copy, Default, PartialEq)]
pub struct Format {
    pub style: HighlightStyle,
    /// In the code font, on a box.
    pub code: bool,
    /// Which spoiler of the text it's in.
    pub spoiler: Option<usize>,
}

enum Kind {
    Plain(HighlightStyle),
    /// Link color, underlined while hovered.
    Link(SharedString),
    /// Mentions: `style`, or `hover` while the mouse is over it.
    Action { style: HighlightStyle, hover: HighlightStyle, action: Action },
    /// An emoji: a gap in the text with its picture drawn over it.
    Emoji(SharedString),
}

struct Piece {
    range: Range<usize>,
    kind: Kind,
    format: Format,
}

/// A paragraph built from plain pieces and links, e.g.
/// `RichText::new("hint").text("See the ").link("docs", URL).text(".")`.
#[derive(IntoElement)]
pub struct RichText {
    id: ElementId,
    text: String,
    pieces: Vec<Piece>,
    format: Format,
    align: TextAlign,
}

impl RichText {
    pub fn new(id: impl Into<ElementId>) -> Self {
        Self { id: id.into(), text: String::new(), pieces: Vec::new(), format: Format::default(), align: TextAlign::Left }
    }

    fn push(mut self, text: &str, kind: Kind) -> Self {
        let start = self.text.len();
        self.text.push_str(text);
        self.pieces.push(Piece { range: start..self.text.len(), kind, format: self.format });
        self
    }

    /// Sets the markdown for the pieces added after this.
    pub fn format(mut self, format: Format) -> Self {
        self.format = format;
        self
    }

    /// Text in `style`, or `hover` while the mouse is over it, that runs
    /// `action` when clicked. Mentions are made of these.
    pub fn action(self, text: &str, style: HighlightStyle, hover: HighlightStyle, action: Action) -> Self {
        self.push(text, Kind::Action { style, hover, action })
    }

    pub fn text(self, text: &str) -> Self {
        self.push(text, Kind::Plain(HighlightStyle::default()))
    }

    pub fn link(self, text: &str, url: impl Into<SharedString>) -> Self {
        self.push(text, Kind::Link(url.into()))
    }

    /// An emoji's picture, from a URL or a bundled path, in a gap as wide as
    /// an emoji in the text's size.
    pub fn emoji(self, picture: impl Into<SharedString>) -> Self {
        self.push(EMOJI_GAP.encode_utf8(&mut [0; 4]), Kind::Emoji(picture.into()))
    }

    /// Plain text in its own style, like a muted "(edited)".
    pub fn span(self, text: &str, style: HighlightStyle) -> Self {
        self.push(text, Kind::Plain(style))
    }

    pub fn align(mut self, align: TextAlign) -> Self {
        self.align = align;
        self
    }
}

/// A spoiler before it's clicked, and while the mouse is over it.
const SPOILER: u32 = 0x3a3c42;
const SPOILER_HOVER: u32 = 0x45474e;

impl RenderOnce for RichText {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();
        let link_color = c.link;
        let mono = cx.theme().mono_font_family.clone();
        let state = window.use_keyed_state(self.id.clone(), cx, |_, _| State::default());
        let (hovered_piece, revealed) = {
            let state = state.read(cx);
            (state.hovered, state.revealed.clone())
        };
        let hidden = |format: &Format| format.spoiler.is_some_and(|spoiler| !revealed.contains(&spoiler));
        // A hidden spoiler is clicked as a whole, so all of it lights up.
        let hovered_spoiler = hovered_piece.and_then(|ix| self.pieces.get(ix)).filter(|piece| hidden(&piece.format)).and_then(|piece| piece.format.spoiler);
        // Where the text wrapped last frame. The underline only shows once the
        // mouse is over a link, so the previous layout is always there by then.
        let wraps = match (&state.read(cx).layout, hovered_piece) {
            (Some(layout), Some(_)) => wrap_indices(layout),
            _ => Vec::new(),
        };

        let mut highlights = Vec::new();
        let mut covers: Vec<(Range<usize>, Hsla)> = Vec::new();
        for (ix, Piece { range, kind, format }) in self.pieces.iter().enumerate() {
            let hovered = hovered_piece == Some(ix);
            if hidden(format) {
                // Drawn over the text, so that emoji in it are hidden too.
                let fill: Hsla = rgb(if hovered_spoiler == format.spoiler { SPOILER_HOVER } else { SPOILER }).into();
                match covers.last_mut() {
                    Some((last, color)) if last.end == range.start && *color == fill => last.end = range.end,
                    _ => covers.push((range.clone(), fill)),
                }
                highlights.push((range.clone(), HighlightStyle { color: Some(fill), ..format.style }));
                continue;
            }
            // Code and opened spoilers sit on a box, unless a mention's is there.
            let backdrop = if format.code {
                Some(c.sidebar)
            } else if format.spoiler.is_some() {
                Some(hsla(0., 0., 1., 0.1))
            } else {
                None
            };
            let with_format = |style: HighlightStyle| {
                let mut style = format.style.highlight(style);
                style.background_color = style.background_color.or(backdrop);
                style
            };
            let style = match kind {
                Kind::Plain(style) => with_format(*style),
                Kind::Emoji(_) => with_format(HighlightStyle::default()),
                Kind::Action { style, hover, .. } => with_format(if hovered { *hover } else { *style }),
                Kind::Link(_) => with_format(HighlightStyle {
                    color: Some(link_color),
                    underline: hovered.then(|| UnderlineStyle { thickness: px(1.), ..Default::default() }),
                    ..Default::default()
                }),
            };
            if !matches!(kind, Kind::Link(_)) {
                highlights.push((range.clone(), style));
                continue;
            }
            // GPUI draws an underline that carries on past a line wrap from the
            // wrong x in centered text. One that ends at the wrap and starts again
            // is drawn right, so split the link there.
            // Equal neighboring styles get merged back together, so every
            // other piece names the underline color explicitly. It's the same
            // color either way.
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
        // corners. Mentions, code and spoilers want a shorter, slightly
        // rounded box, so those backgrounds are drawn behind the text instead.
        let mut boxes: Vec<(Range<usize>, Hsla)> = Vec::new();
        if self.align == TextAlign::Left {
            for (range, style) in &mut highlights {
                if let Some(color) = style.background_color.take() {
                    // Pieces of one box next to each other make one box.
                    match boxes.last_mut() {
                        Some((last, last_color)) if last.end == range.start && *last_color == color => last.end = range.end,
                        _ => boxes.push((range.clone(), color)),
                    }
                }
            }
        }
        let gap_font = SharedString::new_static(EMOJI_GAP_FONT);
        let fonts: Vec<(Range<usize>, SharedString)> = self
            .pieces
            .iter()
            .filter_map(|piece| match piece.kind {
                Kind::Emoji(_) => Some((piece.range.clone(), gap_font.clone())),
                _ => piece.format.code.then(|| (piece.range.clone(), mono.clone())),
            })
            .collect();
        let emoji: Vec<(Range<usize>, SharedString)> = self
            .pieces
            .iter()
            .filter_map(|piece| match &piece.kind {
                Kind::Emoji(picture) => Some((piece.range.clone(), picture.clone())),
                _ => None,
            })
            .collect();
        let text = StyledText::new(self.text).with_highlights(highlights).with_font_family_overrides(fonts);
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
        // Pictures go over the gaps once the text is laid out, which is
        // during prepaint, so they're laid out then too.
        let pictures = (!emoji.is_empty()).then(|| {
            let layout = layout.clone();
            let align = self.align;
            canvas(
                move |_, window, cx| {
                    let mut pictures = Vec::new();
                    for (ix, (range, picture)) in emoji.into_iter().enumerate() {
                        let Some(gap) = row_bounds(&layout, range, align).into_iter().next() else { continue };
                        // The gap is the picture with a margin: 1.375em of 1.525em.
                        let side = gap.size.width * (1.375 / 1.525);
                        let origin = point(gap.left() + gap.size.width * (0.1 / 1.525), gap.top() + (gap.size.height - side) / 2.);
                        let mut element = img(picture).id(ix).w(side).h(side).object_fit(ObjectFit::Contain).into_any_element();
                        element.prepaint_as_root(origin, size(side, side).map(AvailableSpace::Definite), window, cx);
                        pictures.push(element);
                    }
                    pictures
                },
                |_, pictures, window, cx| {
                    for mut picture in pictures {
                        picture.paint(window, cx);
                    }
                },
            )
            .absolute()
            .inset_0()
        });
        let covers = (!covers.is_empty()).then(|| {
            let layout = layout.clone();
            canvas(
                |_, _, _| {},
                move |_, _, window, _| {
                    for (range, color) in &covers {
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
        let align = self.align;
        // The pieces that react to the mouse: links, mentions and hidden
        // spoilers.
        let clickable: Vec<Option<Range<usize>>> = self
            .pieces
            .iter()
            .map(|piece| (hidden(&piece.format) || !matches!(piece.kind, Kind::Plain(_) | Kind::Emoji(_))).then(|| piece.range.clone()))
            .collect();
        let targets: Rc<Vec<(Kind, Format)>> = Rc::new(self.pieces.into_iter().map(|piece| (piece.kind, piece.format)).collect());

        div()
            .id(self.id)
            .map(|this| match align {
                TextAlign::Left => this,
                TextAlign::Center => this.text_center(),
                TextAlign::Right => this.text_right(),
            })
            .when(hovered_piece.is_some(), |this| this.cursor_pointer())
            .on_mouse_move({
                let state = state.clone();
                move |event, _, cx| {
                    let piece = index_for_position(&layout, event.position, align).and_then(|index| {
                        clickable.iter().position(|range| range.as_ref().is_some_and(|range| range.contains(&index)))
                    });
                    set_hovered(&state, piece, cx);
                }
            })
            .on_hover({
                let state = state.clone();
                move |is_hovered, _, cx| {
                    if !is_hovered {
                        set_hovered(&state, None, cx);
                    }
                }
            })
            .on_click(move |event, window, cx| {
                let Some((kind, format)) = state.read(cx).hovered.and_then(|ix| targets.get(ix)) else { return };
                if let Some(spoiler) = format.spoiler.filter(|spoiler| !state.read(cx).revealed.contains(spoiler)) {
                    cx.stop_propagation();
                    state.update(cx, |state, cx| {
                        state.revealed.insert(spoiler);
                        state.hovered = None;
                        cx.notify();
                    });
                    return;
                }
                match kind {
                    Kind::Link(url) => open_link(url, window, cx),
                    Kind::Action { action, .. } => action(event, window, cx),
                    Kind::Plain(_) | Kind::Emoji(_) => {}
                }
            })
            .relative()
            .children(backgrounds)
            .child(text)
            .children(pictures)
            .children(covers)
    }
}

/// How far a mention's box stays from the top and bottom of its line.
const BOX_INSET: f32 = 1.5;
/// How far it reaches past the text on either side.
const BOX_PAD: f32 = 2.;

/// The boxes behind a range of left-aligned text, one per row it's on.
fn range_bounds(layout: &TextLayout, range: Range<usize>) -> Vec<Bounds<Pixels>> {
    row_bounds(layout, range, TextAlign::Left)
        .into_iter()
        .map(|bounds| {
            Bounds::from_corners(
                point(bounds.left() - px(BOX_PAD), bounds.top() + px(BOX_INSET)),
                point(bounds.right() + px(BOX_PAD), bounds.bottom() - px(BOX_INSET)),
            )
        })
        .collect()
}

/// Where a range of text is, one rectangle a line high per row it's on.
/// GPUI's own `position_for_index` puts the start of a wrapped row at the
/// end of the row before it, so this goes by the rows instead.
fn row_bounds(layout: &TextLayout, range: Range<usize>, align: TextAlign) -> Vec<Bounds<Pixels>> {
    let mut out = Vec::new();
    let width = layout.bounds().size.width;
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
                let row_x = line.unwrapped_layout.x_for_index(row_start);
                let x = |ix: usize| line.unwrapped_layout.x_for_index(ix - line_start) - row_x;
                let row_width = line.unwrapped_layout.x_for_index(row_end) - row_x;
                let shift = match align {
                    TextAlign::Left => px(0.),
                    TextAlign::Center => (width - row_width) / 2.,
                    TextAlign::Right => width - row_width,
                };
                let top = y + line_height * row as f32;
                out.push(Bounds::from_corners(origin + point(shift + x(start), top), origin + point(shift + x(end), top + line_height)));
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
    /// The link, mention or spoiler under the mouse, by piece.
    hovered: Option<usize>,
    /// Spoilers clicked open.
    revealed: HashSet<usize>,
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
