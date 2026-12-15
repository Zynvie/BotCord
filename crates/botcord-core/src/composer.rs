//! What the message box draws as it's typed: markdown styles over the
//! text, with its markers kept and dimmed, and mentions, channels and
//! timestamps as tokens.

use std::ops::Range;

use crate::messages::{self, Segment};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Style {
    /// `**`, `> `, `# ` and the like: shown, but dimmed.
    Marker,
    Bold,
    Italic,
    Underline,
    Strike,
    Spoiler,
    Code,
    CodeBlock,
    Heading,
    Subtext,
    Link,
    Mention,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Span {
    pub range: Range<usize>,
    pub style: Style,
}

/// A Discord `<…>` token, or `@everyone`, and where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Token<'a> {
    pub range: Range<usize>,
    pub segment: Segment<'a>,
}

/// Puts `raw` in place of each range of `shown` it stands for: what the
/// message box shows by name goes back to Discord's `<…>` form.
pub fn to_raw(shown: &str, mentions: &[(Range<usize>, String)]) -> String {
    let mut sorted: Vec<&(Range<usize>, String)> = mentions.iter().filter(|(range, _)| range.end <= shown.len() && shown.is_char_boundary(range.start) && shown.is_char_boundary(range.end)).collect();
    sorted.sort_by_key(|(range, _)| range.start);
    let mut out = String::with_capacity(shown.len());
    let mut at = 0;
    for (range, raw) in sorted {
        if range.start < at {
            continue;
        }
        out.push_str(&shown[at..range.start]);
        out.push_str(raw);
        at = range.end;
    }
    out.push_str(&shown[at..]);
    out
}

/// The mentions, channels, emoji, timestamps and commands in `text`.
pub fn tokens(text: &str) -> Vec<Token<'_>> {
    let base = text.as_ptr() as usize;
    let mut out = Vec::new();
    let mut from = 0;
    for segment in messages::segments(text) {
        let (start, len) = match segment {
            Segment::Text(part) | Segment::Link(part) => {
                from = part.as_ptr() as usize - base + part.len();
                continue;
            }
            Segment::MaskedLink { url, .. } => {
                from = url.as_ptr() as usize - base + url.len();
                continue;
            }
            Segment::Everyone(name) => (name.as_ptr() as usize - base, name.len()),
            _ => {
                // The rest borrow nothing to find them by: they start at the
                // next `<` and end at its `>`.
                let Some(start) = text[from..].find('<').map(|at| from + at) else { continue };
                let Some(end) = text[start..].find('>').map(|at| start + at + 1) else { continue };
                (start, end - start)
            }
        };
        from = start + len;
        out.push(Token { range: start..start + len, segment });
    }
    out
}

const PAIRS: [(&str, Style); 6] = [("**", Style::Bold), ("__", Style::Underline), ("~~", Style::Strike), ("||", Style::Spoiler), ("*", Style::Italic), ("_", Style::Italic)];

/// The styles to draw over `text`, as Discord's markdown reads it.
pub fn styles(text: &str) -> Vec<Span> {
    styles_around(text, &[])
}

/// Like [`styles`], leaving `skip` alone: mentions shown by name.
pub fn styles_around(text: &str, skip: &[Range<usize>]) -> Vec<Span> {
    let mut out = Vec::new();
    // What no other style may start inside: code, tokens, links, escapes.
    let mut taken = vec![false; text.len()];
    for range in skip {
        taken[range.start.min(text.len())..range.end.min(text.len())].iter_mut().for_each(|at| *at = true);
    }
    let take = |range: &Range<usize>, taken: &mut Vec<bool>| taken[range.clone()].iter_mut().for_each(|at| *at = true);
    let bytes = text.as_bytes();

    // Code blocks first: nothing inside them is markdown.
    let mut at = 0;
    while let Some(start) = text[at..].find("```").map(|found| at + found) {
        let Some(end) = text[start + 3..].find("```").map(|found| start + 3 + found) else { break };
        out.push(Span { range: start..start + 3, style: Style::Marker });
        if end > start + 3 {
            out.push(Span { range: start + 3..end, style: Style::CodeBlock });
        }
        out.push(Span { range: end..end + 3, style: Style::Marker });
        take(&(start..end + 3), &mut taken);
        at = end + 3;
    }

    // Inline code, in one or two backticks.
    let mut at = 0;
    while at < bytes.len() {
        if taken[at] || bytes[at] != b'`' {
            at += 1;
            continue;
        }
        let ticks = if bytes.get(at + 1) == Some(&b'`') { 2 } else { 1 };
        let fence = &text[at..at + ticks];
        let close = text[at + ticks..].find(fence).map(|found| at + ticks + found).filter(|close| !taken[*close]);
        match close {
            Some(close) if close > at + ticks => {
                out.push(Span { range: at..at + ticks, style: Style::Marker });
                out.push(Span { range: at + ticks..close, style: Style::Code });
                out.push(Span { range: close..close + ticks, style: Style::Marker });
                take(&(at..close + ticks), &mut taken);
                at = close + ticks;
            }
            _ => at += ticks,
        }
    }

    for token in tokens(text) {
        if !taken[token.range.start] {
            take(&token.range, &mut taken);
            out.push(Span { range: token.range, style: Style::Mention });
        }
    }
    for link in messages::link_ranges(text) {
        if !taken[link.start] {
            take(&link, &mut taken);
            out.push(Span { range: link, style: Style::Link });
        }
    }

    // A backslash keeps the next mark as it is.
    let mut at = 0;
    while at + 1 < bytes.len() {
        if !taken[at] && bytes[at] == b'\\' && bytes[at + 1].is_ascii_punctuation() {
            out.push(Span { range: at..at + 1, style: Style::Marker });
            take(&(at..at + 2), &mut taken);
            at += 2;
        } else {
            at += 1;
        }
    }

    // Quotes, headings, subtext and lists, at the start of a line.
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        let end = start + line.trim_end_matches('\n').len();
        let mut at = start;
        if !taken.get(at).copied().unwrap_or(true) {
            for quote in [">>> ", "> "] {
                if text[at..end].starts_with(quote) {
                    out.push(Span { range: at..at + quote.len(), style: Style::Marker });
                    take(&(at..at + quote.len()), &mut taken);
                    at += quote.len();
                    break;
                }
            }
            let heading = ["### ", "## ", "# ", "-# "].into_iter().find(|mark| text[at..end].starts_with(mark));
            if let Some(mark) = heading {
                out.push(Span { range: at..at + mark.len(), style: Style::Marker });
                take(&(at..at + mark.len()), &mut taken);
                if end > at + mark.len() {
                    out.push(Span { range: at + mark.len()..end, style: if mark == "-# " { Style::Subtext } else { Style::Heading } });
                }
            } else if ["- ", "* "].iter().any(|mark| text[at..end].starts_with(mark)) {
                out.push(Span { range: at..at + 1, style: Style::Marker });
                take(&(at..at + 1), &mut taken);
            }
        }
        start += line.len();
    }

    inline(text, 0..text.len(), &taken, &mut out);
    out
}

/// Bold, italics, underline, strikethrough and spoilers in `range`, and
/// inside each of them in turn.
fn inline(text: &str, range: Range<usize>, taken: &[bool], out: &mut Vec<Span>) {
    let bytes = text.as_bytes();
    let word = |at: usize| text[at..].chars().next().is_some_and(char::is_alphanumeric);
    let word_before = |at: usize| text[..at].chars().next_back().is_some_and(char::is_alphanumeric);
    let mut at = range.start;
    'scan: while at < range.end {
        if taken[at] {
            at += 1;
            continue;
        }
        for (mark, style) in PAIRS {
            let len = mark.len();
            if !text[at..range.end].starts_with(mark) || at + len >= range.end {
                continue;
            }
            // `*` opens only before text, `_` only at the start of a word.
            if (mark == "*" || mark == "_") && text[at + len..].starts_with(char::is_whitespace) {
                continue;
            }
            if mark == "_" && word_before(at) {
                continue;
            }
            let mut close = at + len + 1;
            let found = loop {
                if close + len > range.end {
                    break None;
                }
                if taken[close] || !text[close..].starts_with(mark) || !text.is_char_boundary(close) {
                    close += 1;
                    continue;
                }
                // A single `*` or `_` isn't half of a double one.
                if len == 1 && close + 1 < range.end && bytes[close + 1] == mark.as_bytes()[0] {
                    close += 2;
                    continue;
                }
                if mark == "*" && text[..close].ends_with(char::is_whitespace) {
                    close += 1;
                    continue;
                }
                if mark == "_" && word(close + 1) {
                    close += 1;
                    continue;
                }
                // `***` after text closes the inner `*` first.
                while len == 2 && close + len < range.end && bytes[close + len] == mark.as_bytes()[0] && !taken[close + len] {
                    close += 1;
                }
                break Some(close);
            };
            let Some(close) = found else { continue };
            out.push(Span { range: at..at + len, style: Style::Marker });
            out.push(Span { range: at + len..close, style });
            out.push(Span { range: close..close + len, style: Style::Marker });
            inline(text, at + len..close, taken, out);
            at = close + len;
            continue 'scan;
        }
        at += text[at..].chars().next().map_or(1, char::len_utf8);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(text: &str, style: Style) -> Vec<&str> {
        let mut spans = styles(text);
        spans.sort_by_key(|span| span.range.start);
        spans.into_iter().filter(|span| span.style == style).map(|span| &text[span.range]).collect()
    }

    #[test]
    fn reads_emphasis() {
        let text = "a **bold *both*** and __under__ ~~gone~~ ||secret|| *it* _it_ snake_case_name";
        assert_eq!(find(text, Style::Bold), ["bold *both*"]);
        assert_eq!(find(text, Style::Italic), ["both", "it", "it"]);
        assert_eq!(find(text, Style::Underline), ["under"]);
        assert_eq!(find(text, Style::Strike), ["gone"]);
        assert_eq!(find(text, Style::Spoiler), ["secret"]);
    }

    #[test]
    fn leaves_code_alone() {
        let text = "`**not bold**` and ```rust\nlet *x* = 1;\n``` then **yes**";
        assert_eq!(find(text, Style::Code), ["**not bold**"]);
        assert_eq!(find(text, Style::CodeBlock), ["rust\nlet *x* = 1;\n"]);
        assert_eq!(find(text, Style::Bold), ["yes"]);
    }

    #[test]
    fn reads_lines() {
        let text = "# Title\n> quoted **x**\n-# small\n- item\n\\*not*";
        assert_eq!(find(text, Style::Heading), ["Title"]);
        assert_eq!(find(text, Style::Subtext), ["small"]);
        assert_eq!(find(text, Style::Bold), ["x"]);
        assert!(find(text, Style::Italic).is_empty());
        assert_eq!(find(text, Style::Marker), ["# ", "> ", "**", "**", "-# ", "-", "\\"]);
    }

    #[test]
    fn puts_mentions_back() {
        let shown = "hi @Ferris and #general!";
        assert_eq!(to_raw(shown, &[(15..23, "<#2>".into()), (3..10, "<@1>".into())]), "hi <@1> and <#2>!");
    }

    #[test]
    fn finds_tokens() {
        let text = "hi <@123> in <#456> at <t:1700000000:R> @everyone see https://a.b/c_d_";
        let found: Vec<&str> = tokens(text).iter().map(|token| &text[token.range.clone()]).collect();
        assert_eq!(found, ["<@123>", "<#456>", "<t:1700000000:R>", "@everyone"]);
        assert_eq!(find(text, Style::Link), ["https://a.b/c_d_"]);
        assert!(find(text, Style::Italic).is_empty());
    }
}
