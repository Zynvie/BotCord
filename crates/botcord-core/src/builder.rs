//! The message builder: a message with embeds, buttons and menus put
//! together by hand, as the JSON Discord takes, and read back from that
//! JSON for importing and for editing the bot's own messages.

use std::sync::Arc;

use serde_json::{Map, Value, json};
use twilight_model::{
    channel::{Message, message::{Component, Embed as DiscordEmbed}},
    id::{Id, marker::{ChannelMarker, MessageMarker}},
};

use crate::components::{self, Block};

mod layout;

pub use layout::{Accessory, Kind, MAX_COMPONENTS, MAX_GALLERY, MAX_SECTION_TEXTS, MAX_TEXT, Media, Part, components as layout_components, text_length as layout_text_length};
use crate::embeds::{self, Embed};
use crate::server_settings::send_json;
use crate::session::{Api, ApiFuture, RawMethod};

pub const MAX_CONTENT: usize = 2000;
pub const MAX_EMBEDS: usize = 10;
pub const MAX_FIELDS: usize = 25;
pub const MAX_ROWS: usize = 5;
pub const MAX_BUTTONS: usize = 5;
pub const MAX_OPTIONS: usize = 25;
/// All the text in all of a message's embeds together.
pub const MAX_EMBED_TOTAL: usize = 6000;
const MAX_TITLE: usize = 256;
const MAX_DESCRIPTION: usize = 4096;
const MAX_FIELD_NAME: usize = 256;
const MAX_FIELD_VALUE: usize = 1024;
const MAX_FOOTER: usize = 2048;
const MAX_AUTHOR: usize = 256;
const MAX_LABEL: usize = 80;
const MAX_CUSTOM_ID: usize = 100;
const MAX_PLACEHOLDER: usize = 150;
const MAX_OPTION_TEXT: usize = 100;
/// Discord's flag for messages laid out with the newer components.
const LAYOUT_FLAG: u64 = 1 << 15;

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Draft {
    pub content: String,
    pub embeds: Vec<EmbedDraft>,
    pub rows: Vec<Row>,
    /// Laid out with the newer components instead of text, embeds and
    /// rows, which are then not sent.
    pub layout: Option<Vec<Part>>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct EmbedDraft {
    pub author: String,
    pub author_url: String,
    pub author_icon: String,
    pub title: String,
    pub url: String,
    pub description: String,
    pub color: Option<u32>,
    pub fields: Vec<Field>,
    pub image: String,
    pub thumbnail: String,
    pub footer: String,
    pub footer_icon: String,
    /// As Discord writes it, e.g. 2026-12-15T16:20:00Z.
    pub timestamp: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Field {
    pub name: String,
    pub value: String,
    pub inline: bool,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Row {
    Buttons(Vec<ButtonDraft>),
    Select(SelectDraft),
    /// A row the builder can't change (a user or role menu, say), kept as
    /// it came so editing a message doesn't lose it.
    Kept(Value),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Style {
    #[default]
    Primary,
    Secondary,
    Success,
    Danger,
    Link,
}

impl Style {
    pub const ALL: [Style; 5] = [Style::Primary, Style::Secondary, Style::Success, Style::Danger, Style::Link];

    pub fn name(self) -> &'static str {
        match self {
            Style::Primary => "Primary",
            Style::Secondary => "Secondary",
            Style::Success => "Success",
            Style::Danger => "Danger",
            Style::Link => "Link",
        }
    }

    fn number(self) -> u64 {
        match self {
            Style::Primary => 1,
            Style::Secondary => 2,
            Style::Success => 3,
            Style::Danger => 4,
            Style::Link => 5,
        }
    }

    fn from_number(number: u64) -> Option<Self> {
        Self::ALL.into_iter().find(|style| style.number() == number)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ButtonDraft {
    pub style: Style,
    pub label: String,
    /// A Unicode emoji, or a custom one written as `<:name:id>`.
    pub emoji: String,
    /// The custom ID the bot gets when it's clicked, or a link button's URL.
    pub target: String,
    pub disabled: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct SelectDraft {
    pub custom_id: String,
    pub placeholder: String,
    pub options: Vec<OptionDraft>,
    pub min: u8,
    pub max: u8,
    pub disabled: bool,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct OptionDraft {
    pub label: String,
    pub value: String,
    pub description: String,
    pub emoji: String,
}

impl Draft {
    /// What a new builder starts with: one empty embed.
    pub fn starter() -> Self {
        Self { embeds: vec![EmbedDraft { color: Some(0x5865f2), ..EmbedDraft::default() }], ..Self::default() }
    }

    /// The body Discord takes for sending or editing it. Every part is
    /// there, empty or not, so an edit also takes away what was removed.
    pub fn to_json(&self) -> Value {
        if let Some(parts) = &self.layout {
            return json!({"flags": LAYOUT_FLAG, "components": parts.iter().map(Part::to_json).collect::<Vec<_>>()});
        }
        json!({
            "content": self.content,
            "embeds": self.embeds.iter().map(EmbedDraft::to_json).collect::<Vec<_>>(),
            "components": self.rows.iter().map(Row::to_json).collect::<Vec<_>>(),
        })
    }

    /// Reads a message as Discord writes it, a message from a webhook
    /// tool (`{"messages": [{"data": …}]}`), or one bare embed.
    pub fn from_json(value: &Value) -> Result<Self, String> {
        let value = value.get("messages").and_then(|messages| messages.get(0)).and_then(|first| first.get("data")).unwrap_or(value);
        let Some(object) = value.as_object() else {
            return Err("That isn't a message: expected a JSON object.".into());
        };
        let components = array(object.get("components"));
        let flagged = object.get("flags").and_then(Value::as_u64).is_some_and(|flags| flags & LAYOUT_FLAG != 0);
        if flagged || components.iter().any(|component| component.get("type").and_then(Value::as_u64) != Some(1)) {
            return Ok(Draft { layout: Some(components.iter().map(Part::from_json).collect()), ..Draft::default() });
        }
        let bare_embed = ["title", "description", "fields", "author", "footer", "image"].iter().any(|key| object.contains_key(*key))
            && !object.contains_key("embeds");
        let embeds = if bare_embed { vec![value.clone()] } else { array(object.get("embeds")) };
        let mut draft = Draft {
            content: text(object.get("content")),
            embeds: embeds.iter().filter(|embed| embed.get("type").and_then(Value::as_str).is_none_or(|kind| kind == "rich")).map(EmbedDraft::from_json).collect(),
            ..Draft::default()
        };
        draft.rows = components.iter().map(Row::from_json).collect();
        Ok(draft)
    }

    /// The same message laid out with the newer components: the text on
    /// top, each embed as a container, then the rows.
    pub fn to_layout(&self) -> Vec<Part> {
        let mut parts = Vec::new();
        if !self.content.trim().is_empty() {
            parts.push(Part::Text(self.content.clone()));
        }
        for embed in self.embeds.iter().filter(|embed| !embed.is_empty()) {
            let mut inside = Vec::new();
            let mut lines = Vec::new();
            if !embed.author.trim().is_empty() {
                lines.push(format!("-# {}", embed.author.trim()));
            }
            match (embed.title.trim(), embed.url.trim()) {
                ("", _) => {}
                (title, "") => lines.push(format!("## {title}")),
                (title, url) => lines.push(format!("## [{title}]({url})")),
            }
            if !embed.description.trim().is_empty() {
                lines.push(embed.description.clone());
            }
            for field in &embed.fields {
                lines.push(format!("**{}**\n{}", field.name, field.value));
            }
            let text = lines.join("\n");
            if !text.is_empty() {
                inside.push(match embed.thumbnail.trim() {
                    "" => Part::Text(text),
                    url => Part::Section { texts: vec![text], accessory: Accessory::Thumbnail(Media { url: url.to_owned(), ..Media::default() }) },
                });
            }
            if !embed.image.trim().is_empty() {
                inside.push(Part::Gallery(vec![Media { url: embed.image.trim().to_owned(), ..Media::default() }]));
            }
            if !embed.footer.trim().is_empty() {
                inside.push(Part::Separator { divider: true, large: false });
                inside.push(Part::Text(format!("-# {}", embed.footer.trim())));
            }
            parts.push(Part::Container { color: embed.color, spoiler: false, parts: inside });
        }
        parts.extend(self.rows.iter().map(|row| match row {
            Row::Kept(value) => Part::Kept(value.clone()),
            row => Part::Row(row.clone()),
        }));
        parts
    }

    /// A message the bot sent, for "Edit with Builder".
    pub fn from_message(message: &Message) -> Result<Self, String> {
        let value = serde_json::to_value(message).map_err(|error| error.to_string())?;
        Self::from_json(&value)
    }

    /// Everything Discord would refuse, in words, first problem first.
    pub fn problems(&self) -> Vec<String> {
        if let Some(parts) = &self.layout {
            return layout::problems(parts);
        }
        let mut out = Vec::new();
        let mut too_long = |what: &str, text: &str, max: usize| {
            let length = text.chars().count();
            if length > max {
                out.push(format!("{what} is {length} characters long; Discord allows {max}."));
            }
        };
        too_long("The message text", &self.content, MAX_CONTENT);
        for (ix, embed) in self.embeds.iter().enumerate() {
            let name = format!("Embed {}", ix + 1);
            too_long(&format!("{name}'s title"), &embed.title, MAX_TITLE);
            too_long(&format!("{name}'s description"), &embed.description, MAX_DESCRIPTION);
            too_long(&format!("{name}'s author"), &embed.author, MAX_AUTHOR);
            too_long(&format!("{name}'s footer"), &embed.footer, MAX_FOOTER);
            for (n, field) in embed.fields.iter().enumerate() {
                too_long(&format!("{name}'s field {} name", n + 1), &field.name, MAX_FIELD_NAME);
                too_long(&format!("{name}'s field {} value", n + 1), &field.value, MAX_FIELD_VALUE);
            }
        }
        for (ix, embed) in self.embeds.iter().enumerate() {
            let name = format!("Embed {}", ix + 1);
            if embed.is_empty() {
                out.push(format!("{name} is empty. Give it some text or a picture, or remove it."));
            }
            if embed.fields.len() > MAX_FIELDS {
                out.push(format!("{name} has more than {MAX_FIELDS} fields."));
            }
            if embed.fields.iter().any(|field| field.name.trim().is_empty() || field.value.trim().is_empty()) {
                out.push(format!("Every field in {name} needs a name and a value."));
            }
            for (what, url) in [("title link", &embed.url), ("author link", &embed.author_url)] {
                if !url.is_empty() && !is_link(url) {
                    out.push(format!("{name}'s {what} has to start with https:// or http://."));
                }
            }
            for (what, url) in [("image", &embed.image), ("thumbnail", &embed.thumbnail), ("author icon", &embed.author_icon), ("footer icon", &embed.footer_icon)] {
                if !url.is_empty() && !is_link(url) && !url.starts_with("attachment://") {
                    out.push(format!("{name}'s {what} has to be a link starting with https://."));
                }
            }
            if !embed.author_icon.is_empty() && embed.author.trim().is_empty() {
                out.push(format!("{name} has an author icon but no author name."));
            }
            if !embed.footer_icon.is_empty() && embed.footer.trim().is_empty() {
                out.push(format!("{name} has a footer icon but no footer text."));
            }
        }
        if self.embeds.len() > MAX_EMBEDS {
            out.push(format!("A message can have at most {MAX_EMBEDS} embeds."));
        }
        let total = self.embed_characters();
        if total > MAX_EMBED_TOTAL {
            out.push(format!("The embeds have {total} characters in all; Discord allows {MAX_EMBED_TOTAL}."));
        }
        if self.rows.len() > MAX_ROWS {
            out.push(format!("A message can have at most {MAX_ROWS} rows of buttons and menus."));
        }
        let mut ids = Vec::new();
        for (ix, row) in self.rows.iter().enumerate() {
            row.problems(&format!("Row {}", ix + 1), &mut out, &mut ids);
        }
        if self.content.trim().is_empty() && self.embeds.is_empty() && self.rows.is_empty() {
            out.push("The message is empty. Write something or add an embed.".into());
        }
        out
    }

    /// All the text in the embeds, the way Discord counts it for its limit.
    pub fn embed_characters(&self) -> usize {
        self.embeds
            .iter()
            .map(|embed| {
                [&embed.title, &embed.description, &embed.author, &embed.footer].iter().map(|text| text.chars().count()).sum::<usize>()
                    + embed.fields.iter().map(|field| field.name.chars().count() + field.value.chars().count()).sum::<usize>()
            })
            .sum()
    }

    /// The embeds and rows as a message shows them, through the same paths
    /// messages from Discord take.
    pub fn preview(&self) -> (Vec<Embed>, Vec<Block>) {
        if let Some(parts) = &self.layout {
            let parts: Vec<Component> = parts.iter().filter_map(Part::preview_json).filter_map(|part| serde_json::from_value(part).ok()).collect();
            return (Vec::new(), components::blocks(&parts));
        }
        let embeds: Vec<DiscordEmbed> = self
            .embeds
            .iter()
            .filter(|embed| !embed.is_empty())
            .filter_map(|embed| {
                let mut value = embed.to_json();
                value["type"] = json!("rich");
                // Twilight only reads times written out in full.
                match embed.timestamp.as_deref().and_then(|time| time.parse::<jiff::Timestamp>().ok()) {
                    Some(time) => value["timestamp"] = json!(time.strftime("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string()),
                    None => drop(value.as_object_mut().map(|object| object.remove("timestamp"))),
                }
                serde_json::from_value(value).ok()
            })
            .collect();
        let rows: Vec<Component> = self.rows.iter().filter_map(|row| serde_json::from_value(row.preview_json()).ok()).collect();
        (embeds::embeds(&embeds), components::blocks(&rows))
    }
}

impl EmbedDraft {
    pub fn is_empty(&self) -> bool {
        [&self.title, &self.description, &self.author, &self.footer, &self.image, &self.thumbnail].iter().all(|text| text.trim().is_empty())
            && self.fields.is_empty()
    }

    fn to_json(&self) -> Value {
        let mut out = Map::new();
        let mut put = |key: &str, value: Value| {
            out.insert(key.into(), value);
        };
        if !self.title.trim().is_empty() {
            put("title", json!(self.title));
        }
        if !self.url.trim().is_empty() {
            put("url", json!(self.url.trim()));
        }
        if !self.description.trim().is_empty() {
            put("description", json!(self.description));
        }
        if let Some(color) = self.color {
            put("color", json!(color));
        }
        if !self.author.trim().is_empty() {
            let mut author = json!({"name": self.author});
            if !self.author_url.trim().is_empty() {
                author["url"] = json!(self.author_url.trim());
            }
            if !self.author_icon.trim().is_empty() {
                author["icon_url"] = json!(self.author_icon.trim());
            }
            put("author", author);
        }
        if !self.fields.is_empty() {
            put("fields", self.fields.iter().map(|field| json!({"name": field.name, "value": field.value, "inline": field.inline})).collect());
        }
        if !self.image.trim().is_empty() {
            put("image", json!({"url": self.image.trim()}));
        }
        if !self.thumbnail.trim().is_empty() {
            put("thumbnail", json!({"url": self.thumbnail.trim()}));
        }
        if !self.footer.trim().is_empty() {
            let mut footer = json!({"text": self.footer});
            if !self.footer_icon.trim().is_empty() {
                footer["icon_url"] = json!(self.footer_icon.trim());
            }
            put("footer", footer);
        }
        if let Some(timestamp) = &self.timestamp {
            put("timestamp", json!(timestamp));
        }
        Value::Object(out)
    }

    fn from_json(value: &Value) -> Self {
        let at = |path: &[&str]| {
            let mut value = value;
            for key in path {
                value = value.get(key).unwrap_or(&Value::Null);
            }
            text(Some(value))
        };
        EmbedDraft {
            author: at(&["author", "name"]),
            author_url: at(&["author", "url"]),
            author_icon: at(&["author", "icon_url"]),
            title: at(&["title"]),
            url: at(&["url"]),
            description: at(&["description"]),
            color: value.get("color").and_then(Value::as_u64).map(|color| color as u32 & 0xff_ffff),
            fields: array(value.get("fields"))
                .iter()
                .map(|field| Field {
                    name: text(field.get("name")),
                    value: text(field.get("value")),
                    inline: field.get("inline").and_then(Value::as_bool).unwrap_or(false),
                })
                .collect(),
            image: at(&["image", "url"]),
            thumbnail: at(&["thumbnail", "url"]),
            footer: at(&["footer", "text"]),
            footer_icon: at(&["footer", "icon_url"]),
            timestamp: value.get("timestamp").and_then(Value::as_str).map(str::to_owned),
        }
    }
}

impl Row {
    fn to_json(&self) -> Value {
        match self {
            Row::Buttons(buttons) => json!({"type": 1, "components": buttons.iter().map(ButtonDraft::to_json).collect::<Vec<_>>()}),
            Row::Select(select) => json!({"type": 1, "components": [select.to_json()]}),
            Row::Kept(value) => value.clone(),
        }
    }

    /// Like [`Row::to_json`], but filled in where the draft isn't done yet
    /// so it can still be drawn.
    fn preview_json(&self) -> Value {
        let mut value = self.to_json();
        if let Some(items) = value.get_mut("components").and_then(Value::as_array_mut) {
            for (ix, item) in items.iter_mut().enumerate() {
                *item = Row::fill_in(item.take(), ix);
            }
        }
        value
    }

    /// A button or menu with an empty custom ID or link given one.
    fn fill_in(mut item: Value, ix: usize) -> Value {
        if item.get("custom_id").is_some_and(|id| id.as_str().is_none_or(str::is_empty)) {
            item["custom_id"] = json!(format!("preview-{ix}"));
        }
        if item.get("url").is_some_and(|url| url.as_str().is_none_or(|url| !is_link(url))) {
            item["url"] = json!("https://discord.com");
        }
        item
    }

    /// Changes the text in one of its boxes: the menu's own with no
    /// `item`, else a button's or an option's.
    pub fn set(&mut self, item: Option<usize>, key: &str, value: String) {
        match (self, item) {
            (Row::Select(select), None) => match key {
                "custom_id" => select.custom_id = value,
                "placeholder" => select.placeholder = value,
                "min" => select.min = value.trim().parse().unwrap_or(select.min),
                "max" => select.max = value.trim().parse().unwrap_or(select.max),
                _ => {}
            },
            (Row::Select(select), Some(i)) => {
                if let Some(option) = select.options.get_mut(i) {
                    match key {
                        "label" => option.label = value,
                        "value" => option.value = value,
                        "description" => option.description = value,
                        "emoji" => option.emoji = value,
                        _ => {}
                    }
                }
            }
            (Row::Buttons(buttons), Some(i)) => {
                if let Some(button) = buttons.get_mut(i) {
                    button.set(key, value);
                }
            }
            _ => {}
        }
    }

    fn custom_ids(&self) -> Vec<String> {
        match self {
            Row::Buttons(buttons) => buttons.iter().map(|button| button.target.clone()).collect(),
            Row::Select(select) => vec![select.custom_id.clone()],
            Row::Kept(_) => Vec::new(),
        }
    }

    fn problems(&self, name: &str, out: &mut Vec<String>, ids: &mut Vec<String>) {
        match self {
            Row::Buttons(buttons) => {
                if buttons.is_empty() {
                    out.push(format!("{name} has no buttons. Add one or remove the row."));
                }
                if buttons.len() > MAX_BUTTONS {
                    out.push(format!("{name} has more than {MAX_BUTTONS} buttons."));
                }
                for (n, button) in buttons.iter().enumerate() {
                    layout::button_problems(&format!("{name}, button {}", n + 1), button, out, ids);
                }
            }
            Row::Select(select) => {
                check_id(out, ids, &format!("{name}'s menu"), select.custom_id.trim());
                if select.placeholder.chars().count() > MAX_PLACEHOLDER {
                    out.push(format!("{name}'s placeholder is longer than {MAX_PLACEHOLDER} characters."));
                }
                if select.options.is_empty() {
                    out.push(format!("{name}'s menu needs at least one option."));
                }
                if select.options.len() > MAX_OPTIONS {
                    out.push(format!("{name}'s menu has more than {MAX_OPTIONS} options."));
                }
                let mut values = Vec::new();
                for (n, option) in select.options.iter().enumerate() {
                    let what = format!("{name}, option {}", n + 1);
                    if option.label.trim().is_empty() || option.value.trim().is_empty() {
                        out.push(format!("{what} needs a label and a value."));
                    }
                    if [&option.label, &option.value, &option.description].iter().any(|text| text.chars().count() > MAX_OPTION_TEXT) {
                        out.push(format!("{what} has text longer than {MAX_OPTION_TEXT} characters."));
                    }
                    if !option.emoji.trim().is_empty() && parse_emoji(&option.emoji).is_none() {
                        out.push(format!("{what}'s emoji isn't one emoji or <:name:id>."));
                    }
                    if values.contains(&option.value.trim()) {
                        out.push(format!("{what} has the same value as another option."));
                    }
                    values.push(option.value.trim());
                }
                let count = select.options.len().max(1) as u8;
                if select.min > select.max || select.max == 0 || select.max > count {
                    out.push(format!("{name}'s menu: the most picks has to be between 1 and {count}, and not fewer than the least."));
                }
            }
            Row::Kept(_) => {}
        }
    }

    fn from_json(value: &Value) -> Self {
        let items = array(value.get("components"));
        let kind = |item: &Value| item.get("type").and_then(Value::as_u64);
        if !items.is_empty() && items.iter().all(|item| kind(item) == Some(2)) {
            let buttons: Option<Vec<_>> = items.iter().map(ButtonDraft::from_json).collect();
            if let Some(buttons) = buttons {
                return Row::Buttons(buttons);
            }
        }
        if let [item] = items.as_slice()
            && kind(item) == Some(3)
        {
            return Row::Select(SelectDraft::from_json(item));
        }
        Row::Kept(value.clone())
    }

    /// What a row the builder keeps as is has in it, for its card.
    pub fn kept_summary(value: &Value) -> String {
        let names: Vec<&str> = array(value.get("components"))
            .iter()
            .map(|item| match item.get("type").and_then(Value::as_u64) {
                Some(2) => "a shop button",
                Some(5) => "a user menu",
                Some(6) => "a role menu",
                Some(7) => "a user and role menu",
                Some(8) => "a channel menu",
                _ => "something new",
            })
            .collect();
        if names.is_empty() { "An empty row".into() } else { format!("Has {}", names.join(", ")) }
    }
}

impl ButtonDraft {
    pub fn set(&mut self, key: &str, value: String) {
        match key {
            "label" => self.label = value,
            "emoji" => self.emoji = value,
            "target" => self.target = value,
            _ => {}
        }
    }

    fn to_json(&self) -> Value {
        let mut out = json!({"type": 2, "style": self.style.number()});
        if !self.label.trim().is_empty() {
            out["label"] = json!(self.label);
        }
        if let Some(emoji) = parse_emoji(&self.emoji) {
            out["emoji"] = emoji;
        }
        let key = if self.style == Style::Link { "url" } else { "custom_id" };
        out[key] = json!(self.target.trim());
        if self.disabled {
            out["disabled"] = json!(true);
        }
        out
    }

    /// `None` for buttons the builder can't make, like shop buttons.
    fn from_json(value: &Value) -> Option<Self> {
        let style = Style::from_number(value.get("style").and_then(Value::as_u64)?)?;
        let target = if style == Style::Link { text(value.get("url")) } else { text(value.get("custom_id")) };
        Some(ButtonDraft {
            style,
            label: text(value.get("label")),
            emoji: value.get("emoji").map(write_emoji).unwrap_or_default(),
            target,
            disabled: value.get("disabled").and_then(Value::as_bool).unwrap_or(false),
        })
    }
}

impl SelectDraft {
    pub fn new(custom_id: String) -> Self {
        SelectDraft { custom_id, min: 1, max: 1, options: vec![OptionDraft { label: "Option 1".into(), value: "option-1".into(), ..OptionDraft::default() }], ..Self::default() }
    }

    fn to_json(&self) -> Value {
        let options: Vec<Value> = self
            .options
            .iter()
            .map(|option| {
                let mut out = json!({"label": option.label, "value": option.value.trim()});
                if !option.description.trim().is_empty() {
                    out["description"] = json!(option.description);
                }
                if let Some(emoji) = parse_emoji(&option.emoji) {
                    out["emoji"] = emoji;
                }
                out
            })
            .collect();
        let mut out = json!({"type": 3, "custom_id": self.custom_id.trim(), "options": options, "min_values": self.min, "max_values": self.max});
        if !self.placeholder.trim().is_empty() {
            out["placeholder"] = json!(self.placeholder);
        }
        if self.disabled {
            out["disabled"] = json!(true);
        }
        out
    }

    fn from_json(value: &Value) -> Self {
        let number = |key: &str, default: u8| value.get(key).and_then(Value::as_u64).map_or(default, |n| n.min(25) as u8);
        SelectDraft {
            custom_id: text(value.get("custom_id")),
            placeholder: text(value.get("placeholder")),
            options: array(value.get("options"))
                .iter()
                .map(|option| OptionDraft {
                    label: text(option.get("label")),
                    value: text(option.get("value")),
                    description: text(option.get("description")),
                    emoji: option.get("emoji").map(write_emoji).unwrap_or_default(),
                })
                .collect(),
            min: number("min_values", 1),
            max: number("max_values", 1),
            disabled: value.get("disabled").and_then(Value::as_bool).unwrap_or(false),
        }
    }
}

/// Sends it to `channel`.
pub fn send(api: &Arc<dyn Api>, channel: Id<ChannelMarker>, draft: &Draft) -> ApiFuture<Message> {
    send_json(api, RawMethod::Post, format!("channels/{channel}/messages"), Some(draft.to_json()), None)
}

/// Puts it in place of one of the bot's messages. A message laid out
/// for the first time loses its old text and embeds, which can't stay.
pub fn edit(api: &Arc<dyn Api>, channel: Id<ChannelMarker>, message: Id<MessageMarker>, draft: &Draft, first_layout: bool) -> ApiFuture<Message> {
    let mut body = draft.to_json();
    if first_layout {
        body["content"] = json!("");
        body["embeds"] = json!([]);
    }
    send_json(api, RawMethod::Patch, format!("channels/{channel}/messages/{message}"), Some(body), None)
}

/// Who a message is sent as.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct SendAs {
    /// The webhook's ID and token.
    pub id: String,
    pub token: String,
    /// Names and pictures it for this message only; empty keeps the webhook's.
    pub username: String,
    pub avatar_url: String,
    /// For a webhook of a thread's channel posting into the thread.
    pub thread: Option<Id<ChannelMarker>>,
}

impl SendAs {
    fn path(&self, rest: &str) -> String {
        let mut path = format!("webhooks/{}/{}{rest}?wait=true&with_components=true", self.id, self.token);
        if let Some(thread) = self.thread {
            path.push_str(&format!("&thread_id={thread}"));
        }
        path
    }
}

/// Sends it through a webhook, under its name and picture or the ones given.
pub fn send_as(api: &Arc<dyn Api>, hook: &SendAs, draft: &Draft) -> ApiFuture<Message> {
    let mut body = draft.to_json();
    if !hook.username.trim().is_empty() {
        body["username"] = json!(hook.username.trim());
    }
    if !hook.avatar_url.trim().is_empty() {
        body["avatar_url"] = json!(hook.avatar_url.trim());
    }
    send_json(api, RawMethod::Post, hook.path(""), Some(body), None)
}

/// Edits a message the webhook sent.
pub fn edit_as(api: &Arc<dyn Api>, hook: &SendAs, message: Id<MessageMarker>, draft: &Draft, first_layout: bool) -> ApiFuture<Message> {
    let mut body = draft.to_json();
    if first_layout {
        body["content"] = json!("");
        body["embeds"] = json!([]);
    }
    send_json(api, RawMethod::Patch, hook.path(&format!("/messages/{message}")), Some(body), None)
}

/// What a webhook that isn't an app's can't send: anything that needs a
/// bot to answer it, which is every button but a link and every menu.
pub fn webhook_problems(draft: &Draft) -> Vec<String> {
    let mut used: Vec<String> = draft.rows.iter().flat_map(Row::custom_ids).collect();
    if let Some(parts) = &draft.layout {
        used.extend(layout::custom_ids(parts));
    }
    if used.is_empty() {
        Vec::new()
    } else {
        vec!["Webhooks can only send link buttons. Remove the other buttons and menus, or send it as the bot.".to_owned()]
    }
}

/// A custom ID the draft doesn't use yet, for a new button or menu.
pub fn new_custom_id(draft: &Draft, base: &str) -> String {
    let mut used: Vec<String> = draft.rows.iter().flat_map(Row::custom_ids).collect();
    if let Some(parts) = &draft.layout {
        used.extend(layout::custom_ids(parts));
    }
    (1..).map(|n| format!("{base}_{n}")).find(|id| !used.contains(id)).expect("there's always a free number")
}

/// The time now, as an embed's timestamp.
pub fn now_timestamp() -> String {
    jiff::Timestamp::now().strftime("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string()
}

/// Reads a color as written in the builder: `#5865F2`, `5865f2` or `0x5865f2`.
pub fn parse_color(text: &str) -> Option<u32> {
    let hex = text.trim().trim_start_matches('#').trim_start_matches("0x");
    (hex.len() == 6).then(|| u32::from_str_radix(hex, 16).ok()).flatten()
}

pub fn format_color(color: u32) -> String {
    format!("#{color:06X}")
}

/// Discord's emoji object for one emoji, or a custom one as `<:name:id>`,
/// `<a:name:id>` or `name:id`.
pub fn parse_emoji(text: &str) -> Option<Value> {
    let text = text.trim();
    if text.is_empty() {
        return None;
    }
    let inner = text.strip_prefix('<').and_then(|text| text.strip_suffix('>')).unwrap_or(text);
    let (animated, inner) = match inner.strip_prefix("a:") {
        Some(rest) => (true, rest),
        None => (false, inner.strip_prefix(':').unwrap_or(inner)),
    };
    if let Some((name, id)) = inner.rsplit_once(':')
        && !id.is_empty()
        && id.chars().all(|c| c.is_ascii_digit())
    {
        return Some(json!({"id": id, "name": name, "animated": animated}));
    }
    // Anything else has to be one emoji: no letters or spaces.
    let plain = !text.chars().any(|c| c.is_alphanumeric() && c.is_ascii() || c.is_whitespace()) && text.chars().count() <= 8;
    plain.then(|| json!({"name": text}))
}

fn write_emoji(emoji: &Value) -> String {
    let name = text(emoji.get("name"));
    match emoji.get("id").and_then(|id| id.as_str().map(str::to_owned).or_else(|| id.as_u64().map(|id| id.to_string()))) {
        Some(id) => {
            let animated = emoji.get("animated").and_then(Value::as_bool).unwrap_or(false);
            format!("<{}:{name}:{id}>", if animated { "a" } else { "" })
        }
        None => name,
    }
}

fn check_id(out: &mut Vec<String>, ids: &mut Vec<String>, what: &str, id: &str) {
    if id.is_empty() {
        out.push(format!("{what} needs a custom ID, which is what the bot gets when it's used."));
    } else if id.chars().count() > MAX_CUSTOM_ID {
        out.push(format!("{what}'s custom ID is longer than {MAX_CUSTOM_ID} characters."));
    } else if ids.iter().any(|used| used == id) {
        out.push(format!("{what} has the same custom ID as another button or menu."));
    }
    ids.push(id.to_owned());
}

fn is_link(url: &str) -> bool {
    let url = url.trim();
    (url.starts_with("https://") || url.starts_with("http://")) && url.len() > 8
}

fn text(value: Option<&Value>) -> String {
    value.and_then(Value::as_str).unwrap_or_default().to_owned()
}

fn array(value: Option<&Value>) -> Vec<Value> {
    value.and_then(Value::as_array).cloned().unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Value {
        json!({
            "content": "Season 4 starts Friday",
            "embeds": [{
                "title": "Season 4 is here", "url": "https://example.com/s4", "description": "New maps", "color": 0x5865f2,
                "author": {"name": "Pixel League"},
                "fields": [{"name": "Starts", "value": "Friday", "inline": true}],
                "footer": {"text": "See you there"}, "timestamp": "2026-12-15T16:20:00Z",
            }],
            "components": [
                {"type": 1, "components": [
                    {"type": 2, "style": 3, "label": "Sign up", "custom_id": "signup", "emoji": {"name": "✅"}},
                    {"type": 2, "style": 5, "label": "Rules", "url": "https://example.com/rules"},
                    {"type": 2, "style": 2, "label": "Party", "custom_id": "party", "emoji": {"id": "945816883838451723", "name": "Sword", "animated": true}},
                ]},
                {"type": 1, "components": [{"type": 3, "custom_id": "pick", "placeholder": "Pick one", "min_values": 1, "max_values": 1,
                    "options": [{"label": "Linux", "value": "linux"}, {"label": "Windows", "value": "windows", "description": "Also fine"}]}]},
                {"type": 1, "components": [{"type": 5, "custom_id": "who"}]},
            ],
        })
    }

    #[test]
    fn reads_and_writes_the_same_message() {
        let draft = Draft::from_json(&sample()).unwrap();
        assert_eq!(draft.embeds[0].title, "Season 4 is here");
        assert!(draft.embeds[0].fields[0].inline);
        assert!(matches!(&draft.rows[0], Row::Buttons(buttons) if buttons.len() == 3 && buttons[2].emoji == "<a:Sword:945816883838451723>"));
        assert!(matches!(&draft.rows[1], Row::Select(select) if select.options.len() == 2));
        assert!(matches!(&draft.rows[2], Row::Kept(_)));
        assert!(draft.problems().is_empty(), "{:?}", draft.problems());
        // Writing it out and reading it back changes nothing.
        assert_eq!(Draft::from_json(&draft.to_json()).unwrap(), draft);
        let (embeds, blocks) = draft.preview();
        assert_eq!(embeds.len(), 1);
        assert_eq!(blocks.len(), 3);
    }

    #[test]
    fn reads_webhook_tool_exports_and_bare_embeds() {
        let export = json!({"messages": [{"data": {"content": "hi", "embeds": [{"title": "A"}]}}]});
        assert_eq!(Draft::from_json(&export).unwrap().embeds[0].title, "A");
        let bare = json!({"title": "Just an embed", "color": 255});
        let draft = Draft::from_json(&bare).unwrap();
        assert_eq!((draft.embeds.len(), draft.embeds[0].color), (1, Some(255)));
        let layout = json!({"flags": 32768, "components": [{"type": 10, "content": "hi"}]});
        assert_eq!(Draft::from_json(&layout).unwrap().layout, Some(vec![Part::Text("hi".into())]));
        assert!(Draft::from_json(&json!([1, 2])).is_err());
    }

    #[test]
    fn lays_out_with_the_newer_components() {
        let value = json!({"flags": 32768, "components": [
            {"type": 17, "accent_color": 0x5865f2, "components": [
                {"type": 9, "components": [{"type": 10, "content": "## Season 4"}], "accessory": {"type": 11, "media": {"url": "https://example.com/a.png"}}},
                {"type": 14, "divider": true, "spacing": 2},
                {"type": 12, "items": [{"media": {"url": "https://example.com/b.png"}, "description": "Map", "spoiler": true}]},
                {"type": 1, "components": [{"type": 2, "style": 1, "label": "Join", "custom_id": "join"}]},
            ]},
            {"type": 9, "components": [{"type": 10, "content": "Rules"}], "accessory": {"type": 2, "style": 5, "label": "Open", "url": "https://example.com"}},
            {"type": 13, "file": {"url": "attachment://notes.txt"}},
        ]});
        let draft = Draft::from_json(&value).unwrap();
        let parts = draft.layout.as_ref().unwrap();
        assert!(matches!(&parts[0], Part::Container { color: Some(0x5865f2), parts, .. } if parts.len() == 4 && matches!(parts[1], Part::Separator { large: true, .. })));
        assert!(matches!(&parts[1], Part::Section { accessory: Accessory::Button(button), .. } if button.style == Style::Link));
        assert!(matches!(&parts[2], Part::Kept(_)));
        assert!(draft.problems().is_empty(), "{:?}", draft.problems());
        // Written out and read back, it's the same.
        assert_eq!(Draft::from_json(&draft.to_json()).unwrap(), draft);
        assert_eq!(draft.to_json()["flags"], json!(32768));
        assert_eq!(layout::components(parts), 12);
        let (embeds, blocks) = draft.preview();
        assert!(embeds.is_empty());
        assert_eq!(blocks.len(), 3);
        assert_eq!(new_custom_id(&draft, "join"), "join_1");

        let mut empty = Draft { layout: Some(vec![Part::new(Kind::Container, |_| "x".into()), Part::new(Kind::Gallery, |_| "x".into())]), ..Draft::default() };
        let problems = empty.problems().join("\n");
        assert!(problems.contains("Container 1, Text 1 is empty"), "{problems}");
        assert!(problems.contains("picture 1 needs a link"), "{problems}");
        empty.layout.as_mut().unwrap()[0].set(None, "color", "#00ff00".into());
        assert!(matches!(empty.layout.as_ref().unwrap()[0], Part::Container { color: Some(0x00ff00), .. }));
    }

    #[test]
    fn turns_embeds_into_containers() {
        let draft = Draft::from_json(&sample()).unwrap();
        let parts = draft.to_layout();
        assert!(matches!(&parts[0], Part::Text(text) if text == "Season 4 starts Friday"));
        let Part::Container { parts: inside, color, .. } = &parts[1] else { panic!("{parts:?}") };
        assert_eq!(*color, Some(0x5865f2));
        assert!(matches!(&inside[0], Part::Text(text) if text.contains("## [Season 4 is here](https://example.com/s4)") && text.contains("**Starts**")));
        assert!(matches!(&parts[2], Part::Row(Row::Buttons(_))));
        assert!(matches!(&parts[4], Part::Kept(_)));
        let laid_out = Draft { layout: Some(parts), ..Draft::default() };
        assert!(laid_out.problems().is_empty(), "{:?}", laid_out.problems());
    }

    #[test]
    fn finds_what_discord_would_refuse() {
        let mut draft = Draft::starter();
        assert!(draft.problems()[0].contains("Embed 1 is empty"));
        draft.embeds[0].title = "x".repeat(300);
        draft.embeds[0].fields.push(Field { name: "a".into(), value: String::new(), inline: false });
        draft.rows.push(Row::Buttons(vec![
            ButtonDraft { label: "One".into(), target: "same".into(), ..ButtonDraft::default() },
            ButtonDraft { label: "Two".into(), target: "same".into(), ..ButtonDraft::default() },
            ButtonDraft { style: Style::Link, label: "Go".into(), target: "example.com".into(), ..ButtonDraft::default() },
        ]));
        let problems = draft.problems().join("\n");
        assert!(problems.contains("title is 300 characters"), "{problems}");
        assert!(problems.contains("needs a name and a value"), "{problems}");
        assert!(problems.contains("same custom ID"), "{problems}");
        assert!(problems.contains("needs a URL"), "{problems}");
    }

    #[test]
    fn reads_emoji_and_colors() {
        assert_eq!(parse_emoji("🎉"), Some(json!({"name": "🎉"})));
        assert_eq!(parse_emoji("<:wave:123>"), Some(json!({"id": "123", "name": "wave", "animated": false})));
        assert_eq!(parse_emoji("<a:wave:123>").unwrap()["animated"], json!(true));
        assert_eq!(parse_emoji("hello"), None);
        assert_eq!(parse_color("#5865F2"), Some(0x5865f2));
        assert_eq!(parse_color("0x00ff00"), Some(0x00ff00));
        assert_eq!(parse_color("nope"), None);
        assert_eq!(format_color(0x5865f2), "#5865F2");
        let draft = Draft { rows: vec![Row::Buttons(vec![ButtonDraft { target: "button_1".into(), ..ButtonDraft::default() }])], ..Draft::default() };
        assert_eq!(new_custom_id(&draft, "button"), "button_2");
    }

    #[test]
    fn sends_through_webhooks() {
        let hook = SendAs { id: "5".into(), token: "tok".into(), thread: Some(Id::new(9)), ..SendAs::default() };
        assert_eq!(hook.path(""), "webhooks/5/tok?wait=true&with_components=true&thread_id=9");
        assert_eq!(hook.path("/messages/3"), "webhooks/5/tok/messages/3?wait=true&with_components=true&thread_id=9");
        let mut draft = Draft { content: "hi".into(), ..Draft::default() };
        assert!(webhook_problems(&draft).is_empty());
        draft.rows.push(Row::Buttons(vec![ButtonDraft { style: Style::Primary, target: "go".into(), ..ButtonDraft::default() }]));
        assert_eq!(webhook_problems(&draft).len(), 1);
    }
}
