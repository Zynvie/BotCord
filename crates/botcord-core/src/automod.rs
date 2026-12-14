//! AutoMod rules: what Discord blocks by itself, and what it does then.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use twilight_model::id::{Id, marker::GuildMarker};

use crate::server_settings::{send_empty, send_json};
use crate::session::{Api, ApiFuture, RawMethod};

/// What sets a rule off, by Discord's numbers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    Keyword,
    Spam,
    Preset,
    MentionSpam,
    Profile,
    Other(u8),
}

impl Trigger {
    pub fn from_number(number: u8) -> Self {
        match number {
            1 => Self::Keyword,
            3 => Self::Spam,
            4 => Self::Preset,
            5 => Self::MentionSpam,
            6 => Self::Profile,
            other => Self::Other(other),
        }
    }

    pub fn number(self) -> u8 {
        match self {
            Self::Keyword => 1,
            Self::Spam => 3,
            Self::Preset => 4,
            Self::MentionSpam => 5,
            Self::Profile => 6,
            Self::Other(number) => number,
        }
    }

    /// The name Discord gives a new rule of this kind.
    pub fn default_name(self) -> &'static str {
        match self {
            Self::Keyword => "Block Custom Words",
            Self::Spam => "Block Suspected Spam Content",
            Self::Preset => "Block Commonly Flagged Words",
            Self::MentionSpam => "Block Mention Spam",
            Self::Profile => "Block Words in Member Profile Names",
            Self::Other(_) => "Rule",
        }
    }

    /// Whether the rule can time members out. Discord allows it only here.
    pub fn can_time_out(self) -> bool {
        matches!(self, Self::Keyword | Self::MentionSpam)
    }

    /// How many rules of this kind a server can have.
    pub fn limit(self) -> usize {
        match self {
            Self::Keyword => 6,
            _ => 1,
        }
    }
}

/// Discord's lists of commonly flagged words.
pub const PRESETS: &[(u8, &str)] = &[(1, "Insults and Slurs"), (2, "Sexual Content"), (3, "Severe Profanity")];

/// How long a rule can time someone out for, in seconds.
pub const TIMEOUTS: &[(u64, &str)] = &[(60, "60 seconds"), (300, "5 minutes"), (600, "10 minutes"), (3600, "1 hour"), (86_400, "1 day"), (604_800, "1 week")];

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Metadata {
    #[serde(default)]
    pub keyword_filter: Vec<String>,
    #[serde(default)]
    pub regex_patterns: Vec<String>,
    #[serde(default)]
    pub presets: Vec<u8>,
    #[serde(default)]
    pub allow_list: Vec<String>,
    #[serde(default)]
    pub mention_total_limit: Option<u32>,
}

#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct ActionMetadata {
    #[serde(default)]
    pub channel_id: Option<String>,
    #[serde(default)]
    pub duration_seconds: Option<u64>,
    #[serde(default)]
    pub custom_message: Option<String>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Action {
    #[serde(rename = "type")]
    pub kind: u8,
    #[serde(default)]
    pub metadata: ActionMetadata,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Rule {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub enabled: bool,
    pub trigger_type: u8,
    #[serde(default)]
    pub trigger_metadata: Metadata,
    #[serde(default)]
    pub actions: Vec<Action>,
    #[serde(default)]
    pub exempt_roles: Vec<String>,
    #[serde(default)]
    pub exempt_channels: Vec<String>,
}

/// A rule as the editor holds it.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub trigger: Trigger,
    pub name: String,
    pub words: Vec<String>,
    pub allow: Vec<String>,
    pub presets: Vec<u8>,
    pub mention_limit: u32,
    pub block: bool,
    pub alert: Option<String>,
    pub timeout: Option<u64>,
}

impl Rule {
    pub fn trigger(&self) -> Trigger {
        Trigger::from_number(self.trigger_type)
    }

    fn action(&self, kind: u8) -> Option<&Action> {
        self.actions.iter().find(|action| action.kind == kind)
    }

    pub fn blocks(&self) -> bool {
        self.action(1).is_some()
    }

    pub fn alert_channel(&self) -> Option<&str> {
        self.action(2)?.metadata.channel_id.as_deref()
    }

    pub fn timeout(&self) -> Option<u64> {
        self.action(3)?.metadata.duration_seconds
    }

    /// One line on what the rule catches.
    pub fn catches(&self) -> String {
        let meta = &self.trigger_metadata;
        match self.trigger() {
            Trigger::Keyword | Trigger::Profile => {
                let count = meta.keyword_filter.len() + meta.regex_patterns.len();
                format!("{count} {}", if count == 1 { "word" } else { "words" })
            }
            Trigger::Spam => "Messages Discord thinks are spam".into(),
            Trigger::Preset => {
                let names: Vec<&str> = PRESETS.iter().filter(|(id, _)| meta.presets.contains(id)).map(|(_, name)| *name).collect();
                if names.is_empty() { "No lists picked".into() } else { names.join(", ") }
            }
            Trigger::MentionSpam => format!("More than {} mentions in one message", meta.mention_total_limit.unwrap_or(20)),
            Trigger::Other(_) => "A kind of rule BotCord doesn't know".into(),
        }
    }

    /// One line on what the rule does then.
    pub fn responses(&self, channel_name: impl Fn(&str) -> Option<String>) -> String {
        let mut parts = Vec::new();
        if self.blocks() {
            parts.push("Block message".to_owned());
        }
        if let Some(channel) = self.alert_channel() {
            parts.push(format!("Alert #{}", channel_name(channel).unwrap_or_else(|| "deleted-channel".into())));
        }
        if let Some(seconds) = self.timeout() {
            let name = TIMEOUTS.iter().find(|(s, _)| *s == seconds).map(|(_, name)| (*name).to_owned()).unwrap_or_else(|| format!("{seconds} seconds"));
            parts.push(format!("Time out for {name}"));
        }
        if parts.is_empty() { "Does nothing".into() } else { parts.join(" · ") }
    }

    pub fn draft(&self) -> Draft {
        let meta = &self.trigger_metadata;
        Draft {
            trigger: self.trigger(),
            name: self.name.clone(),
            words: meta.keyword_filter.clone(),
            allow: meta.allow_list.clone(),
            presets: meta.presets.clone(),
            mention_limit: meta.mention_total_limit.unwrap_or(20),
            block: self.blocks(),
            alert: self.alert_channel().map(str::to_owned),
            timeout: self.timeout(),
        }
    }
}

impl Draft {
    pub fn new(trigger: Trigger) -> Self {
        Self {
            trigger,
            name: trigger.default_name().to_owned(),
            words: Vec::new(),
            allow: Vec::new(),
            presets: if trigger == Trigger::Preset { PRESETS.iter().map(|(id, _)| *id).collect() } else { Vec::new() },
            mention_limit: 20,
            block: true,
            alert: None,
            timeout: None,
        }
    }

    /// What's wrong with it, if Discord would refuse it.
    pub fn problem(&self) -> Option<&'static str> {
        if self.name.trim().is_empty() {
            return Some("Give the rule a name.");
        }
        if matches!(self.trigger, Trigger::Keyword | Trigger::Profile) && self.words.is_empty() {
            return Some("Add at least one word.");
        }
        if self.trigger == Trigger::Preset && self.presets.is_empty() {
            return Some("Pick at least one list.");
        }
        if !self.block && self.alert.is_none() && self.timeout.is_none() {
            return Some("Pick at least one response.");
        }
        None
    }

    /// The JSON Discord takes to make or change a rule like this.
    pub fn body(&self, enabled: bool) -> Value {
        let mut metadata = json!({});
        match self.trigger {
            Trigger::Keyword | Trigger::Profile => metadata = json!({"keyword_filter": self.words, "allow_list": self.allow}),
            Trigger::Preset => metadata = json!({"presets": self.presets, "allow_list": self.allow}),
            Trigger::MentionSpam => metadata = json!({"mention_total_limit": self.mention_limit}),
            _ => {}
        }
        let mut actions = Vec::new();
        if self.block {
            actions.push(json!({"type": if self.trigger == Trigger::Profile { 4 } else { 1 }, "metadata": {}}));
        }
        if let Some(channel) = &self.alert {
            actions.push(json!({"type": 2, "metadata": {"channel_id": channel}}));
        }
        if let (Some(seconds), true) = (self.timeout, self.trigger.can_time_out()) {
            actions.push(json!({"type": 3, "metadata": {"duration_seconds": seconds}}));
        }
        json!({
            "name": self.name.trim(),
            "event_type": if self.trigger == Trigger::Profile { 2 } else { 1 },
            "trigger_type": self.trigger.number(),
            "trigger_metadata": metadata,
            "actions": actions,
            "enabled": enabled,
        })
    }
}

/// Words typed as a list: split on commas and new lines, trimmed, without repeats.
pub fn word_list(text: &str) -> Vec<String> {
    let mut words: Vec<String> = Vec::new();
    for word in text.split([',', '\n']).map(str::trim).filter(|word| !word.is_empty()) {
        if !words.iter().any(|known| known.eq_ignore_ascii_case(word)) {
            words.push(word.to_owned());
        }
    }
    words
}

pub fn rules(api: &Arc<dyn Api>, guild: Id<GuildMarker>) -> ApiFuture<Vec<Rule>> {
    send_json(api, RawMethod::Get, format!("guilds/{guild}/auto-moderation/rules"), None, None)
}

pub fn create_rule(api: &Arc<dyn Api>, guild: Id<GuildMarker>, draft: &Draft) -> ApiFuture<Rule> {
    send_json(api, RawMethod::Post, format!("guilds/{guild}/auto-moderation/rules"), Some(draft.body(true)), None)
}

pub fn edit_rule(api: &Arc<dyn Api>, guild: Id<GuildMarker>, rule: &str, draft: &Draft, enabled: bool) -> ApiFuture<Rule> {
    let mut body = draft.body(enabled);
    // Discord doesn't let a rule's kind change.
    if let Some(body) = body.as_object_mut() {
        body.remove("trigger_type");
    }
    send_json(api, RawMethod::Patch, format!("guilds/{guild}/auto-moderation/rules/{rule}"), Some(body), None)
}

pub fn set_enabled(api: &Arc<dyn Api>, guild: Id<GuildMarker>, rule: &str, enabled: bool) -> ApiFuture<Rule> {
    send_json(api, RawMethod::Patch, format!("guilds/{guild}/auto-moderation/rules/{rule}"), Some(json!({"enabled": enabled})), None)
}

pub fn delete_rule(api: &Arc<dyn Api>, guild: Id<GuildMarker>, rule: &str) -> ApiFuture<()> {
    send_empty(api, RawMethod::Delete, format!("guilds/{guild}/auto-moderation/rules/{rule}"), None, None)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_word_lists() {
        assert_eq!(word_list("cat, dog\nCat,, *bird* "), vec!["cat", "dog", "*bird*"]);
    }

    #[test]
    fn round_trips_rules() {
        let mut draft = Draft::new(Trigger::Keyword);
        draft.words = vec!["spoon".into()];
        draft.alert = Some("5".into());
        draft.timeout = Some(300);
        let mut body = draft.body(true);
        body["id"] = json!("9");
        let rule: Rule = serde_json::from_value(body).unwrap();
        assert_eq!(rule.draft(), draft);
        assert_eq!(rule.responses(|_| Some("mod-log".into())), "Block message · Alert #mod-log · Time out for 5 minutes");
        assert_eq!(Draft::new(Trigger::Spam).body(true)["actions"].as_array().unwrap().len(), 1);
        assert_eq!(Draft::new(Trigger::Keyword).problem(), Some("Add at least one word."));
    }
}
