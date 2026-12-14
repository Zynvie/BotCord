//! A server's custom emoji and stickers: uploading, renaming, deleting.

use std::sync::Arc;

use serde_json::{Value, json};
use twilight_model::{
    guild::PremiumTier,
    id::{
        Id,
        marker::{EmojiMarker, GuildMarker, StickerMarker},
    },
};

use crate::server_settings::{data_uri, send_empty, send_json};
use crate::session::{Api, ApiFuture, RawMethod};

/// Emoji over this size are refused.
pub const EMOJI_MAX_BYTES: usize = 256 * 1024;
/// Stickers over this size are refused.
pub const STICKER_MAX_BYTES: usize = 512 * 1024;

/// How many emoji of each kind (static, animated) a server can have.
pub fn emoji_slots(tier: PremiumTier) -> usize {
    match tier {
        PremiumTier::Tier1 => 100,
        PremiumTier::Tier2 => 150,
        PremiumTier::Tier3 => 250,
        _ => 50,
    }
}

pub fn sticker_slots(tier: PremiumTier) -> usize {
    match tier {
        PremiumTier::Tier1 => 15,
        PremiumTier::Tier2 => 30,
        PremiumTier::Tier3 => 60,
        _ => 5,
    }
}

/// An emoji name from a file name or what was typed: letters, digits and
/// underscores, 2 to 32 long, like Discord makes it.
pub fn emoji_name(text: &str) -> String {
    let stem = text.rsplit_once('.').filter(|(stem, ext)| !stem.is_empty() && ext.len() <= 4).map(|(stem, _)| stem).unwrap_or(text);
    let mut name: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() || c == '_' { c } else { '_' }).collect();
    name.truncate(32);
    while name.len() < 2 {
        name.push('_');
    }
    name
}

pub fn create_emoji(api: &Arc<dyn Api>, guild: Id<GuildMarker>, name: &str, bytes: &[u8], file_name: &str) -> ApiFuture<Value> {
    send_json(api, RawMethod::Post, format!("guilds/{guild}/emojis"), Some(json!({"name": name, "image": data_uri(bytes, file_name)})), None)
}

pub fn rename_emoji(api: &Arc<dyn Api>, guild: Id<GuildMarker>, emoji: Id<EmojiMarker>, name: &str) -> ApiFuture<Value> {
    send_json(api, RawMethod::Patch, format!("guilds/{guild}/emojis/{emoji}"), Some(json!({"name": name})), None)
}

pub fn delete_emoji(api: &Arc<dyn Api>, guild: Id<GuildMarker>, emoji: Id<EmojiMarker>) -> ApiFuture<()> {
    send_empty(api, RawMethod::Delete, format!("guilds/{guild}/emojis/{emoji}"), None, None)
}

pub fn edit_sticker(api: &Arc<dyn Api>, guild: Id<GuildMarker>, sticker: Id<StickerMarker>, name: &str, description: &str, tags: &str) -> ApiFuture<Value> {
    send_json(api, RawMethod::Patch, format!("guilds/{guild}/stickers/{sticker}"), Some(json!({"name": name, "description": description, "tags": tags})), None)
}

pub fn delete_sticker(api: &Arc<dyn Api>, guild: Id<GuildMarker>, sticker: Id<StickerMarker>) -> ApiFuture<()> {
    send_empty(api, RawMethod::Delete, format!("guilds/{guild}/stickers/{sticker}"), None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_emoji_names_from_files() {
        assert_eq!(emoji_name("party parrot.gif"), "party_parrot");
        assert_eq!(emoji_name("a.png"), "a_");
        assert_eq!(emoji_name("blob-cat"), "blob_cat");
        assert_eq!(emoji_name(&"x".repeat(40)).len(), 32);
    }
}
