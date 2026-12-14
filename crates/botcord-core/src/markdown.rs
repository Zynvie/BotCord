//! Discord's markdown: bold, italics, underline, strikethrough, code,
//! spoilers, headings, subtext, quotes, code blocks and lists.
//!
//! The parser works the way Discord's does: at each place in the text it
//! tries the rules in order and takes the first that fits, so `**` is bold
//! before `*` is italics, and links are left as they are.

use std::ops::Range;

use crate::messages;

/// How a piece of text is drawn.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Style {
    pub bold: bool,
    pub italic: bool,
    pub underline: bool,
    pub strike: bool,
    pub code: bool,
    /// Which spoiler of the message it's in, counting from 0.
    pub spoiler: Option<usize>,
}

/// A piece of text in one style, as written in the message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Span<'a> {
    pub text: &'a str,
    pub style: Style,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block<'a> {
    /// Text and the line breaks in it.
    Paragraph(Vec<Span<'a>>),
    /// `# `, `## ` or `### `.
    Heading { level: u8, spans: Vec<Span<'a>> },
    /// `-# `, small and dim.
    Subtext(Vec<Span<'a>>),
    /// `> ` lines, or everything after `>>> `.
    Quote(Vec<Block<'a>>),
    /// Between ``` marks, with the language written after the first ones.
    Code { language: Option<&'a str>, code: &'a str },
    /// `- ` or `* ` items, or `1. ` items numbered from the first one's.
    List { start: Option<u64>, items: Vec<Vec<Block<'a>>> },
}

/// The blocks in a message's text.
pub fn parse(text: &str) -> Vec<Block<'_>> {
    let mut parser = Parser { root: text, links: messages::link_ranges(text), spoilers: 0 };
    parser.blocks(0..text.len(), true)
}

/// The text as one line without its markdown, for reply previews. Spoilers
/// stay hidden.
pub fn plain(text: &str) -> String {
    fn spans(spans: &[Span], out: &mut String) {
        for span in spans {
            match span.style.spoiler {
                Some(_) => out.extend(std::iter::repeat_n('█', span.text.chars().count().min(12))),
                None => out.push_str(span.text),
            }
        }
    }
    fn blocks(list: &[Block], out: &mut String) {
        for block in list {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
            match block {
                Block::Paragraph(text) | Block::Heading { spans: text, .. } | Block::Subtext(text) => spans(text, out),
                Block::Quote(inner) => blocks(inner, out),
                Block::Code { code, .. } => out.push_str(code),
                Block::List { items, .. } => items.iter().for_each(|item| blocks(item, out)),
            }
        }
    }
    let mut out = String::new();
    blocks(&parse(text), &mut out);
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// A mark that wraps text, and what it does to the text's style. Earlier
/// ones are tried first.
type Rule = (&'static str, fn(&mut Style));

const RULES: [Rule; 6] = [
    ("||", |_| {}),
    ("**", |style| style.bold = true),
    ("__", |style| style.underline = true),
    ("~~", |style| style.strike = true),
    ("*", |style| style.italic = true),
    ("_", |style| style.italic = true),
];

struct Parser<'a> {
    root: &'a str,
    /// Links, which markdown doesn't reach into.
    links: Vec<Range<usize>>,
    /// Spoilers found so far.
    spoilers: usize,
}

/// A line that's an item of a list: how far it's indented, its number if it
/// has one, and where its text is.
struct Item {
    indent: usize,
    number: Option<u64>,
    text: Range<usize>,
}

impl<'a> Parser<'a> {
    /// Blocks in `range`, a stretch of the text that code blocks can be in.
    fn blocks(&mut self, range: Range<usize>, quotes: bool) -> Vec<Block<'a>> {
        let mut out = Vec::new();
        let mut text_start = range.start;
        let mut search = range.start;
        while let Some((start, language, code, end)) = self.code_block(search..range.end) {
            // A line break between text and a code block only separates them.
            let mut before = text_start..start;
            if self.root[before.clone()].ends_with('\n') {
                before.end -= 1;
            }
            self.text_blocks(before, quotes, &mut out);
            out.push(Block::Code { language, code });
            text_start = if self.root[end..range.end].starts_with('\n') { end + 1 } else { end };
            search = text_start;
        }
        self.text_blocks(text_start..range.end, quotes, &mut out);
        out
    }

    fn text_blocks(&mut self, range: Range<usize>, quotes: bool, out: &mut Vec<Block<'a>>) {
        if range.is_empty() {
            return;
        }
        let mut lines = Vec::new();
        let mut start = range.start;
        for line in self.root[range.clone()].split('\n') {
            lines.push(start..start + line.len());
            start += line.len() + 1;
        }
        self.line_blocks(&lines, quotes, out);
    }

    /// The next code block in `range`: where it starts, its language and
    /// code, and where it ends.
    fn code_block(&self, range: Range<usize>) -> Option<(usize, Option<&'a str>, &'a str, usize)> {
        let root = self.root;
        let mut search = range.start;
        loop {
            let open = search + root[search..range.end].find("```")?;
            let after = open + 3;
            let close = |from: usize| -> Option<(&'a str, usize)> {
                // The code starts at its first character that isn't a line
                // break, and ends before the line breaks ahead of the ```.
                let start = from + root[from..range.end].find(|c| c != '\n')?;
                let end = start + root[start..range.end].find("```")?;
                (end > start).then(|| (root[start..end].trim_end_matches('\n'), end + 3))
            };
            let language = root[after..range.end]
                .find('\n')
                .map(|at| &root[after..after + at])
                .filter(|word| !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "_+-.#".contains(c)));
            let found = language
                .and_then(|word| close(after + word.len() + 1).map(|(code, end)| (Some(word), code, end)))
                .or_else(|| close(after).map(|(code, end)| (None, code, end)));
            match found {
                Some((language, code, end)) => return Some((open, language, code, end)),
                None => search = after,
            }
        }
    }

    /// Blocks made of whole lines: quotes, headings, subtext, lists and the
    /// paragraphs between them.
    fn line_blocks(&mut self, lines: &[Range<usize>], quotes: bool, out: &mut Vec<Block<'a>>) {
        let root = self.root;
        let mut paragraph: Vec<Range<usize>> = Vec::new();
        let mut i = 0;
        while i < lines.len() {
            let range = lines[i].clone();
            let line = &root[range.clone()];
            if quotes && (line.starts_with(">>> ") || line == ">>>") {
                self.paragraph(&mut paragraph, out);
                let start = (range.start + 4).min(lines[lines.len() - 1].end);
                let inner = self.blocks(start..lines[lines.len() - 1].end, false);
                out.push(Block::Quote(inner));
                return;
            }
            if quotes && (line.starts_with("> ") || line == ">") {
                self.paragraph(&mut paragraph, out);
                let mut inner_lines = Vec::new();
                while let Some(line) = lines.get(i).filter(|line| root[(*line).clone()].starts_with("> ") || &root[(*line).clone()] == ">") {
                    inner_lines.push((line.start + 2).min(line.end)..line.end);
                    i += 1;
                }
                let mut inner = Vec::new();
                self.line_blocks(&inner_lines, false, &mut inner);
                out.push(Block::Quote(inner));
                continue;
            }
            let hashes = line.bytes().take_while(|&b| b == b'#').count();
            if (1..=3).contains(&hashes) && line[hashes..].starts_with(' ') && !line[hashes + 1..].trim().is_empty() {
                self.paragraph(&mut paragraph, out);
                let spans = self.inline(range.start + hashes + 1..range.end);
                out.push(Block::Heading { level: hashes as u8, spans });
                i += 1;
                continue;
            }
            if line.starts_with("-# ") && !line[3..].trim().is_empty() {
                self.paragraph(&mut paragraph, out);
                out.push(Block::Subtext(self.inline(range.start + 3..range.end)));
                i += 1;
                continue;
            }
            if list_item(root, range.clone()).is_some() {
                self.paragraph(&mut paragraph, out);
                let mut items: Vec<Item> = Vec::new();
                while let Some(item) = lines.get(i).and_then(|line| list_item(root, line.clone())) {
                    // Numbers after bullets, or bullets after numbers, start a new list.
                    if let Some(first) = items.first()
                        && item.indent <= first.indent
                        && item.number.is_some() != first.number.is_some()
                    {
                        break;
                    }
                    items.push(item);
                    i += 1;
                }
                out.push(self.list(&items));
                continue;
            }
            paragraph.push(range);
            i += 1;
        }
        self.paragraph(&mut paragraph, out);
    }

    /// Ends the paragraph made of `lines`, if there is one.
    fn paragraph(&mut self, lines: &mut Vec<Range<usize>>, out: &mut Vec<Block<'a>>) {
        if lines.is_empty() {
            return;
        }
        let mut spans = Vec::new();
        // Lines next to each other in the text are read as one stretch, so
        // that bold and the like can run across them. Quoted lines aren't.
        let mut k = 0;
        while k < lines.len() {
            if k > 0 {
                // The line break after the stretch before.
                let end = lines[k - 1].end;
                push(&mut spans, self.root, end..end + 1, Style::default());
            }
            let start = lines[k].start;
            while k + 1 < lines.len() && lines[k + 1].start == lines[k].end + 1 {
                k += 1;
            }
            let end = lines[k].end;
            self.inline_into(start..end, Style::default(), &mut spans);
            k += 1;
        }
        lines.clear();
        out.push(Block::Paragraph(spans));
    }

    fn list(&mut self, items: &[Item]) -> Block<'a> {
        let base = items[0].indent;
        let mut out: Vec<Vec<Block<'a>>> = Vec::new();
        let mut k = 0;
        while k < items.len() {
            if items[k].indent > base && !out.is_empty() {
                let nested = k + items[k..].iter().take_while(|item| item.indent > base).count();
                let list = self.list(&items[k..nested]);
                out.last_mut().expect("checked").push(list);
                k = nested;
                continue;
            }
            out.push(vec![Block::Paragraph(self.inline(items[k].text.clone()))]);
            k += 1;
        }
        Block::List { start: items[0].number, items: out }
    }

    fn inline(&mut self, range: Range<usize>) -> Vec<Span<'a>> {
        let mut out = Vec::new();
        self.inline_into(range, Style::default(), &mut out);
        out
    }

    /// The link starting at `at`, if there is one.
    fn link_at(&self, at: usize) -> Option<Range<usize>> {
        self.links.iter().find(|link| link.start == at).cloned()
    }

    fn inline_into(&mut self, range: Range<usize>, style: Style, out: &mut Vec<Span<'a>>) {
        let root = self.root;
        let bytes = root.as_bytes();
        let mut plain = range.start;
        let mut i = range.start;
        while i < range.end {
            if let Some(link) = self.link_at(i) {
                i = link.end.min(range.end);
                continue;
            }
            let rest = &root[i..range.end];
            // `\*` is a plain `*`.
            if rest.starts_with('\\') && rest[1..].starts_with(|c: char| c.is_ascii_punctuation()) {
                push(out, root, plain..i, style);
                plain = i + 1;
                i += 2;
                continue;
            }
            if rest.starts_with('`') {
                let ticks = rest.bytes().take_while(|&b| b == b'`').count();
                match self.code_span(i, ticks, range.end) {
                    Some((code, end)) => {
                        push(out, root, plain..i, style);
                        push(out, root, code, Style { code: true, ..style });
                        i = end;
                        plain = end;
                    }
                    None => i += ticks,
                }
                continue;
            }

            let found = RULES.iter().find_map(|(mark, apply)| {
                if !rest.starts_with(mark) {
                    return None;
                }
                self.close(i, mark, range.end).map(|close| (*mark, *apply, close))
            });
            if let Some((mark, apply, close)) = found {
                push(out, root, plain..i, style);
                let mut inner = style;
                apply(&mut inner);
                if mark == "||" {
                    inner.spoiler = Some(self.spoilers);
                    self.spoilers += 1;
                }
                self.inline_into(i + mark.len()..close, inner, out);
                i = close + mark.len();
                plain = i;
                continue;
            }
            i += rest.chars().next().map_or(1, char::len_utf8);
            // Runs of a mark that didn't open anything are passed over whole,
            // so `***` with no match doesn't try again from its middle.
            while matches!(bytes.get(i), Some(b'*' | b'_' | b'~' | b'|')) && bytes[i] == bytes[i - 1] && i < range.end {
                i += 1;
            }
        }
        push(out, root, plain..range.end, style);
    }

    /// The code of a `` ` `` span opened by `ticks` backticks at `at`, and
    /// where the span ends.
    fn code_span(&self, at: usize, ticks: usize, end: usize) -> Option<(Range<usize>, usize)> {
        let bytes = self.root.as_bytes();
        let mut j = at + ticks;
        while j < end {
            if bytes[j] == b'`' {
                let run = bytes[j..end].iter().take_while(|&&b| b == b'`').count();
                if run == ticks && j > at + ticks {
                    let mut code = at + ticks..j;
                    // `` ` code ` `` drops one space on each side.
                    let text = &self.root[code.clone()];
                    if text.len() > 2 && text.starts_with(' ') && text.ends_with(' ') && !text.trim().is_empty() {
                        code = code.start + 1..code.end - 1;
                    }
                    return Some((code, j + ticks));
                }
                j += run;
            } else {
                j += 1;
            }
        }
        None
    }

    /// Where `mark`, opened at `at`, is closed before `end`.
    fn close(&self, at: usize, mark: &str, end: usize) -> Option<usize> {
        let root = self.root;
        let bytes = root.as_bytes();
        let start = at + mark.len();
        let single = mark.len() == 1;
        let first = root[start..end].chars().next()?;
        if single && first.is_whitespace() {
            return None;
        }
        // `_` only opens at the start of a word, so snake_case stays.
        if mark == "_" && root[..at].chars().next_back().is_some_and(|c| c.is_alphanumeric() || c == '_') {
            return None;
        }
        let repeat = mark.as_bytes()[0];
        let mut j = start;
        while j < end {
            if let Some(link) = self.link_at(j) {
                j = link.end;
                continue;
            }
            if bytes[j] == b'\\' && j + 1 < end {
                j += 1 + root[j + 1..].chars().next().map_or(1, char::len_utf8);
                continue;
            }
            if root[j..end].starts_with(mark) && j > start {
                // What follows inside this stretch: the rest belongs to marks around it.
                let after = (j + mark.len() < end).then(|| bytes[j + mark.len()]);
                let fits = if single {
                    let before = root[..j].chars().next_back().unwrap_or(' ');
                    // A doubled mark inside is bold or underline, not the end.
                    let doubled = after == Some(repeat);
                    let word_after = mark == "_" && root[j + 1..].chars().next().is_some_and(char::is_alphanumeric);
                    !doubled && !before.is_whitespace() && !word_after
                } else {
                    // The longest run of the mark closes: `**a***` is bold `a*`.
                    after != Some(repeat) || mark == "||"
                };
                if fits {
                    return Some(j);
                }
                if single && after == Some(repeat) {
                    j += 2;
                    continue;
                }
            }
            j += root[j..].chars().next().map_or(1, char::len_utf8);
        }
        None
    }
}

/// `- item`, `* item` or `1. item`.
fn list_item(root: &str, line: Range<usize>) -> Option<Item> {
    let text = &root[line.clone()];
    let indent = text.bytes().take_while(|&b| b == b' ').count();
    let rest = &text[indent..];
    let (number, marker) = if rest.starts_with("- ") || rest.starts_with("* ") {
        (None, 2)
    } else {
        let digits = rest.bytes().take_while(u8::is_ascii_digit).count();
        if !(1..=9).contains(&digits) || !rest[digits..].starts_with(". ") {
            return None;
        }
        (Some(rest[..digits].parse().ok()?), digits + 2)
    };
    let start = line.start + indent + marker;
    (!root[start..line.end].trim().is_empty()).then_some(Item { indent, number, text: start..line.end })
}

/// Adds `range` of the text in `style`, joined to the piece before if that
/// one is right before it in the same style.
fn push<'a>(out: &mut Vec<Span<'a>>, root: &'a str, range: Range<usize>, style: Style) {
    if range.is_empty() {
        return;
    }
    if let Some(last) = out.last_mut() {
        let last_end = last.text.as_ptr() as usize - root.as_ptr() as usize + last.text.len();
        if last.style == style && last_end == range.start {
            last.text = &root[range.start - last.text.len()..range.end];
            return;
        }
    }
    out.push(Span { text: &root[range], style });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bold() -> Style {
        Style { bold: true, ..Style::default() }
    }

    fn italic() -> Style {
        Style { italic: true, ..Style::default() }
    }

    /// The paragraph's pieces, as (text, style) pairs.
    fn spans(text: &str) -> Vec<(&str, Style)> {
        match parse(text).as_slice() {
            [Block::Paragraph(spans)] => spans.iter().map(|span| (span.text, span.style)).collect(),
            other => panic!("not one paragraph: {other:?}"),
        }
    }

    fn plain(text: &str) -> Vec<(&str, Style)> {
        vec![(text, Style::default())]
    }

    #[test]
    fn styles_text() {
        assert_eq!(spans("a **b** c"), vec![("a ", Style::default()), ("b", bold()), (" c", Style::default())]);
        assert_eq!(spans("*i* _j_"), vec![("i", italic()), (" ", Style::default()), ("j", italic())]);
        assert_eq!(spans("__u__"), vec![("u", Style { underline: true, ..Style::default() })]);
        assert_eq!(spans("~~s~~"), vec![("s", Style { strike: true, ..Style::default() })]);
        assert_eq!(spans("***both***"), vec![("both", Style { bold: true, italic: true, ..Style::default() })]);
        assert_eq!(spans("**a *b* c**"), vec![("a ", bold()), ("b", Style { italic: true, ..bold() }), (" c", bold())]);
        assert_eq!(spans("*a **b** c*")[1], ("b", Style { bold: true, italic: true, ..Style::default() }));
    }

    #[test]
    fn leaves_what_isnt_markdown() {
        assert_eq!(spans("snake_case_name"), plain("snake_case_name"));
        assert_eq!(spans("2 * 3 * 4"), plain("2 * 3 * 4"));
        assert_eq!(spans("**not closed"), plain("**not closed"));
        assert_eq!(spans("****"), plain("****"));
        assert_eq!(spans("https://example.com/a_b_c_d"), plain("https://example.com/a_b_c_d"));
        assert_eq!(spans("[a_b](https://x.com/_y_) _z_")[1], ("z", italic()));
    }

    #[test]
    fn escapes_marks() {
        assert_eq!(spans(r"\*not\*"), vec![("*not", Style::default()), ("*", Style::default())]);
        assert_eq!(super::plain(r"\*\*x\*\*"), "**x**");
    }

    #[test]
    fn finds_code_and_spoilers() {
        let code = Style { code: true, ..Style::default() };
        assert_eq!(spans("run `cargo **build**` now")[1], ("cargo **build**", code));
        assert_eq!(spans("``a ` b``"), vec![("a ` b", code)]);
        let found = spans("||one|| and ||**two**||");
        assert_eq!(found[0], ("one", Style { spoiler: Some(0), ..Style::default() }));
        assert_eq!(found[2], ("two", Style { spoiler: Some(1), ..bold() }));
    }

    #[test]
    fn finds_line_blocks() {
        let blocks = parse("# Title\n-# small\ntext\nmore");
        assert_eq!(blocks.len(), 3);
        assert!(matches!(&blocks[0], Block::Heading { level: 1, spans } if spans[0].text == "Title"));
        assert!(matches!(&blocks[1], Block::Subtext(spans) if spans[0].text == "small"));
        assert!(matches!(&blocks[2], Block::Paragraph(spans) if spans[0].text == "text\nmore"));
        assert!(matches!(parse("#nope").as_slice(), [Block::Paragraph(_)]));
        assert!(matches!(parse("#### four").as_slice(), [Block::Paragraph(_)]));
    }

    #[test]
    fn finds_quotes() {
        let blocks = parse("> one\n> **two**\nafter");
        let Block::Quote(inner) = &blocks[0] else { panic!("{blocks:?}") };
        let Block::Paragraph(spans) = &inner[0] else { panic!("{inner:?}") };
        let texts: Vec<_> = spans.iter().map(|span| span.text).collect();
        assert_eq!(texts, ["one\n", "two"]);
        assert_eq!(spans[1].style, bold());
        assert!(matches!(&blocks[1], Block::Paragraph(spans) if spans[0].text == "after"));
        let all = parse("before\n>>> all\nof\n# this");
        assert!(matches!(&all[1], Block::Quote(inner) if inner.len() == 2));
        assert!(matches!(parse(">not a quote").as_slice(), [Block::Paragraph(_)]));
    }

    #[test]
    fn finds_code_blocks() {
        let blocks = parse("look:\n```rust\nfn main() {}\n```\ndone");
        assert_eq!(blocks.len(), 3);
        assert_eq!(blocks[1], Block::Code { language: Some("rust"), code: "fn main() {}" });
        assert!(matches!(&blocks[2], Block::Paragraph(spans) if spans[0].text == "done"));
        assert_eq!(parse("```just code```"), vec![Block::Code { language: None, code: "just code" }]);
        assert_eq!(parse("```word\n```"), vec![Block::Code { language: None, code: "word" }]);
        assert!(matches!(parse("``````").as_slice(), [Block::Paragraph(_)]));
        assert_eq!(parse("```\n**not bold**\n```"), vec![Block::Code { language: None, code: "**not bold**" }]);
    }

    #[test]
    fn finds_lists() {
        let blocks = parse("- one\n- two\n  - inner\n- three");
        let Block::List { start: None, items } = &blocks[0] else { panic!("{blocks:?}") };
        assert_eq!(items.len(), 3);
        assert!(matches!(&items[1][1], Block::List { items, .. } if items.len() == 1));
        assert!(matches!(&parse("3. c\n4. d")[0], Block::List { start: Some(3), items } if items.len() == 2));
        assert!(matches!(parse("-not a list").as_slice(), [Block::Paragraph(_)]));
        assert!(matches!(parse("- a\n1. b").as_slice(), [Block::List { start: None, .. }, Block::List { start: Some(1), .. }]));
    }

    #[test]
    fn writes_previews_plainly() {
        assert_eq!(super::plain("# Hi\n**bold** and ||secret||\n- item"), "Hi bold and ██████ item");
    }
}
