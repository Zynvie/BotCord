//! Invite links in messages, shown as cards with the server they lead to.

use std::sync::Arc;

use serde_json::Value;
use twilight_model::id::{Id, marker::GuildMarker};

use crate::server_settings::send_json;
use crate::session::{Api, ApiFuture, RawMethod};

/// Where an invite leads, as Discord describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InviteCard {
    pub code: String,
    pub guild: Option<Id<GuildMarker>>,
    pub name: String,
    pub icon_url: Option<String>,
    pub online: Option<u64>,
    pub members: Option<u64>,
}

impl InviteCard {
    pub fn from_json(code: &str, value: &Value) -> Option<Self> {
        let guild = &value["guild"];
        let id: Option<u64> = guild["id"].as_str().and_then(|id| id.parse().ok());
        let name = guild["name"].as_str().or_else(|| value["channel"]["name"].as_str())?.to_owned();
        let icon_url = guild["icon"].as_str().zip(id).and_then(|(hash, id)| Some(crate::messages::guild_icon_url(Id::new_checked(id)?, hash.parse().ok()?, 128)));
        Some(Self {
            code: code.to_owned(),
            guild: id.and_then(Id::new_checked),
            name,
            icon_url,
            online: value["approximate_presence_count"].as_u64(),
            members: value["approximate_member_count"].as_u64(),
        })
    }
}

/// The invite codes linked in `text`, in order, each once.
pub fn codes(text: &str) -> Vec<String> {
    const PREFIXES: [&str; 4] = ["discord.gg/", "discord.com/invite/", "discordapp.com/invite/", "discord.gg/invite/"];
    let mut out: Vec<String> = Vec::new();
    let lower = text.to_ascii_lowercase();
    for prefix in PREFIXES {
        let mut from = 0;
        while let Some(at) = lower[from..].find(prefix) {
            let start = from + at;
            from = start + prefix.len();
            // Only at the start of a word or after a scheme or "www.".
            let before = &lower[..start];
            let clean = before.is_empty() || before.ends_with("://") || before.ends_with("www.") || before.ends_with(|c: char| c.is_whitespace() || c == '<' || c == '(');
            if !clean {
                continue;
            }
            let code: String = text[from..].chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
            if code.len() >= 2 && code != "invite" && !out.contains(&code) {
                out.push(code);
            }
        }
    }
    out
}

/// What Discord says about an invite, with how many are in its server.
pub fn fetch(api: &Arc<dyn Api>, code: &str) -> ApiFuture<Value> {
    send_json(api, RawMethod::Get, format!("invites/{code}?with_counts=true"), None, None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn finds_codes() {
        assert_eq!(codes("join discord.gg/abc or https://discord.com/invite/Xy-9 and discord.gg/abc again"), ["abc", "Xy-9"]);
        assert_eq!(codes("notdiscord.gg/abc https://discord.gg/"), Vec::<String>::new());
        assert_eq!(codes("<https://www.discord.gg/rust>"), ["rust"]);
    }

    #[test]
    fn reads_invites() {
        let value = json!({"code": "abc", "guild": {"id": "5", "name": "Rust", "icon": null}, "approximate_member_count": 10, "approximate_presence_count": 3});
        let card = InviteCard::from_json("abc", &value).unwrap();
        assert_eq!((card.name.as_str(), card.online, card.members, card.guild), ("Rust", Some(3), Some(10), Some(Id::new(5))));
    }
}
