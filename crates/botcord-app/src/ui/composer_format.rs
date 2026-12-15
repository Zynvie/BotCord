//! Draws the message box's markdown as it's typed, and shows user, role and
//! channel mentions by name, as Discord does. The box holds the names; each
//! mention's place is tracked, and [`Formatting::raw`] puts Discord's `<…>`
//! form back for sending.

use std::ops::Range;

use botcord_core::{
    composer::{self, Style},
    messages::Segment,
    session::Cache,
};
use gpui_kit::component::input::{EditorState, TextDecoration, TextDecorationCollection};
use gpui_kit::*;
use crate::zoom::px;
use twilight_model::id::{Id, marker::GuildMarker};

use crate::theme::Colors;

/// A mention shown by name. Its decoration follows edits, so it knows
/// where the name is.
struct Mention {
    place: TextDecorationCollection,
    raw: String,
    label: String,
}

pub struct Formatting {
    /// Markers, code and links: drawn over the emphasis below them.
    marks: TextDecorationCollection,
    emphasis: TextDecorationCollection,
    mentions: Vec<Mention>,
    /// Collections of mentions since removed, to use again.
    spare: Vec<TextDecorationCollection>,
}

impl Formatting {
    pub fn new(state: &Entity<EditorState>, cx: &mut App) -> Self {
        let (marks, emphasis) = state.update(cx, |state, cx| (state.create_decorations_collection(Vec::new(), cx), state.create_decorations_collection(Vec::new(), cx)));
        Self { marks, emphasis, mentions: Vec::new(), spare: Vec::new() }
    }

    /// Where each mention is now, with what it stands for.
    fn places(&self, cx: &App) -> Vec<(Range<usize>, String)> {
        self.mentions.iter().filter_map(|mention| Some((mention.place.get_ranges(cx).into_iter().next()?, mention.raw.clone()))).collect()
    }

    /// The text as Discord takes it, mentions in their `<…>` form.
    pub fn raw(&self, state: &Entity<EditorState>, cx: &App) -> String {
        composer::to_raw(&state.read(cx).value(), &self.places(cx))
    }

    /// Drops every mention, as when the box is emptied.
    pub fn forget(&mut self, cx: &mut App) {
        for mention in self.mentions.drain(..) {
            mention.place.clear(cx);
            self.spare.push(mention.place);
        }
    }

    /// Puts a mention in place of `range`, followed by a space.
    pub fn mention(&mut self, state: &Entity<EditorState>, range: Range<usize>, (raw, label): (String, String), c: &Colors, window: &mut Window, cx: &mut App) {
        let shown = format!("{label} ");
        state.update(cx, |state, cx| {
            state.set_selections(vec![(range.clone(), false)], cx);
            state.replace(shown, window, cx);
        });
        self.track(state, range.start..range.start + label.len(), raw, label, c, cx);
    }

    fn track(&mut self, state: &Entity<EditorState>, range: Range<usize>, raw: String, label: String, c: &Colors, cx: &mut App) {
        let decoration = vec![TextDecoration::new(range, highlight(Style::Mention, c))];
        let place = match self.spare.pop() {
            Some(place) => {
                place.set(decoration, cx);
                place
            }
            None => state.update(cx, |state, cx| state.create_decorations_collection(decoration, cx)),
        };
        self.mentions.push(Mention { place, raw, label });
    }

    /// Styles the text as it is now. Call after every change.
    pub fn refresh(&mut self, state: &Entity<EditorState>, cache: Option<&Cache>, guild: Option<Id<GuildMarker>>, c: &Colors, window: &mut Window, cx: &mut App) {
        let text = state.read(cx).value();

        // A mention edited into is gone as a whole, as in Discord.
        let mut leftovers = Vec::new();
        let mut kept = Vec::new();
        for mention in std::mem::take(&mut self.mentions) {
            let place = mention.place.get_ranges(cx).into_iter().next().filter(|range| !range.is_empty());
            match place {
                Some(range) if text.get(range.clone()) == Some(mention.label.as_str()) => kept.push(mention),
                other => {
                    leftovers.extend(other);
                    mention.place.clear(cx);
                    self.spare.push(mention.place);
                }
            }
        }
        self.mentions = kept;
        if !leftovers.is_empty() {
            leftovers.sort_by_key(|range| std::cmp::Reverse(range.start));
            state.update(cx, |state, cx| {
                for range in leftovers {
                    state.set_selections(vec![(range, false)], cx);
                    state.replace("", window, cx);
                }
            });
            // The change comes back here.
            return;
        }

        // `<@id>`, `<@&id>` and `<#id>` typed or pasted in turn into names,
        // once the cursor is past them.
        let places = self.places(cx);
        let cursor = state.read(cx).selected_range();
        let inside = |range: &Range<usize>| places.iter().any(|(place, _)| place.start < range.end && range.start < place.end);
        let found: Vec<(Range<usize>, String, String)> = composer::tokens(&text)
            .into_iter()
            .filter(|token| !inside(&token.range) && !(token.range.start < cursor.end && cursor.start < token.range.end && cursor.start > token.range.start))
            .filter_map(|token| Some((token.range.clone(), text[token.range].to_owned(), label(&token.segment, cache, guild)?)))
            .collect();
        if !found.is_empty() {
            for (range, raw, label) in found.into_iter().rev() {
                state.update(cx, |state, cx| {
                    state.set_selections(vec![(range.clone(), false)], cx);
                    state.replace(label.clone(), window, cx);
                });
                self.track(state, range.start..range.start + label.len(), raw, label, c, cx);
            }
            return;
        }

        let (mut marks, mut emphasis) = (Vec::new(), Vec::new());
        let skip: Vec<Range<usize>> = places.into_iter().map(|(range, _)| range).collect();
        for span in composer::styles_around(&text, &skip) {
            let style = highlight(span.style, c);
            match span.style {
                Style::Marker | Style::Code | Style::CodeBlock | Style::Mention | Style::Link => marks.push(TextDecoration::new(span.range, style)),
                _ => emphasis.push(TextDecoration::new(span.range, style)),
            }
        }
        self.marks.set(marks, cx);
        self.emphasis.set(emphasis, cx);
    }
}

/// The name a mention shows in the box, for those Discord shows by name.
pub fn label(segment: &Segment, cache: Option<&Cache>, guild: Option<Id<GuildMarker>>) -> Option<String> {
    Some(match segment {
        Segment::User(user) => {
            let nick = guild.zip(cache).and_then(|(guild, cache)| cache.member(guild, *user)?.nick().map(str::to_owned));
            let name = nick.or_else(|| cache?.user(*user).map(|user| user.global_name.clone().unwrap_or_else(|| user.name.clone())));
            format!("@{}", name.unwrap_or_else(|| "unknown-user".into()))
        }
        Segment::Role(role) => format!("@{}", cache.and_then(|cache| cache.role(*role).map(|role| role.name.clone())).unwrap_or_else(|| "deleted-role".into())),
        Segment::Channel(channel) => format!("#{}", cache.and_then(|cache| cache.channel(*channel)?.name.clone()).unwrap_or_else(|| "unknown".into())),
        _ => return None,
    })
}

fn highlight(style: Style, c: &Colors) -> HighlightStyle {
    let line = || Some(UnderlineStyle { thickness: px(1.), ..Default::default() });
    match style {
        Style::Marker => HighlightStyle { color: Some(c.text_muted.opacity(0.7)), ..Default::default() },
        Style::Bold | Style::Heading => HighlightStyle { font_weight: Some(FontWeight::BOLD), ..Default::default() },
        Style::Italic => HighlightStyle { font_style: Some(FontStyle::Italic), ..Default::default() },
        Style::Underline => HighlightStyle { underline: line(), ..Default::default() },
        Style::Strike => HighlightStyle { strikethrough: Some(StrikethroughStyle { thickness: px(1.), ..Default::default() }), ..Default::default() },
        Style::Spoiler => HighlightStyle { background_color: Some(c.base.opacity(0.9)), ..Default::default() },
        Style::Code | Style::CodeBlock => HighlightStyle { background_color: Some(c.base), ..Default::default() },
        Style::Subtext => HighlightStyle { color: Some(c.text_muted), ..Default::default() },
        Style::Link => HighlightStyle { color: Some(c.link), ..Default::default() },
        Style::Mention => HighlightStyle { color: Some(Hsla { l: (c.accent.l + 0.25).min(1.), ..c.accent }), background_color: Some(c.accent.opacity(0.3)), ..Default::default() },
    }
}
