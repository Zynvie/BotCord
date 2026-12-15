//! What bots put in messages besides text and embeds: rows of buttons and
//! menus, and the newer layout pieces (boxes, text, galleries, dividers).

use twilight_model::channel::message::{
    Component,
    component::{ButtonStyle as DiscordStyle, SelectMenuType, SeparatorSpacingSize, UnfurledMediaItem},
};

use crate::embeds::{Attachment, FileKind, Media};
use crate::messages::ReactionEmoji;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonStyle {
    /// Blurple.
    Primary,
    /// Gray.
    Secondary,
    /// Green.
    Success,
    /// Red.
    Danger,
    /// Gray, opens a link.
    Link,
    /// Buys something in the app's shop.
    Premium,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Button {
    pub style: ButtonStyle,
    pub label: Option<String>,
    pub emoji: Option<ReactionEmoji>,
    /// Where a link button goes.
    pub url: Option<String>,
    pub disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Select {
    /// What it shows when closed: the picked options, else the placeholder.
    pub shown: String,
    /// Whether `shown` is the placeholder, drawn dimmer.
    pub placeholder: bool,
    pub disabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Button(Button),
    Select(Select),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub media: Media,
    pub description: Option<String>,
    pub spoiler: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Accessory {
    Button(Button),
    Thumbnail(Picture),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    /// Buttons side by side, or one menu.
    Row(Vec<Item>),
    /// Markdown.
    Text(String),
    /// Text with a button or picture at its right.
    Section { text: Vec<String>, accessory: Option<Accessory> },
    Gallery(Vec<Picture>),
    /// Space between blocks, with a line across or not.
    Separator { divider: bool, large: bool },
    File(Attachment),
    /// A box around blocks, with a colored bar like an embed's.
    Container { color: Option<u32>, spoiler: bool, blocks: Vec<Block> },
}

fn style(style: DiscordStyle) -> ButtonStyle {
    match style {
        DiscordStyle::Primary => ButtonStyle::Primary,
        DiscordStyle::Success => ButtonStyle::Success,
        DiscordStyle::Danger => ButtonStyle::Danger,
        DiscordStyle::Link => ButtonStyle::Link,
        DiscordStyle::Premium => ButtonStyle::Premium,
        _ => ButtonStyle::Secondary,
    }
}

fn media(item: &UnfurledMediaItem) -> Media {
    Media::new(&item.url, item.proxy_url.as_ref(), item.width.flatten().map(u64::from), item.height.flatten().map(u64::from))
}

fn item(component: &Component) -> Option<Item> {
    match component {
        Component::Button(button) => Some(Item::Button(Button {
            style: style(button.style),
            label: button.label.clone().filter(|label| !label.is_empty()),
            emoji: button.emoji.as_ref().map(ReactionEmoji::from_discord),
            url: button.url.clone(),
            disabled: button.disabled,
        })),
        Component::SelectMenu(menu) => {
            let picked: Vec<&str> = menu.options.iter().flatten().filter(|option| option.default).map(|option| option.label.as_str()).collect();
            let (shown, placeholder) = if picked.is_empty() {
                let fallback = match menu.kind {
                    SelectMenuType::User => "Select a user",
                    SelectMenuType::Role => "Select a role",
                    SelectMenuType::Channel => "Select a channel",
                    SelectMenuType::Mentionable => "Select a user or role",
                    _ => "Make a selection",
                };
                (menu.placeholder.clone().filter(|text| !text.is_empty()).unwrap_or_else(|| fallback.to_owned()), true)
            } else {
                (picked.join(", "), false)
            };
            Some(Item::Select(Select { shown, placeholder, disabled: menu.disabled }))
        }
        _ => None,
    }
}

fn picture(media_item: &UnfurledMediaItem, description: Option<String>, spoiler: Option<bool>) -> Picture {
    Picture { media: media(media_item), description: description.filter(|text| !text.trim().is_empty()), spoiler: spoiler.unwrap_or(false) }
}

fn block(component: &Component) -> Option<Block> {
    Some(match component {
        Component::ActionRow(row) => Block::Row(row.components.iter().filter_map(item).collect()),
        // Loose buttons and menus are shown as rows of their own.
        Component::Button(_) | Component::SelectMenu(_) => Block::Row(vec![item(component)?]),
        Component::TextDisplay(text) => Block::Text(text.content.clone()),
        Component::Section(section) => Block::Section {
            text: section.components.iter().filter_map(|part| match part {
                Component::TextDisplay(text) => Some(text.content.clone()),
                _ => None,
            })
            .collect(),
            accessory: match section.accessory.as_ref() {
                Component::Button(_) => match item(&section.accessory)? {
                    Item::Button(button) => Some(Accessory::Button(button)),
                    Item::Select(_) => None,
                },
                Component::Thumbnail(thumbnail) => Some(Accessory::Thumbnail(picture(&thumbnail.media, thumbnail.description.clone().flatten(), thumbnail.spoiler))),
                _ => None,
            },
        },
        Component::MediaGallery(gallery) => Block::Gallery(gallery.items.iter().map(|item| picture(&item.media, item.description.clone(), item.spoiler)).collect()),
        Component::Separator(separator) => Block::Separator { divider: separator.divider.unwrap_or(true), large: matches!(separator.spacing, Some(SeparatorSpacingSize::Large)) },
        Component::File(file) => {
            let name = file_name(&file.file.url);
            let kind = crate::embeds::file_kind(file.file.content_type.as_deref(), &name);
            Block::File(Attachment {
                spoiler: file.spoiler.unwrap_or(false) || name.starts_with("SPOILER_"),
                name,
                url: file.file.url.clone(),
                proxy_url: file.file.proxy_url.clone().unwrap_or_default(),
                size: 0,
                kind: if kind == FileKind::Image { FileKind::Other } else { kind },
                width: None,
                height: None,
                description: None,
                voice: None,
            })
        }
        Component::Container(container) => Block::Container {
            color: container.accent_color.flatten(),
            spoiler: container.spoiler.unwrap_or(false),
            blocks: blocks(&container.components),
        },
        Component::Thumbnail(thumbnail) => Block::Gallery(vec![picture(&thumbnail.media, thumbnail.description.clone().flatten(), thumbnail.spoiler)]),
        _ => return None,
    })
}

/// The file name at the end of a link, or of an `attachment://` reference.
fn file_name(url: &str) -> String {
    url.trim_start_matches("attachment://").split('?').next().unwrap_or_default().rsplit('/').next().unwrap_or_default().to_owned()
}

/// Puts the message's own files in place of the components' references to
/// them, and takes those files out of `attachments`, since Discord shows
/// them only where the components put them.
pub fn take_attachments(blocks: &mut [Block], attachments: &mut Vec<Attachment>) {
    fn find(url: &str, attachments: &[Attachment]) -> Option<usize> {
        let name = file_name(url);
        attachments.iter().position(|file| file.url == url || file.proxy_url == url || (url.starts_with("attachment://") && file.name == name))
    }
    fn walk(blocks: &mut [Block], attachments: &[Attachment], used: &mut Vec<usize>) {
        let picture = |picture: &mut Picture, used: &mut Vec<usize>| {
            if let Some(ix) = find(&picture.media.url, attachments) {
                let file = &attachments[ix];
                picture.media = Media { url: file.url.clone(), proxy_url: Some(file.proxy_url.clone()), width: file.width, height: file.height };
                picture.spoiler |= file.spoiler;
                used.push(ix);
            }
        };
        for block in blocks {
            match block {
                Block::File(file) => {
                    if let Some(ix) = find(&file.url, attachments) {
                        let spoiler = file.spoiler;
                        *file = attachments[ix].clone();
                        file.spoiler |= spoiler;
                        used.push(ix);
                    }
                }
                Block::Gallery(pictures) => pictures.iter_mut().for_each(|item| picture(item, used)),
                Block::Section { accessory: Some(Accessory::Thumbnail(item)), .. } => picture(item, used),
                Block::Container { blocks, .. } => walk(blocks, attachments, used),
                _ => {}
            }
        }
    }
    let mut used = Vec::new();
    walk(blocks, attachments, &mut used);
    let mut ix = 0;
    attachments.retain(|_| {
        ix += 1;
        !used.contains(&(ix - 1))
    });
}

/// A message's components as the chat shows them. Pieces BotCord doesn't
/// know, and ones only used in pop-up forms, are left out.
pub fn blocks(components: &[Component]) -> Vec<Block> {
    components.iter().filter_map(block).filter(|block| !matches!(block, Block::Row(items) if items.is_empty())).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_rows_and_layouts() {
        let json = serde_json::json!([
            {"type": 1, "components": [
                {"type": 2, "style": 1, "label": "Yes", "custom_id": "yes"},
                {"type": 2, "style": 5, "label": "Docs", "url": "https://example.com"}
            ]},
            {"type": 1, "components": [{"type": 3, "custom_id": "pick", "placeholder": "Pick one", "options": [{"label": "A", "value": "a"}]}]},
            {"type": 17, "accent_color": 5793266, "components": [
                {"type": 10, "content": "# Hello"},
                {"type": 14, "divider": true, "spacing": 2},
                {"type": 9, "components": [{"type": 10, "content": "Side"}], "accessory": {"type": 11, "media": {"url": "https://example.com/a.png"}}}
            ]}
        ]);
        let components: Vec<Component> = serde_json::from_value(json).unwrap();
        let blocks = blocks(&components);
        assert_eq!(blocks.len(), 3);
        let Block::Row(items) = &blocks[0] else { panic!() };
        assert!(matches!(&items[1], Item::Button(Button { style: ButtonStyle::Link, url: Some(_), .. })));
        assert!(matches!(&blocks[1], Block::Row(items) if matches!(&items[0], Item::Select(Select { placeholder: true, .. }))));
        let Block::Container { color: Some(0x5865f2), blocks: inner, .. } = &blocks[2] else { panic!("{:?}", blocks[2]) };
        assert!(matches!(&inner[1], Block::Separator { divider: true, large: true }));
        assert!(matches!(&inner[2], Block::Section { accessory: Some(Accessory::Thumbnail(_)), .. }));
    }
}
