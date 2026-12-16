//! Colors for code blocks, like Discord's: the language after the opening
//! ``` picks the grammar, and each piece gets a color by what it is.

use std::collections::HashMap;
use std::ops::Range;
use std::sync::{Arc, LazyLock, Mutex};

use syntect::easy::ScopeRangeIterator;
use syntect::parsing::{ParseState, Scope, ScopeStack, SyntaxSet};
use syntect::util::LinesWithEndings;

/// Longer code isn't colored: it would take too long to work out.
const MOST: usize = 20_000;
/// How many colored blocks are remembered.
const KEPT: usize = 256;

/// What a piece of code is, which decides its color.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Keyword,
    Text,
    Comment,
    Number,
    Function,
    Type,
    Tag,
    Attribute,
    Operator,
}

pub type Pieces = Arc<Vec<(Range<usize>, Kind)>>;

static SYNTAXES: LazyLock<SyntaxSet> = LazyLock::new(two_face::syntax::extra_newlines);
/// Blocks colored already, by language and code.
type Done = HashMap<(String, String), Option<Pieces>>;

static DONE: LazyLock<Mutex<Done>> = LazyLock::new(Default::default);

/// Loads the grammars in the background so the first code block isn't slow.
pub fn warm() {
    std::thread::spawn(|| LazyLock::force(&SYNTAXES));
}

/// The colored pieces of `code` in `language`, or None for a language
/// that isn't known. Uncolored text between pieces is left out.
pub fn highlight(language: &str, code: &str) -> Option<Pieces> {
    let language = language.trim();
    if language.is_empty() || code.len() > MOST {
        return None;
    }
    let key = (language.to_ascii_lowercase(), code.to_string());
    if let Some(done) = DONE.lock().unwrap().get(&key) {
        return done.clone();
    }
    let pieces = color(&key.0, code).map(Arc::new);
    let mut done = DONE.lock().unwrap();
    if done.len() >= KEPT {
        done.clear();
    }
    done.insert(key, pieces.clone());
    pieces
}

fn color(language: &str, code: &str) -> Option<Vec<(Range<usize>, Kind)>> {
    let syntaxes = &*SYNTAXES;
    let syntax = syntaxes
        .find_syntax_by_token(language)
        .or_else(|| syntaxes.find_syntax_by_token(alias(language)?))?;
    if syntax.name == "Plain Text" {
        return None;
    }
    let mut state = ParseState::new(syntax);
    let mut stack = ScopeStack::new();
    let mut pieces: Vec<(Range<usize>, Kind)> = Vec::new();
    let mut at = 0;
    for line in LinesWithEndings::from(code) {
        let ops = state.parse_line(line, syntaxes).ok()?;
        for (range, op) in ScopeRangeIterator::new(&ops, line) {
            stack.apply(op).ok()?;
            if range.is_empty() {
                continue;
            }
            let Some(kind) = kind(stack.as_slice()) else { continue };
            let range = at + range.start..at + range.end;
            match pieces.last_mut() {
                Some((last, last_kind)) if *last_kind == kind && last.end == range.start => last.end = range.end,
                _ => pieces.push((range, kind)),
            }
        }
        at += line.len();
    }
    Some(pieces)
}

/// Names people type that the grammars don't know by themselves.
fn alias(language: &str) -> Option<&'static str> {
    Some(match language {
        "js" | "jsx" | "javascript" | "node" => "js",
        "ts" | "typescript" | "tsx" => "ts",
        "py" | "python3" => "py",
        "sh" | "shell" | "zsh" | "console" => "bash",
        "c#" | "csharp" | "cs" => "cs",
        "c++" | "cpp" => "cpp",
        "golang" => "go",
        "rs" => "rust",
        "yml" => "yaml",
        "md" => "markdown",
        "ps" | "ps1" | "pwsh" => "powershell",
        "kt" => "kotlin",
        "rb" => "ruby",
        "patch" => "diff",
        "html" | "xml" | "svg" => "html",
        "jsonc" | "json5" => "json",
        _ => return None,
    })
}

/// The kind of the innermost scope that has a color.
fn kind(scopes: &[Scope]) -> Option<Kind> {
    scopes.iter().rev().find_map(|scope| {
        let name = scope.build_string();
        let is = |prefix: &str| name == prefix || name.starts_with(&format!("{prefix}."));
        Some(if is("comment") || is("punctuation.definition.comment") {
            Kind::Comment
        } else if is("string") || is("constant.character") || is("markup.inserted") {
            Kind::Text
        } else if is("constant.numeric") || is("constant.language") || is("constant.other") || is("variable.language") {
            Kind::Number
        } else if is("keyword.operator") {
            Kind::Operator
        } else if is("keyword") || is("storage") {
            Kind::Keyword
        } else if is("entity.name.function") || is("support.function") || is("variable.function") || is("meta.function-call.identifier") || is("markup.heading") {
            Kind::Function
        } else if is("entity.name.type") || is("entity.name.class") || is("entity.name.struct") || is("entity.name.enum") || is("entity.name.trait") || is("support.type") || is("support.class") || is("entity.other.inherited-class") {
            Kind::Type
        } else if is("entity.name.tag") || is("markup.deleted") || is("support.constant") {
            Kind::Tag
        } else if is("entity.other.attribute-name") || is("support.type.property-name") || is("meta.attribute") {
            Kind::Attribute
        } else {
            return None;
        })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(language: &str, code: &str) -> Vec<(String, Kind)> {
        highlight(language, code).unwrap().iter().map(|(range, kind)| (code[range.clone()].to_string(), *kind)).collect()
    }

    #[test]
    fn colors_known_languages() {
        let rust = kinds("rust", "fn main() { let x = \"hi\"; // note\n}");
        assert!(rust.contains(&("fn".into(), Kind::Keyword)), "{rust:?}");
        assert!(rust.contains(&("main".into(), Kind::Function)), "{rust:?}");
        assert!(rust.iter().any(|(text, kind)| text.contains("hi") && *kind == Kind::Text), "{rust:?}");
        assert!(rust.iter().any(|(text, kind)| text.contains("note") && *kind == Kind::Comment), "{rust:?}");
        let js = kinds("js", "const n = 42;");
        assert!(js.contains(&("42".into(), Kind::Number)), "{js:?}");
        assert!(!kinds("ts", "let a: number = 1").is_empty());
        assert!(!kinds("py", "def f(): pass").is_empty());
    }

    #[test]
    fn leaves_unknown_languages_plain() {
        assert!(highlight("notalanguage", "x = 1").is_none());
        assert!(highlight("", "x = 1").is_none());
    }
}
