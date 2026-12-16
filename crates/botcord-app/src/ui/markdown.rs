//! A message's markdown drawn like Discord draws it: headings, subtext,
//! quotes, code blocks and lists, around text with its own styles.

use botcord_core::emoji;
use botcord_core::markdown::{self, Block, Span, Style};
use botcord_core::messages::{self, Segment};
use gpui_kit::component::ActiveTheme as _;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::id::{Id, marker::UserMarker};

use super::{
    chat::{RowContext, inline_text},
    rich_text::{Format, RichText},
};
use crate::theme::ActiveColors;

/// The bar down a quote's left side.
const QUOTE_BAR: u32 = 0x4e5058;

/// Code colors, like Discord's dark theme.
fn code_color(kind: crate::code::Kind) -> (u32, bool) {
    use crate::code::Kind;
    match kind {
        Kind::Keyword => (0xc678dd, false),
        Kind::Text => (0x98c379, false),
        Kind::Comment => (0x7f848e, true),
        Kind::Number => (0xd19a66, false),
        Kind::Function => (0x61afef, false),
        Kind::Type => (0xe5c07b, false),
        Kind::Tag => (0xe06c75, false),
        Kind::Attribute => (0xd19a66, false),
        Kind::Operator => (0x56b6c2, false),
    }
}

/// `code` with its pieces colored; the rest is plain.
fn colored_code(id: SharedString, code: &str, pieces: &[(std::ops::Range<usize>, crate::code::Kind)]) -> RichText {
    let mut text = RichText::new(id);
    let mut at = 0;
    for (range, kind) in pieces {
        if range.start > at {
            text = text.text(&code[at..range.start]);
        }
        let (color, italic) = code_color(*kind);
        let style = HighlightStyle { color: Some(rgb(color).into()), font_style: italic.then_some(FontStyle::Italic), ..Default::default() };
        text = text.span(&code[range.clone()], style);
        at = range.end;
    }
    if at < code.len() {
        text = text.text(&code[at..]);
    }
    text
}

/// `text` with its markdown, and "(edited)" after it if it was edited.
pub(super) fn markdown(
    id: SharedString,
    text: &str,
    mentions: &[(Id<UserMarker>, String)],
    edited: bool,
    context: &RowContext,
    cx: &App,
) -> AnyElement {
    let blocks = markdown::parse(text);
    let draw = Draw { mentions, context };
    let edited = edited.then(|| HighlightStyle { color: Some(cx.colors().text_muted), ..Default::default() });
    // Most messages are one paragraph: no need for anything around it.
    match blocks.as_slice() {
        [] => draw.paragraph(id, &[], edited, cx).into_any_element(),
        // Only emoji: they're shown big, like Discord does.
        [Block::Paragraph(spans)] if only_emoji(text) => div()
            .flex()
            .flex_wrap()
            .items_end()
            .gap_x(px(4.))
            .child(div().text_size(px(JUMBO_TEXT)).line_height(px(54.)).child(draw.paragraph(id, spans, None, cx)))
            .when_some(edited, |this, style| this.child(RichText::new("edited").span("(edited)", style).into_any_element()))
            .into_any_element(),
        [Block::Paragraph(spans)] => draw.paragraph(id, spans, edited, cx).into_any_element(),
        _ => div().flex().flex_col().gap(px(2.)).children(draw.blocks(&id, &blocks, 0, edited, cx)).into_any_element(),
    }
}

/// Text size that makes emoji 48px, Discord's big size: an emoji is 1.375
/// times the text size.
const JUMBO_TEXT: f32 = 48. / 1.375;
/// The most emoji a message can have and still show them big.
const JUMBO_MAX: usize = 27;

/// Whether `text` is just emoji, custom or not, and spaces.
fn only_emoji(text: &str) -> bool {
    let mut count = 0;
    for segment in messages::segments(text) {
        match segment {
            Segment::Emoji { .. } => count += 1,
            Segment::Text(text) => {
                for piece in emoji::split(text) {
                    match piece {
                        emoji::Piece::Emoji(_) => count += 1,
                        emoji::Piece::Text(text) if text.trim().is_empty() => {}
                        emoji::Piece::Text(_) => return false,
                    }
                }
            }
            _ => return false,
        }
    }
    (1..=JUMBO_MAX).contains(&count)
}

struct Draw<'a> {
    mentions: &'a [(Id<UserMarker>, String)],
    context: &'a RowContext,
}

impl Draw<'_> {
    /// `edited` is the style for "(edited)", put after the last block.
    fn blocks(&self, id: &str, blocks: &[Block], depth: usize, edited: Option<HighlightStyle>, cx: &App) -> Vec<AnyElement> {
        let c = cx.colors();
        let last = blocks.len().saturating_sub(1);
        let mut out: Vec<AnyElement> = Vec::new();
        for (ix, block) in blocks.iter().enumerate() {
            let key: SharedString = format!("{id}-{ix}").into();
            // "(edited)" goes on the last line of text, or under the last block.
            let tail = edited.filter(|_| ix == last);
            let element = match block {
                Block::Paragraph(spans) => self.paragraph(key, spans, tail, cx).into_any_element(),
                Block::Heading { level, spans } => {
                    let (size, height) = match level {
                        1 => (24., 30.),
                        2 => (20., 26.),
                        _ => (16., 22.),
                    };
                    div()
                        .when(ix > 0, |this| this.mt(px(6.)))
                        .text_size(px(size))
                        .line_height(px(height))
                        .font_weight(FontWeight::BOLD)
                        .child(self.paragraph(key, spans, tail, cx))
                        .into_any_element()
                }
                Block::Subtext(spans) => div()
                    .text_size(px(13.))
                    .line_height(px(18.))
                    .text_color(c.text_muted)
                    .child(self.paragraph(key, spans, tail, cx))
                    .into_any_element(),
                Block::Quote(inner) => div()
                    .flex()
                    .child(div().flex_none().w(px(4.)).rounded(px(4.)).bg(rgb(QUOTE_BAR)))
                    .child(div().flex_1().min_w_0().pl(px(12.)).flex().flex_col().gap(px(2.)).children(self.blocks(&key, inner, depth, tail, cx)))
                    .into_any_element(),
                Block::Code { language, code } => {
                    let text: AnyElement = match language.and_then(|language| crate::code::highlight(language, code)) {
                        Some(pieces) => colored_code(key.clone(), code, &pieces).into_any_element(),
                        None => code.to_string().into_any_element(),
                    };
                    let element = div()
                        .my(px(2.))
                        .w_full()
                        .p(px(8.))
                        .rounded(px(4.))
                        .border_1()
                        .border_color(c.border)
                        .bg(c.sidebar)
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(px(14.))
                        .line_height(px(18.))
                        .child(text)
                        .into_any_element();
                    out.push(element);
                    if let Some(style) = tail {
                        out.push(RichText::new(key).span("(edited)", style).into_any_element());
                    }
                    continue;
                }
                Block::List { start, items } => {
                    let last_item = items.len().saturating_sub(1);
                    div()
                        .flex()
                        .flex_col()
                        .children(items.iter().enumerate().map(|(n, item)| {
                            let marker = match start {
                                Some(start) => format!("{}.", start + n as u64),
                                None if depth.is_multiple_of(2) => "•".to_owned(),
                                None => "◦".to_owned(),
                            };
                            div()
                                .flex()
                                .child(div().flex_none().min_w(px(22.)).pr(px(6.)).flex().justify_end().child(marker))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .flex()
                                        .flex_col()
                                        .children(self.blocks(&format!("{key}-{n}"), item, depth + 1, tail.filter(|_| n == last_item), cx)),
                                )
                        }))
                        .into_any_element()
                }
            };
            out.push(element);
        }
        out
    }

    /// Text in its styles, with links and mentions in it.
    fn paragraph(&self, id: SharedString, spans: &[Span], edited: Option<HighlightStyle>, cx: &App) -> RichText {
        let mut rich = RichText::new(id);
        for span in spans {
            rich = rich.format(format(span.style));
            rich = if span.style.code { rich.text(span.text) } else { inline_text(rich, span.text, self.mentions, self.context, cx) };
        }
        rich = rich.format(Format::default());
        match edited {
            Some(style) if spans.is_empty() => rich.span("(edited)", style),
            Some(style) => rich.span(" (edited)", style),
            None => rich,
        }
    }
}

fn format(style: Style) -> Format {
    Format {
        style: HighlightStyle {
            font_weight: style.bold.then_some(FontWeight::BOLD),
            font_style: style.italic.then_some(FontStyle::Italic),
            underline: style.underline.then(|| UnderlineStyle { thickness: px(1.), ..Default::default() }),
            strikethrough: style.strike.then(|| StrikethroughStyle { thickness: px(1.), ..Default::default() }),
            ..Default::default()
        },
        code: style.code,
        spoiler: style.spoiler,
    }
}
