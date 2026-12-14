//! What a desktop notification for a message says: who wrote it and where,
//! like Discord's "Kerem (#general, Zync Dev)", and the message as plain text.

use twilight_model::{channel::Message, id::Id};

use crate::{markdown, members, messages::avatar_url, session::Cache};

/// How much of the message a notification shows.
const BODY_CHARS: usize = 240;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Notice {
    pub title: String,
    pub body: String,
    pub avatar: String,
}

pub fn notice(cache: &Cache, message: &Message) -> Notice {
    let author = &message.author;
    let fallback = author.global_name.clone().unwrap_or_else(|| author.name.clone());
    let look = message.guild_id.and_then(|guild| members::author_look(cache, guild, author.id, 128));
    let name = message
        .member
        .as_ref()
        .and_then(|member| member.nick.clone())
        .or_else(|| look.as_ref().and_then(|look| look.name.clone()))
        .unwrap_or(fallback);
    let avatar = look.and_then(|look| look.avatar_url).unwrap_or_else(|| avatar_url(author.id, author.avatar, 128));
    let channel = cache.channel(message.channel_id).and_then(|channel| channel.name.clone());
    let server = message.guild_id.and_then(|guild| cache.guild(guild).map(|guild| guild.name().to_owned()));
    let title = match (channel, server) {
        (Some(channel), Some(server)) => format!("{name} (#{channel}, {server})"),
        (Some(channel), None) if message.guild_id.is_some() => format!("{name} (#{channel})"),
        _ => name,
    };
    Notice { title, body: body(cache, message), avatar }
}

/// The message as one plain line, with mentions as names.
fn body(cache: &Cache, message: &Message) -> String {
    let text = markdown::plain(&readable(cache, message, &message.content));
    let text = text.trim();
    if !text.is_empty() {
        return shorten(text);
    }
    if let Some(poll) = &message.poll {
        return shorten(&format!("Started a poll: {}", poll.question.text.as_deref().unwrap_or_default()));
    }
    match (message.attachments.len(), message.sticker_items.first(), message.embeds.is_empty()) {
        (0, Some(sticker), _) => format!("Sent a sticker: {}", sticker.name),
        (1, ..) => "Uploaded a file".to_owned(),
        (0, None, false) => "Sent an embed".to_owned(),
        (0, None, true) => "Sent a message".to_owned(),
        (count, ..) => format!("Uploaded {count} files"),
    }
}

fn shorten(text: &str) -> String {
    match text.char_indices().nth(BODY_CHARS) {
        Some((end, _)) => format!("{}…", text[..end].trim_end()),
        None => text.to_owned(),
    }
}

/// Swaps `<@id>`, `<#id>`, `<@&id>` and custom emoji for what they show.
fn readable(cache: &Cache, message: &Message, text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(start) = rest.find('<') {
        out.push_str(&rest[..start]);
        rest = &rest[start..];
        let Some(end) = rest.find('>') else { break };
        let tag = &rest[1..end];
        match shown(cache, message, tag) {
            Some(shown) => {
                out.push_str(&shown);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('<');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn id<T>(text: &str) -> Option<Id<T>> {
    text.parse::<u64>().ok().and_then(Id::new_checked)
}

fn shown(cache: &Cache, message: &Message, tag: &str) -> Option<String> {
    if let Some(role) = tag.strip_prefix("@&") {
        let role = cache.role(id(role)?)?;
        return Some(format!("@{}", role.name));
    }
    if let Some(user) = tag.strip_prefix('@') {
        let user = id(user.trim_start_matches('!'))?;
        let mentioned = message.mentions.iter().find(|mention| mention.id == user);
        let nick = mentioned.and_then(|mention| mention.member.as_ref()).and_then(|member| member.nick.clone());
        let look = message.guild_id.and_then(|guild| members::author_look(cache, guild, user, 16)).and_then(|look| look.name);
        let account = mentioned
            .map(|mention| mention.name.clone())
            .or_else(|| cache.user(user).map(|user| user.global_name.clone().unwrap_or_else(|| user.name.clone())));
        return Some(format!("@{}", nick.or(look).or(account).unwrap_or_else(|| "unknown-user".to_owned())));
    }
    if let Some(channel) = tag.strip_prefix('#') {
        let name = cache.channel(id(channel)?).and_then(|channel| channel.name.clone());
        return Some(format!("#{}", name.unwrap_or_else(|| "unknown".to_owned())));
    }
    // <:name:id> and <a:name:id>
    let emoji = tag.strip_prefix("a:").or_else(|| tag.strip_prefix(':'))?;
    let (name, emoji_id) = emoji.split_once(':')?;
    id::<twilight_model::id::marker::EmojiMarker>(emoji_id)?;
    Some(format!(":{name}:"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shortens_long_messages() {
        let long = "a".repeat(300);
        assert_eq!(shorten(&long).chars().count(), BODY_CHARS + 1);
        assert_eq!(shorten("hi"), "hi");
    }
}
