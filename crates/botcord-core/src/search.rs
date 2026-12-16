//! Searching a server's messages, as Discord's search box does, with
//! Discord's `from:`, `in:`, `has:`, `mentions:` and `pinned:` filters.
//! Bots may use the search endpoint; Discord answers "not indexed yet"
//! for a while on servers it hasn't searched before.

use std::sync::Arc;

use serde::Deserialize;
use twilight_model::{
    channel::Message,
    id::{Id, marker::GuildMarker},
};

use crate::server_settings::refusal;
use crate::session::{Api, ApiError, ApiFuture, RawMethod};

/// Results come this many at a time.
pub const PAGE: u32 = 25;
/// Discord won't skip past this many.
pub const MOST_OFFSET: u32 = 9975;

/// What `has:` can ask for.
pub const HAS: [&str; 9] = ["link", "embed", "file", "image", "video", "sound", "sticker", "poll", "snapshot"];

/// A search, read from what was typed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub content: String,
    pub authors: Vec<u64>,
    pub channels: Vec<u64>,
    pub mentions: Vec<u64>,
    pub has: Vec<String>,
    pub pinned: Option<bool>,
    /// `from:bot`, `from:user` or `from:webhook`.
    pub author_types: Vec<String>,
    pub oldest_first: bool,
}

/// What a filter's name stands for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Lookup {
    Member,
    Channel,
}

impl Query {
    /// Reads `from:name in:channel has:image hello`. Names are looked up
    /// with `find`; a name with spaces can be quoted, like `from:"Some One"`.
    pub fn parse(text: &str, find: impl Fn(Lookup, &str) -> Option<u64>) -> Result<Self, String> {
        let mut query = Self::default();
        let mut words = Vec::new();
        for word in split(text) {
            let Some((key, value)) = word.split_once(':').filter(|(key, value)| !value.is_empty() && FILTERS.contains(&key.to_ascii_lowercase().as_str())) else {
                words.push(word);
                continue;
            };
            let value = value.trim_matches('"');
            let id = |lookup: Lookup| -> Result<u64, String> {
                let bare = value.trim_start_matches(['@', '#']).trim_start_matches("<@").trim_start_matches("<#").trim_start_matches('!').trim_end_matches('>');
                bare.parse().ok().or_else(|| find(lookup, bare)).ok_or_else(|| match lookup {
                    Lookup::Member => format!("No one called \"{bare}\" was found."),
                    Lookup::Channel => format!("No channel called \"{bare}\" was found."),
                })
            };
            match key.to_ascii_lowercase().as_str() {
                "from" if matches!(value, "bot" | "user" | "webhook") => query.author_types.push(value.to_owned()),
                "from" => query.authors.push(id(Lookup::Member)?),
                "mentions" => query.mentions.push(id(Lookup::Member)?),
                "in" => query.channels.push(id(Lookup::Channel)?),
                "has" => {
                    let kind = value.to_ascii_lowercase();
                    let kind = match kind.as_str() {
                        "attachment" => "file".to_owned(),
                        "forward" => "snapshot".to_owned(),
                        _ => kind,
                    };
                    if !HAS.contains(&kind.trim_start_matches('-')) {
                        return Err(format!("has: takes {}.", HAS.join(", ")));
                    }
                    query.has.push(kind);
                }
                "pinned" => query.pinned = Some(!matches!(value, "false" | "no")),
                _ => words.push(word),
            }
        }
        query.content = words.join(" ");
        if query.content.chars().count() > 1024 {
            return Err("Searches can be at most 1024 characters.".into());
        }
        Ok(query)
    }

    pub fn is_empty(&self) -> bool {
        *self == Self { oldest_first: self.oldest_first, ..Self::default() }
    }

    /// The request's path, for the results starting at `offset`.
    fn path(&self, guild: Id<GuildMarker>, offset: u32) -> String {
        let mut params = vec![format!("limit={PAGE}"), format!("offset={}", offset.min(MOST_OFFSET)), "include_nsfw=true".to_owned()];
        if !self.content.is_empty() {
            params.push(format!("content={}", encode(&self.content)));
        }
        params.extend(self.authors.iter().map(|id| format!("author_id={id}")));
        params.extend(self.channels.iter().map(|id| format!("channel_id={id}")));
        params.extend(self.mentions.iter().map(|id| format!("mentions={id}")));
        params.extend(self.has.iter().map(|has| format!("has={}", encode(has))));
        params.extend(self.author_types.iter().map(|kind| format!("author_type={kind}")));
        if let Some(pinned) = self.pinned {
            params.push(format!("pinned={pinned}"));
        }
        if self.oldest_first {
            params.push("sort_order=asc".into());
        }
        format!("guilds/{guild}/messages/search?{}", params.join("&"))
    }
}

const FILTERS: [&str; 5] = ["from", "in", "has", "mentions", "pinned"];

/// Splits on spaces, keeping quoted parts together.
fn split(text: &str) -> Vec<String> {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut quoted = false;
    for ch in text.chars() {
        match ch {
            '"' => {
                quoted = !quoted;
                word.push(ch);
            }
            ch if ch.is_whitespace() && !quoted => {
                if !word.is_empty() {
                    words.push(std::mem::take(&mut word));
                }
            }
            ch => word.push(ch),
        }
    }
    if !word.is_empty() {
        words.push(word);
    }
    words
}

/// Percent-encodes everything but letters, digits and `-_.~`.
fn encode(text: &str) -> String {
    text.bytes()
        .map(|byte| match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (byte as char).to_string(),
            byte => format!("%{byte:02X}"),
        })
        .collect()
}

/// One page of results.
#[derive(Debug, Clone)]
pub struct Found {
    pub total: u64,
    pub messages: Vec<Message>,
}

/// What Discord answered.
#[derive(Debug, Clone)]
pub enum Searched {
    Found(Found),
    /// The server isn't searchable yet; try again after this many seconds.
    Indexing(f64),
}

#[derive(Deserialize)]
struct Answer {
    total_results: u64,
    /// Each result comes as a list holding the message.
    messages: Vec<Vec<Message>>,
}

#[derive(Deserialize)]
struct NotYet {
    #[serde(default)]
    retry_after: f64,
}

/// Searches `guild`, for the page of results starting at `offset`.
pub fn search(api: &Arc<dyn Api>, guild: Id<GuildMarker>, query: &Query, offset: u32) -> ApiFuture<Searched> {
    let call = api.request(RawMethod::Get, query.path(guild, offset), None, None);
    Box::pin(async move {
        let response = call.await?;
        match response.status {
            202 => Ok(Searched::Indexing(serde_json::from_str::<NotYet>(&response.body).map_or(2., |not_yet| not_yet.retry_after.max(1.)))),
            200..300 => {
                let answer: Answer = serde_json::from_str(&response.body).map_err(|error| ApiError::Network(format!("Discord answered with something unexpected: {error}")))?;
                Ok(Searched::Found(Found { total: answer.total_results, messages: answer.messages.into_iter().filter_map(|mut hit| (!hit.is_empty()).then(|| hit.swap_remove(0))).collect() }))
            }
            _ => Err(refusal(&response)),
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn find(lookup: Lookup, name: &str) -> Option<u64> {
        match (lookup, name) {
            (Lookup::Member, "ferris") => Some(7),
            (Lookup::Member, "Some One") => Some(8),
            (Lookup::Channel, "general") => Some(9),
            _ => None,
        }
    }

    #[test]
    fn reads_filters() {
        let query = Query::parse("from:ferris in:#general has:image hello world", find).unwrap();
        assert_eq!(query.authors, [7]);
        assert_eq!(query.channels, [9]);
        assert_eq!(query.has, ["image"]);
        assert_eq!(query.content, "hello world");
        assert_eq!(Query::parse("from:\"Some One\" mentions:<@!5> pinned:true", find).unwrap(), Query { authors: vec![8], mentions: vec![5], pinned: Some(true), ..Query::default() });
        assert_eq!(Query::parse("from:bot time: 5", find).unwrap().content, "time: 5");
        assert!(Query::parse("from:nobody", find).is_err());
        assert!(Query::parse("has:cake", find).is_err());
        assert!(Query::parse("  ", find).unwrap().is_empty());
    }

    #[test]
    fn builds_paths() {
        let query = Query::parse("from:ferris has:-link a&b", find).unwrap();
        let path = query.path(Id::new(1), 25);
        assert_eq!(path, "guilds/1/messages/search?limit=25&offset=25&include_nsfw=true&content=a%26b&author_id=7&has=-link");
    }
}
