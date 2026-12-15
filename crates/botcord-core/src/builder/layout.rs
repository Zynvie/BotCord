//! Messages laid out with Discord's newer components ("components v2"):
//! text, sections, galleries, separators and colored containers, with
//! rows of buttons and menus among them, in place of text and embeds.

use serde_json::{Value, json};

use super::{ButtonDraft, Row, Style, array, check_id, is_link, parse_emoji, text};

/// Everything in a laid-out message together, rows and their buttons too.
pub const MAX_COMPONENTS: usize = 40;
/// All the text in all of its text pieces together.
pub const MAX_TEXT: usize = 4000;
pub const MAX_SECTION_TEXTS: usize = 3;
pub const MAX_GALLERY: usize = 10;
const MAX_MEDIA_DESCRIPTION: usize = 1024;

/// One piece of a laid-out message.
#[derive(Debug, Clone, PartialEq)]
pub enum Part {
    /// Markdown.
    Text(String),
    /// Up to three texts with a picture or a button at their right.
    Section { texts: Vec<String>, accessory: Accessory },
    Gallery(Vec<Media>),
    /// Space between pieces, with a line across or not.
    Separator { divider: bool, large: bool },
    /// A box around pieces, with a colored bar on its left like an embed.
    Container { color: Option<u32>, spoiler: bool, parts: Vec<Part> },
    /// Buttons side by side, or one menu.
    Row(Row),
    /// Something the builder can't change, like an uploaded file, kept as
    /// it came so editing a message doesn't lose it.
    Kept(Value),
}

#[derive(Debug, Clone, PartialEq)]
pub enum Accessory {
    Thumbnail(Media),
    Button(ButtonDraft),
}

/// A picture or video by link.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Media {
    pub url: String,
    pub description: String,
    pub spoiler: bool,
}

/// What can be added, for the builder's buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Text,
    Section,
    Gallery,
    Separator,
    Container,
    Buttons,
    Select,
}

impl Kind {
    /// What a container can hold: everything but another container.
    pub const INSIDE: [Kind; 6] = [Kind::Text, Kind::Section, Kind::Gallery, Kind::Separator, Kind::Buttons, Kind::Select];
    pub const ALL: [Kind; 7] = [Kind::Text, Kind::Section, Kind::Gallery, Kind::Separator, Kind::Container, Kind::Buttons, Kind::Select];

    pub fn name(self) -> &'static str {
        match self {
            Kind::Text => "Text",
            Kind::Section => "Section",
            Kind::Gallery => "Media Gallery",
            Kind::Separator => "Separator",
            Kind::Container => "Container",
            Kind::Buttons => "Button Row",
            Kind::Select => "Select Menu",
        }
    }
}

impl Media {
    fn to_json(&self) -> Value {
        let mut out = json!({"media": {"url": self.url.trim()}});
        if !self.description.trim().is_empty() {
            out["description"] = json!(self.description);
        }
        if self.spoiler {
            out["spoiler"] = json!(true);
        }
        out
    }

    fn from_json(value: &Value) -> Self {
        Media {
            url: text(value.get("media").and_then(|media| media.get("url"))),
            description: text(value.get("description")),
            spoiler: value.get("spoiler").and_then(Value::as_bool).unwrap_or(false),
        }
    }
}

impl Part {
    /// A new piece of `kind`, filled in enough to show. `ids` makes custom
    /// IDs not used yet.
    pub fn new(kind: Kind, mut ids: impl FnMut(&str) -> String) -> Self {
        match kind {
            Kind::Text => Part::Text(String::new()),
            Kind::Section => Part::Section { texts: vec![String::new()], accessory: Accessory::Thumbnail(Media::default()) },
            Kind::Gallery => Part::Gallery(vec![Media::default()]),
            Kind::Separator => Part::Separator { divider: true, large: false },
            Kind::Container => Part::Container { color: Some(0x5865f2), spoiler: false, parts: vec![Part::Text(String::new())] },
            Kind::Buttons => Part::Row(Row::Buttons(vec![ButtonDraft { label: "Button".into(), target: ids("button"), ..ButtonDraft::default() }])),
            Kind::Select => Part::Row(Row::Select(super::SelectDraft::new(ids("menu")))),
        }
    }

    pub fn name(&self) -> &'static str {
        match self {
            Part::Text(_) => "Text",
            Part::Section { .. } => "Section",
            Part::Gallery(_) => "Media Gallery",
            Part::Separator { .. } => "Separator",
            Part::Container { .. } => "Container",
            Part::Row(Row::Select(_)) => "Select Menu",
            Part::Row(_) => "Button Row",
            Part::Kept(value) => match value.get("type").and_then(Value::as_u64) {
                Some(13) => "File",
                _ => "Kept as it is",
            },
        }
    }

    pub fn to_json(&self) -> Value {
        match self {
            Part::Text(content) => json!({"type": 10, "content": content}),
            Part::Section { texts, accessory } => {
                let accessory = match accessory {
                    Accessory::Thumbnail(media) => {
                        let mut out = media.to_json();
                        out["type"] = json!(11);
                        out
                    }
                    Accessory::Button(button) => button.to_json(),
                };
                json!({"type": 9, "components": texts.iter().map(|text| json!({"type": 10, "content": text})).collect::<Vec<_>>(), "accessory": accessory})
            }
            Part::Gallery(items) => json!({"type": 12, "items": items.iter().map(Media::to_json).collect::<Vec<_>>()}),
            Part::Separator { divider, large } => json!({"type": 14, "divider": divider, "spacing": if *large { 2 } else { 1 }}),
            Part::Container { color, spoiler, parts } => {
                let mut out = json!({"type": 17, "components": parts.iter().map(Part::to_json).collect::<Vec<_>>()});
                if let Some(color) = color {
                    out["accent_color"] = json!(color);
                }
                if *spoiler {
                    out["spoiler"] = json!(true);
                }
                out
            }
            Part::Row(row) => row.to_json(),
            Part::Kept(value) => value.clone(),
        }
    }

    /// Like [`Part::to_json`], filled in where the draft isn't done so it
    /// can still be drawn.
    pub(super) fn preview_json(&self) -> Option<Value> {
        let placeholder = |url: &str| if is_link(url) { url.trim().to_owned() } else { String::new() };
        Some(match self {
            Part::Text(content) if content.trim().is_empty() => return None,
            Part::Section { texts, accessory } => {
                let mut out = self.to_json();
                let texts: Vec<Value> = texts.iter().filter(|text| !text.trim().is_empty()).map(|text| json!({"type": 10, "content": text})).collect();
                if texts.is_empty() {
                    return None;
                }
                out["components"] = json!(texts);
                match accessory {
                    Accessory::Thumbnail(media) => out["accessory"]["media"]["url"] = json!(placeholder(&media.url)),
                    Accessory::Button(_) => out["accessory"] = Row::fill_in(out["accessory"].take(), 0),
                }
                out
            }
            Part::Gallery(items) => {
                let items: Vec<Value> = items.iter().filter(|item| is_link(&item.url)).map(Media::to_json).collect();
                if items.is_empty() {
                    return None;
                }
                json!({"type": 12, "items": items})
            }
            Part::Container { color, spoiler, parts } => {
                let parts: Vec<Value> = parts.iter().filter_map(Part::preview_json).collect();
                let mut out = json!({"type": 17, "components": parts});
                if let Some(color) = color {
                    out["accent_color"] = json!(color);
                }
                if *spoiler {
                    out["spoiler"] = json!(true);
                }
                out
            }
            Part::Row(row) => row.preview_json(),
            _ => self.to_json(),
        })
    }

    pub fn from_json(value: &Value) -> Self {
        let kind = value.get("type").and_then(Value::as_u64);
        match kind {
            Some(10) => Part::Text(text(value.get("content"))),
            Some(9) => {
                let texts: Vec<String> = array(value.get("components")).iter().map(|text_display| text(text_display.get("content"))).collect();
                let accessory = value.get("accessory").unwrap_or(&Value::Null);
                let accessory = match accessory.get("type").and_then(Value::as_u64) {
                    Some(11) => Some(Accessory::Thumbnail(Media::from_json(accessory))),
                    Some(2) => ButtonDraft::from_json(accessory).map(Accessory::Button),
                    _ => None,
                };
                match accessory {
                    Some(accessory) if !texts.is_empty() => Part::Section { texts, accessory },
                    _ => Part::Kept(value.clone()),
                }
            }
            Some(12) => Part::Gallery(array(value.get("items")).iter().map(Media::from_json).collect()),
            Some(14) => Part::Separator {
                divider: value.get("divider").and_then(Value::as_bool).unwrap_or(true),
                large: value.get("spacing").and_then(Value::as_u64) == Some(2),
            },
            Some(17) => Part::Container {
                color: value.get("accent_color").and_then(Value::as_u64).map(|color| color as u32 & 0xff_ffff),
                spoiler: value.get("spoiler").and_then(Value::as_bool).unwrap_or(false),
                parts: array(value.get("components")).iter().map(Part::from_json).collect(),
            },
            Some(1) => match Row::from_json(value) {
                Row::Kept(value) => Part::Kept(value),
                row => Part::Row(row),
            },
            _ => Part::Kept(value.clone()),
        }
    }

    /// How many components Discord counts for it, itself included.
    fn count(&self) -> usize {
        match self {
            Part::Section { texts, .. } => 2 + texts.len(),
            Part::Container { parts, .. } => 1 + parts.iter().map(Part::count).sum::<usize>(),
            Part::Row(Row::Buttons(buttons)) => 1 + buttons.len(),
            Part::Row(_) => 2,
            Part::Kept(value) => 1 + array(value.get("components")).len(),
            _ => 1,
        }
    }

    fn text_length(&self) -> usize {
        match self {
            Part::Text(content) => content.chars().count(),
            Part::Section { texts, .. } => texts.iter().map(|text| text.chars().count()).sum(),
            Part::Container { parts, .. } => parts.iter().map(Part::text_length).sum(),
            _ => 0,
        }
    }

    /// Changes one of its texts, by the name the builder gives the box.
    /// `item` is a section's text, a gallery's picture, or a row's button
    /// or option.
    pub fn set(&mut self, item: Option<usize>, key: &str, value: String) {
        match (self, item) {
            (Part::Text(content), _) => *content = value,
            (Part::Section { texts, .. }, Some(i)) if key == "text" => {
                if let Some(text) = texts.get_mut(i) {
                    *text = value;
                }
            }
            (Part::Section { accessory: Accessory::Thumbnail(media), .. }, None) => match key {
                "url" => media.url = value,
                "description" => media.description = value,
                _ => {}
            },
            (Part::Section { accessory: Accessory::Button(button), .. }, None) => button.set(key, value),
            (Part::Gallery(items), Some(i)) => {
                if let Some(media) = items.get_mut(i) {
                    match key {
                        "url" => media.url = value,
                        "description" => media.description = value,
                        _ => {}
                    }
                }
            }
            (Part::Container { color, .. }, None) if key == "color" => {
                *color = if value.trim().is_empty() { None } else { super::parse_color(&value).or(*color) };
            }
            (Part::Row(row), item) => row.set(item, key, value),
            _ => {}
        }
    }

    fn problems(&self, name: &str, out: &mut Vec<String>, ids: &mut Vec<String>) {
        match self {
            Part::Text(content) if content.trim().is_empty() => out.push(format!("{name} is empty. Write something or remove it.")),
            Part::Section { texts, accessory } => {
                if texts.iter().all(|text| text.trim().is_empty()) {
                    out.push(format!("{name} needs some text."));
                }
                if texts.len() > MAX_SECTION_TEXTS {
                    out.push(format!("{name} has more than {MAX_SECTION_TEXTS} texts."));
                }
                match accessory {
                    Accessory::Thumbnail(media) => media_problems(&format!("{name}'s thumbnail"), media, out),
                    Accessory::Button(button) => button_problems(&format!("{name}'s button"), button, out, ids),
                }
            }
            Part::Gallery(items) => {
                if items.is_empty() || items.len() > MAX_GALLERY {
                    out.push(format!("{name} needs between 1 and {MAX_GALLERY} pictures."));
                }
                for (ix, media) in items.iter().enumerate() {
                    media_problems(&format!("{name}, picture {}", ix + 1), media, out);
                }
            }
            Part::Container { parts, .. } => {
                if parts.is_empty() {
                    out.push(format!("{name} is empty. Add something to it or remove it."));
                }
                for (ix, part) in parts.iter().enumerate() {
                    if matches!(part, Part::Container { .. }) {
                        out.push(format!("{name} has a container in it, which Discord doesn't allow."));
                    }
                    part.problems(&format!("{name}, {} {}", part.name(), ix + 1), out, ids);
                }
            }
            Part::Row(row) => row.problems(name, out, ids),
            _ => {}
        }
    }
}

fn media_problems(name: &str, media: &Media, out: &mut Vec<String>) {
    let url = media.url.trim();
    if !is_link(url) && !url.starts_with("attachment://") {
        out.push(format!("{name} needs a link starting with https://."));
    }
    if media.description.chars().count() > MAX_MEDIA_DESCRIPTION {
        out.push(format!("{name}'s description is longer than {MAX_MEDIA_DESCRIPTION} characters."));
    }
}

pub(super) fn button_problems(name: &str, button: &ButtonDraft, out: &mut Vec<String>, ids: &mut Vec<String>) {
    if button.label.trim().is_empty() && button.emoji.trim().is_empty() {
        out.push(format!("{name} needs a label or an emoji."));
    }
    if button.label.chars().count() > super::MAX_LABEL {
        out.push(format!("{name}'s label is longer than {} characters.", super::MAX_LABEL));
    }
    if !button.emoji.trim().is_empty() && parse_emoji(&button.emoji).is_none() {
        out.push(format!("{name}'s emoji isn't one emoji or <:name:id>."));
    }
    let target = button.target.trim();
    if button.style == Style::Link {
        if !is_link(target) && !target.starts_with("discord://") {
            out.push(format!("{name} is a link, so it needs a URL starting with https://."));
        }
    } else {
        check_id(out, ids, name, target);
    }
}

/// Everything Discord would refuse in a laid-out message.
pub(super) fn problems(parts: &[Part]) -> Vec<String> {
    let mut out = Vec::new();
    let mut ids = Vec::new();
    if parts.is_empty() {
        out.push("The message is empty. Add some text or a container.".into());
    }
    for (ix, part) in parts.iter().enumerate() {
        part.problems(&format!("{} {}", part.name(), ix + 1), &mut out, &mut ids);
    }
    let count = components(parts);
    if count > MAX_COMPONENTS {
        out.push(format!("The message has {count} components; Discord allows {MAX_COMPONENTS}, buttons and texts included."));
    }
    let length = text_length(parts);
    if length > MAX_TEXT {
        out.push(format!("The texts have {length} characters in all; Discord allows {MAX_TEXT}."));
    }
    out
}

pub fn components(parts: &[Part]) -> usize {
    parts.iter().map(Part::count).sum()
}

pub fn text_length(parts: &[Part]) -> usize {
    parts.iter().map(Part::text_length).sum()
}

/// The custom IDs the parts use, so new ones differ.
pub(super) fn custom_ids(parts: &[Part]) -> Vec<String> {
    let mut out = Vec::new();
    for part in parts {
        match part {
            Part::Section { accessory: Accessory::Button(button), .. } => out.push(button.target.clone()),
            Part::Container { parts, .. } => out.extend(custom_ids(parts)),
            Part::Row(row) => out.extend(row.custom_ids()),
            _ => {}
        }
    }
    out
}
