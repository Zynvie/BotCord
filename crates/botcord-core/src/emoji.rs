//! Unicode emoji: Discord's names for them, the picker's categories, and
//! finding them in text. Built from `data/emoji.tsv`, which
//! `scripts/emoji.py` makes.

use std::collections::HashMap;
use std::sync::OnceLock;

/// The emoji picker's categories, in Discord's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    People,
    Nature,
    Food,
    Activities,
    Travel,
    Objects,
    Symbols,
    Flags,
}

impl Category {
    pub const ALL: [Category; 8] = [
        Category::People,
        Category::Nature,
        Category::Food,
        Category::Activities,
        Category::Travel,
        Category::Objects,
        Category::Symbols,
        Category::Flags,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Category::People => "People",
            Category::Nature => "Nature",
            Category::Food => "Food",
            Category::Activities => "Activities",
            Category::Travel => "Travel",
            Category::Objects => "Objects",
            Category::Symbols => "Symbols",
            Category::Flags => "Flags",
        }
    }

    fn parse(text: &str) -> Option<Self> {
        Some(match text {
            "people" => Category::People,
            "nature" => Category::Nature,
            "food" => Category::Food,
            "activities" => Category::Activities,
            "travel" => Category::Travel,
            "objects" => Category::Objects,
            "symbols" => Category::Symbols,
            "flags" => Category::Flags,
            _ => return None,
        })
    }
}

/// One emoji, as the picker lists it.
#[derive(Debug)]
pub struct Emoji {
    pub emoji: &'static str,
    pub category: Category,
    /// Discord's names for it, the usual one first, like `joy`.
    pub names: Vec<&'static str>,
    /// More words it's found by when searching.
    pub words: Vec<&'static str>,
    /// It with each of the five skin tones, lightest first, if it takes one.
    pub skins: Vec<&'static str>,
}

impl Emoji {
    pub fn name(&self) -> &'static str {
        self.names[0]
    }

    /// It in skin tone `tone` (1 to 5), or as it is for 0 or if it takes none.
    pub fn with_skin(&self, tone: u8) -> &'static str {
        match tone {
            1..=5 => self.skins.get(tone as usize - 1).copied().unwrap_or(self.emoji),
            _ => self.emoji,
        }
    }
}

struct Table {
    emoji: Vec<Emoji>,
    /// By name, with skin tones as `wave_tone1`, to the emoji's text.
    by_name: HashMap<String, &'static str>,
    /// Every emoji's text (skin tones too), and its index in `emoji`.
    by_text: HashMap<&'static str, usize>,
    /// The most characters any emoji has.
    longest: usize,
}

const DATA: &str = include_str!("../data/emoji.tsv");

fn table() -> &'static Table {
    static TABLE: OnceLock<Table> = OnceLock::new();
    TABLE.get_or_init(|| {
        let mut emoji = Vec::new();
        let mut by_name = HashMap::new();
        let mut by_text = HashMap::new();
        for line in DATA.lines() {
            let mut fields = line.split('\t');
            let (Some(text), Some(category), Some(names), Some(words), Some(skins)) =
                (fields.next(), fields.next(), fields.next(), fields.next(), fields.next())
            else {
                continue;
            };
            let Some(category) = Category::parse(category) else { continue };
            let entry = Emoji {
                emoji: text,
                category,
                names: names.split(' ').collect(),
                words: words.split(' ').filter(|word| !word.is_empty()).collect(),
                skins: skins.split(' ').filter(|skin| !skin.is_empty()).collect(),
            };
            let ix = emoji.len();
            for name in &entry.names {
                by_name.entry(name.to_string()).or_insert(text);
                for (tone, skin) in entry.skins.iter().enumerate() {
                    by_name.entry(format!("{name}_tone{}", tone + 1)).or_insert(*skin);
                }
            }
            by_text.insert(text, ix);
            for skin in &entry.skins {
                by_text.entry(*skin).or_insert(ix);
            }
            // Found without the emoji variation selector too, like Discord
            // does, except the ones that are common in plain text.
            if !matches!(text.chars().next(), Some('©' | '®' | '™')) {
                for variant in [text].into_iter().chain(entry.skins.iter().copied()) {
                    let bare = variant.replace('\u{fe0f}', "");
                    if bare != variant {
                        by_text.entry(Box::leak(bare.into_boxed_str())).or_insert(ix);
                    }
                }
            }
            emoji.push(entry);
        }
        let longest = by_text.keys().map(|text| text.chars().count()).max().unwrap_or(1);
        Table { emoji, by_name, by_text, longest }
    })
}

/// Every emoji, in the picker's order.
pub fn all() -> &'static [Emoji] {
    &table().emoji
}

/// The emoji with Discord name `name` (without colons), like `joy` or
/// `wave_tone2`.
pub fn by_name(name: &str) -> Option<&'static str> {
    table().by_name.get(name).copied()
}

/// The picker's entry for an emoji's text, skin tones included.
pub fn entry(text: &str) -> Option<&'static Emoji> {
    let table = table();
    table.by_text.get(text).map(|&ix| &table.emoji[ix])
}

/// Emoji whose names or words match `query`, best first: names starting
/// with it, then names containing it, then words starting with it.
pub fn search(query: &str, limit: usize) -> Vec<&'static Emoji> {
    let query = query.trim().trim_matches(':').to_lowercase();
    if query.is_empty() {
        return Vec::new();
    }
    let mut ranked: Vec<(u8, usize, &'static Emoji)> = all()
        .iter()
        .enumerate()
        .filter_map(|(ix, emoji)| {
            let rank = if emoji.names.iter().any(|name| *name == query) {
                0
            } else if emoji.names.iter().any(|name| name.starts_with(&query)) {
                1
            } else if emoji.names.iter().any(|name| name.contains(&query)) {
                2
            } else if emoji.words.iter().any(|word| word.starts_with(&query)) {
                3
            } else {
                return None;
            };
            Some((rank, ix, emoji))
        })
        .collect();
    ranked.sort_by_key(|&(rank, ix, _)| (rank, ix));
    ranked.into_iter().take(limit).map(|(_, _, emoji)| emoji).collect()
}

/// Text split into plain runs and the Unicode emoji in it.
#[derive(Debug, PartialEq)]
pub enum Piece<'a> {
    Text(&'a str),
    Emoji(&'a str),
}

/// Finds the emoji in `text`, longest match first, so a family or a flag
/// isn't split into its parts.
pub fn split(text: &str) -> Vec<Piece<'_>> {
    let table = table();
    let mut out = Vec::new();
    let mut plain_start = 0;
    let mut chars = text.char_indices().peekable();
    while let Some((start, first)) = chars.next() {
        // Keycaps start with a digit, # or *; everything else isn't ASCII.
        if first.is_ascii() && !matches!(first, '0'..='9' | '#' | '*') {
            continue;
        }
        let ends: Vec<usize> = text[start..].char_indices().skip(1).map(|(ix, _)| start + ix).chain([text.len()]).take(table.longest).collect();
        let found = ends.iter().rev().find(|&&end| table.by_text.contains_key(&text[start..end])).copied();
        if let Some(end) = found {
            if plain_start < start {
                out.push(Piece::Text(&text[plain_start..start]));
            }
            out.push(Piece::Emoji(&text[start..end]));
            plain_start = end;
            while chars.peek().is_some_and(|&(ix, _)| ix < end) {
                chars.next();
            }
        }
    }
    if plain_start < text.len() {
        out.push(Piece::Text(&text[plain_start..]));
    }
    out
}

/// Turns `:name:` into emoji, like Discord does with what's typed:
/// `custom` is looked in first (a server emoji's name and how it's written),
/// then the Unicode names. Code is left alone.
pub fn replace_names(text: &str, custom: impl Fn(&str) -> Option<String>) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while !rest.is_empty() {
        // Code blocks and code spans go through untouched.
        if rest.starts_with('`') {
            let fence = if rest.starts_with("```") { "```" } else { "`" };
            match rest[fence.len()..].find(fence) {
                Some(end) => {
                    let end = fence.len() + end + fence.len();
                    out.push_str(&rest[..end]);
                    rest = &rest[end..];
                    continue;
                }
                None => {
                    out.push_str(rest);
                    break;
                }
            }
        }
        // A custom emoji already written out stays as it is.
        if rest.starts_with('<')
            && let Some(end) = rest.find('>')
            && rest[1..end].starts_with([':', 'a'])
            && rest[1..end].matches(':').count() == 2
        {
            out.push_str(&rest[..=end]);
            rest = &rest[end + 1..];
            continue;
        }
        if rest.starts_with(':')
            && let Some(end) = rest[1..].find(':')
        {
            let name = &rest[1..1 + end];
            let valid = !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '+');
            if valid && let Some(emoji) = custom(name).or_else(|| by_name(name).map(str::to_owned)) {
                out.push_str(&emoji);
                rest = &rest[end + 2..];
                continue;
            }
        }
        let next = rest.char_indices().nth(1).map_or(rest.len(), |(ix, _)| ix);
        out.push_str(&rest[..next]);
        rest = &rest[next..];
    }
    out
}

/// The `:name` being typed at the end of `before` (the text before the
/// cursor), for suggesting emoji: where its colon is and what follows it.
/// Like Discord, it needs two characters and has to start a word.
pub fn typed_name(before: &str) -> Option<(usize, &str)> {
    let colon = before.rfind(':')?;
    let query = &before[colon + 1..];
    let starts_word = before[..colon].chars().next_back().is_none_or(char::is_whitespace);
    let valid = query.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '+');
    (starts_word && valid && query.len() >= 2).then_some((colon, query))
}

/// The name of an emoji's Twemoji picture: its code points in hex joined by
/// `-`, without the emoji variation selector unless it's a joined sequence.
pub fn twemoji_name(text: &str) -> String {
    let joined = text.contains('\u{200d}');
    text.chars().filter(|&c| joined || c != '\u{fe0f}').map(|c| format!("{:x}", c as u32)).collect::<Vec<_>>().join("-")
}

#[cfg(test)]
mod tests {
    use super::{Category, Piece, by_name, entry, replace_names, search, split, twemoji_name, typed_name};

    #[test]
    fn replaces_names() {
        let custom = |name: &str| (name == "blob").then(|| "<:blob:1>".to_owned());
        assert_eq!(replace_names(":joy: :blob: :nope: 10:30 :wave_tone2:", custom), "😂 <:blob:1> :nope: 10:30 👋🏼");
        assert_eq!(replace_names("`:joy:` and ```\n:joy:\n``` :joy:", custom), "`:joy:` and ```\n:joy:\n``` 😂");
        assert_eq!(replace_names("<:blob:1> <a:joy:2>", custom), "<:blob:1> <a:joy:2>");
        assert_eq!(replace_names("::joy:: :+1:", custom), ":😂: 👍");
    }

    #[test]
    fn names_and_skins() {
        assert_eq!(by_name("joy"), Some("😂"));
        assert_eq!(by_name("thumbsup"), Some("👍"));
        assert_eq!(by_name("wave_tone3"), Some("👋🏽"));
        let wave = entry("👋🏿").unwrap();
        assert_eq!(wave.name(), "wave");
        assert_eq!(wave.with_skin(1), "👋🏻");
        assert_eq!(wave.category, Category::People);
        assert_eq!(search("sku", 3)[0].emoji, "💀");
    }

    #[test]
    fn finds_emoji_in_text() {
        assert_eq!(split("hi 👋🏽!"), vec![Piece::Text("hi "), Piece::Emoji("👋🏽"), Piece::Text("!")]);
        // A family is one emoji, a flag too.
        assert_eq!(split("👨‍👩‍👧🇹🇷"), vec![Piece::Emoji("👨‍👩‍👧"), Piece::Emoji("🇹🇷")]);
        // Text-style symbols stay text unless asked to be emoji.
        assert_eq!(split("© 1"), vec![Piece::Text("© 1")]);
        assert_eq!(split("©️1️⃣"), vec![Piece::Emoji("©️"), Piece::Emoji("1️⃣")]);
        assert_eq!(split("❤"), vec![Piece::Emoji("❤")]);
    }

    #[test]
    fn finds_typed_names() {
        assert_eq!(typed_name("hi :jo"), Some((3, "jo")));
        assert_eq!(typed_name(":thumbs_up"), Some((0, "thumbs_up")));
        assert_eq!(typed_name("hi :j"), None);
        assert_eq!(typed_name("hi :jo "), None);
        assert_eq!(typed_name("12:30"), None);
        assert_eq!(typed_name(":joy: :sm"), Some((6, "sm")));
    }

    #[test]
    fn twemoji_names() {
        assert_eq!(twemoji_name("😂"), "1f602");
        assert_eq!(twemoji_name("❤️"), "2764");
        assert_eq!(twemoji_name("👨‍👩‍👧"), "1f468-200d-1f469-200d-1f467");
    }
}
