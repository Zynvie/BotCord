//! The audit log and the ban list. Entries are read loosely, since Discord
//! keeps adding kinds of changes, and turned into lines a person can read:
//! "Kerem banned spammer_99", with what changed under it.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::Value;
use twilight_model::{
    guild::{Ban, Permissions},
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, RoleMarker, UserMarker},
    },
    user::User,
};

use crate::server_settings::{all_role_permissions, send_empty, send_json};
use crate::session::{Api, ApiFuture, RawMethod};

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct AuditPage {
    #[serde(default)]
    pub audit_log_entries: Vec<AuditEntry>,
    #[serde(default)]
    pub users: Vec<User>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct AuditEntry {
    pub id: String,
    pub action_type: u16,
    pub user_id: Option<String>,
    pub target_id: Option<String>,
    #[serde(default)]
    pub changes: Vec<Change>,
    pub reason: Option<String>,
    pub options: Option<Value>,
}

#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Change {
    pub key: String,
    pub new_value: Option<Value>,
    pub old_value: Option<Value>,
}

/// Entries newest first, `before` the one given, by whom and of what kind.
pub fn fetch(api: &Arc<dyn Api>, guild: Id<GuildMarker>, user: Option<Id<UserMarker>>, action: Option<u16>, before: Option<&str>) -> ApiFuture<AuditPage> {
    let mut path = format!("guilds/{guild}/audit-logs?limit=50");
    if let Some(user) = user {
        path.push_str(&format!("&user_id={user}"));
    }
    if let Some(action) = action {
        path.push_str(&format!("&action_type={action}"));
    }
    if let Some(before) = before {
        path.push_str(&format!("&before={before}"));
    }
    send_json(api, RawMethod::Get, path, None, None)
}

/// Every ban, a thousand at a time.
pub fn bans(api: &Arc<dyn Api>, guild: Id<GuildMarker>) -> ApiFuture<Vec<Ban>> {
    let api = api.clone();
    Box::pin(async move {
        let mut all: Vec<Ban> = Vec::new();
        loop {
            let mut path = format!("guilds/{guild}/bans?limit=1000");
            if let Some(last) = all.last() {
                path.push_str(&format!("&after={}", last.user.id));
            }
            let page: Vec<Ban> = send_json(&api, RawMethod::Get, path, None, None).await?;
            let done = page.len() < 1000;
            all.extend(page);
            if done || all.len() >= 10_000 {
                return Ok(all);
            }
        }
    })
}

pub fn unban(api: &Arc<dyn Api>, guild: Id<GuildMarker>, user: Id<UserMarker>) -> ApiFuture<()> {
    send_empty(api, RawMethod::Delete, format!("guilds/{guild}/bans/{user}"), None, None)
}

/// What an entry was done to, for the UI to name and color.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    User(Id<UserMarker>),
    Role(Id<RoleMarker>),
    Channel(Id<ChannelMarker>),
    /// Something gone or with no ID, named from the entry itself.
    Named(String),
    None,
}

/// How the entry's icon is colored: something new, changed or removed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Create,
    Update,
    Delete,
}

/// "banned", "updated the role", ... and what to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    pub verb: &'static str,
    pub target: Target,
    /// What follows the target, like "for 10 minutes".
    pub tail: Option<String>,
    pub tone: Tone,
}

/// The kinds of entry the filter offers, by Discord's numbers.
pub const ACTIONS: &[(&str, u16)] = &[
    ("Update Server", 1),
    ("Create Channel", 10),
    ("Update Channel", 11),
    ("Delete Channel", 12),
    ("Update Channel Permissions", 14),
    ("Kick Member", 20),
    ("Ban Member", 22),
    ("Unban Member", 23),
    ("Update Member", 24),
    ("Update Member Roles", 25),
    ("Add Bot", 28),
    ("Create Role", 30),
    ("Update Role", 31),
    ("Delete Role", 32),
    ("Create Invite", 40),
    ("Delete Invite", 42),
    ("Create Webhook", 50),
    ("Delete Webhook", 52),
    ("Create Emoji", 60),
    ("Delete Emoji", 62),
    ("Delete Message", 72),
    ("Bulk Delete Messages", 73),
    ("Pin Message", 74),
    ("Unpin Message", 75),
    ("Create Sticker", 90),
    ("Delete Sticker", 92),
    ("Create Thread", 110),
    ("Delete Thread", 112),
    ("Create AutoMod Rule", 140),
    ("Delete AutoMod Rule", 142),
    ("AutoMod Blocked Message", 143),
];

fn id<T>(text: Option<&str>) -> Option<Id<T>> {
    text?.parse().ok().and_then(Id::new_checked)
}

impl AuditEntry {
    pub fn actor(&self) -> Option<Id<UserMarker>> {
        id(self.user_id.as_deref())
    }

    /// When it happened, from its ID, in milliseconds since 1970.
    pub fn time_ms(&self) -> Option<i64> {
        let id: u64 = self.id.parse().ok()?;
        Some(((id >> 22) + 1_420_070_400_000) as i64)
    }

    fn option(&self, key: &str) -> Option<String> {
        let value = self.options.as_ref()?.get(key)?;
        value.as_str().map(str::to_owned).or_else(|| value.as_u64().map(|n| n.to_string()))
    }

    /// The name something had, from its changes, for things now gone.
    fn named(&self) -> Option<String> {
        self.changes.iter().find(|change| change.key == "name").and_then(|change| change.new_value.as_ref().or(change.old_value.as_ref())).and_then(Value::as_str).map(str::to_owned)
    }

    pub fn line(&self) -> Line {
        let target_id = self.target_id.as_deref();
        let user = || id(target_id).map(Target::User).unwrap_or(Target::None);
        let role = || match self.action_type {
            32 => self.named().map(Target::Named).unwrap_or(Target::None),
            _ => id(target_id).map(Target::Role).unwrap_or(Target::None),
        };
        let channel = || match self.action_type {
            12 | 112 => self.named().map(|name| Target::Named(format!("#{name}"))).unwrap_or(Target::None),
            _ => id(target_id).map(Target::Channel).unwrap_or(Target::None),
        };
        let named = || self.named().map(Target::Named).unwrap_or(Target::None);
        let in_channel = || self.option("channel_id").and_then(|channel| id(Some(&channel))).map(|channel: Id<ChannelMarker>| format!("in <#{channel}>"));
        let line = |verb, target, tone| Line { verb, target, tail: None, tone };
        match self.action_type {
            1 => line("updated the server", Target::None, Tone::Update),
            10 => line("created the channel", channel(), Tone::Create),
            11 => line("updated the channel", channel(), Tone::Update),
            12 => line("deleted the channel", channel(), Tone::Delete),
            13..=15 => {
                let whom = match self.option("type").as_deref() {
                    Some("1") => self.option("id").and_then(|user| id(Some(&user))).map(Target::User),
                    _ => self.option("role_name").map(|name| Target::Named(name.trim_start_matches('@').to_owned())),
                }
                .unwrap_or(Target::None);
                let verb = match self.action_type {
                    13 => "added permission overrides for",
                    14 => "updated permission overrides for",
                    _ => "removed permission overrides for",
                };
                let tail = id(target_id).map(|channel: Id<ChannelMarker>| format!("in <#{channel}>"));
                Line { verb, target: whom, tail, tone: if self.action_type == 15 { Tone::Delete } else { Tone::Update } }
            }
            20 => line("kicked", user(), Tone::Delete),
            21 => Line {
                verb: "pruned",
                target: Target::Named(format!("{} members", self.option("members_removed").unwrap_or_else(|| "some".into()))),
                tail: self.option("delete_member_days").map(|days| format!("inactive for {days} days")),
                tone: Tone::Delete,
            },
            22 => line("banned", user(), Tone::Delete),
            23 => line("unbanned", user(), Tone::Create),
            24 => {
                let timeout = self.changes.iter().find(|change| change.key == "communication_disabled_until");
                match timeout {
                    Some(change) if change.new_value.as_ref().is_some_and(|value| !value.is_null()) => line("timed out", user(), Tone::Delete),
                    Some(_) => line("removed the timeout of", user(), Tone::Create),
                    None => line("updated", user(), Tone::Update),
                }
            }
            25 => line("updated the roles of", user(), Tone::Update),
            26 => Line { verb: "moved", target: Target::Named(format!("{} members", self.option("count").unwrap_or_else(|| "some".into()))), tail: in_channel(), tone: Tone::Update },
            27 => Line { verb: "disconnected", target: Target::Named(format!("{} members", self.option("count").unwrap_or_else(|| "some".into()))), tail: None, tone: Tone::Delete },
            28 => line("added the bot", user(), Tone::Create),
            30 => line("created the role", role(), Tone::Create),
            31 => line("updated the role", role(), Tone::Update),
            32 => line("deleted the role", role(), Tone::Delete),
            40 => line("created the invite", self.invite_code(), Tone::Create),
            41 => line("updated the invite", self.invite_code(), Tone::Update),
            42 => line("deleted the invite", self.invite_code(), Tone::Delete),
            50 => line("created the webhook", named(), Tone::Create),
            51 => line("updated the webhook", named(), Tone::Update),
            52 => line("deleted the webhook", named(), Tone::Delete),
            60 => line("added the emoji", named(), Tone::Create),
            61 => line("updated the emoji", named(), Tone::Update),
            62 => line("deleted the emoji", named(), Tone::Delete),
            72 => Line {
                verb: "deleted a message by",
                target: user(),
                tail: in_channel(),
                tone: Tone::Delete,
            },
            73 => Line { verb: "deleted", target: Target::Named(format!("{} messages", self.option("count").unwrap_or_else(|| "some".into()))), tail: id(target_id).map(|channel: Id<ChannelMarker>| format!("in <#{channel}>")), tone: Tone::Delete },
            74 => Line { verb: "pinned a message by", target: user(), tail: in_channel(), tone: Tone::Update },
            75 => Line { verb: "unpinned a message by", target: user(), tail: in_channel(), tone: Tone::Update },
            80 => line("added the integration", named(), Tone::Create),
            81 => line("updated the integration", named(), Tone::Update),
            82 => line("removed the integration", named(), Tone::Delete),
            90 => line("created the sticker", named(), Tone::Create),
            91 => line("updated the sticker", named(), Tone::Update),
            92 => line("deleted the sticker", named(), Tone::Delete),
            100 => line("created the event", named(), Tone::Create),
            101 => line("updated the event", named(), Tone::Update),
            102 => line("cancelled the event", named(), Tone::Delete),
            110 => line("created the thread", channel(), Tone::Create),
            111 => line("updated the thread", channel(), Tone::Update),
            112 => line("deleted the thread", channel(), Tone::Delete),
            121 => line("updated the permissions of a command", Target::None, Tone::Update),
            140 => line("created the AutoMod rule", named(), Tone::Create),
            141 => line("updated the AutoMod rule", named(), Tone::Update),
            142 => line("deleted the AutoMod rule", named(), Tone::Delete),
            143 => Line {
                verb: "had a message blocked by AutoMod rule",
                target: self.option("auto_moderation_rule_name").map(Target::Named).unwrap_or(Target::None),
                tail: in_channel(),
                tone: Tone::Delete,
            },
            144 => Line { verb: "had a message flagged by AutoMod rule", target: self.option("auto_moderation_rule_name").map(Target::Named).unwrap_or(Target::None), tail: in_channel(), tone: Tone::Update },
            145 => line("was timed out by AutoMod", Target::None, Tone::Delete),
            _ => line("did something Discord calls action", Target::Named(self.action_type.to_string()), Tone::Update),
        }
    }

    fn invite_code(&self) -> Target {
        self.changes
            .iter()
            .find(|change| change.key == "code")
            .and_then(|change| change.new_value.as_ref().or(change.old_value.as_ref()))
            .and_then(Value::as_str)
            .map(|code| Target::Named(code.to_owned()))
            .unwrap_or(Target::None)
    }

    /// What changed, one line each, for when the entry is opened.
    pub fn details(&self) -> Vec<Detail> {
        let mut lines = Vec::new();
        for change in &self.changes {
            change.describe(&mut lines);
        }
        lines
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sign {
    Added,
    Removed,
    Changed,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Detail {
    pub sign: Sign,
    pub text: String,
}

fn permissions(value: Option<&Value>) -> Permissions {
    let bits = value.and_then(|value| value.as_str().and_then(|text| text.parse().ok()).or_else(|| value.as_u64())).unwrap_or(0);
    Permissions::from_bits_truncate(bits)
}

fn permission_name(flag: Permissions) -> String {
    all_role_permissions().find(|info| info.flag == flag).map(|info| info.name.to_owned()).unwrap_or_else(|| format!("{flag:?}"))
}

/// A value as a person would write it.
fn plain(value: &Value) -> String {
    match value {
        Value::String(text) if text.is_empty() => "nothing".into(),
        Value::String(text) => text.clone(),
        Value::Bool(true) => "on".into(),
        Value::Bool(false) => "off".into(),
        Value::Null => "nothing".into(),
        other => other.to_string(),
    }
}

impl Change {
    fn describe(&self, lines: &mut Vec<Detail>) {
        let mut push = |sign, text: String| lines.push(Detail { sign, text });
        let key = self.key.as_str();
        match key {
            "permissions" | "allow" | "deny" => {
                let (old, new) = (permissions(self.old_value.as_ref()), permissions(self.new_value.as_ref()));
                let (granted, revoked) = match key {
                    "deny" => ("Denied", "Stopped denying"),
                    "allow" => ("Allowed", "Stopped allowing"),
                    _ => ("Added permission", "Removed permission"),
                };
                for flag in (new - old).iter() {
                    push(Sign::Added, format!("{granted} {}", permission_name(flag)));
                }
                for flag in (old - new).iter() {
                    push(Sign::Removed, format!("{revoked} {}", permission_name(flag)));
                }
            }
            "$add" | "$remove" => {
                for role in self.new_value.as_ref().and_then(Value::as_array).into_iter().flatten() {
                    let name = role["name"].as_str().unwrap_or("a role");
                    if key == "$add" {
                        push(Sign::Added, format!("Added the role {name}"));
                    } else {
                        push(Sign::Removed, format!("Removed the role {name}"));
                    }
                }
            }
            "color" => {
                let hex = |value: Option<&Value>| value.and_then(Value::as_u64).map(|color| crate::server_settings::color_hex(color as u32)).unwrap_or_else(|| "none".into());
                push(Sign::Changed, format!("Changed the color from {} to {}", hex(self.old_value.as_ref()), hex(self.new_value.as_ref())));
            }
            "communication_disabled_until" => match self.new_value.as_ref().and_then(Value::as_str) {
                Some(until) => push(Sign::Changed, format!("Timed out until {}", until.split('.').next().unwrap_or(until).replace('T', " "))),
                None => push(Sign::Changed, "Removed the timeout".into()),
            },
            // Ids and hashes say nothing to a person.
            "id" | "type" | "icon_hash" | "avatar_hash" | "splash_hash" | "banner_hash" | "permission_overwrites" | "position" | "flags" | "colors" => {}
            _ => {
                let name = key.replace('_', " ");
                match (&self.old_value, &self.new_value) {
                    (Some(old), Some(new)) if !old.is_null() && !new.is_null() => push(Sign::Changed, format!("Changed the {name} from {} to {}", plain(old), plain(new))),
                    (_, Some(new)) if !new.is_null() => push(Sign::Added, format!("Set the {name} to {}", plain(new))),
                    (Some(old), _) if !old.is_null() => push(Sign::Removed, format!("Removed the {name} ({})", plain(old))),
                    _ => {}
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(value: Value) -> AuditEntry {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn reads_bans_and_timeouts() {
        let ban = entry(json!({"id": "1300000000000000000", "action_type": 22, "user_id": "4", "target_id": "99", "reason": "spam", "changes": []}));
        assert_eq!(ban.line(), Line { verb: "banned", target: Target::User(Id::new(99)), tail: None, tone: Tone::Delete });
        assert_eq!(ban.actor(), Some(Id::new(4)));
        let timeout = entry(json!({"id": "1", "action_type": 24, "target_id": "5", "changes": [{"key": "communication_disabled_until", "new_value": "2026-12-14T22:00:00.000000+00:00"}]}));
        assert_eq!(timeout.line().verb, "timed out");
        assert_eq!(timeout.details()[0].text, "Timed out until 2026-12-14 22:00:00");
    }

    #[test]
    fn names_deleted_things_from_their_changes() {
        let gone = entry(json!({"id": "1", "action_type": 32, "target_id": "7", "changes": [{"key": "name", "old_value": "Muted"}, {"key": "id", "old_value": "7"}]}));
        assert_eq!(gone.line().target, Target::Named("Muted".into()));
        assert_eq!(gone.details(), [Detail { sign: Sign::Removed, text: "Removed the name (Muted)".into() }]);
    }

    #[test]
    fn spells_out_permission_and_role_changes() {
        let role = entry(json!({"id": "1", "action_type": 31, "target_id": "7", "changes": [
            {"key": "permissions", "old_value": "131072", "new_value": "8192"},
            {"key": "color", "old_value": 3447003, "new_value": 15105570},
        ]}));
        let text: Vec<String> = role.details().into_iter().map(|detail| detail.text).collect();
        assert_eq!(text, ["Added permission Manage Messages", "Removed permission Mention @everyone, @here, and All Roles", "Changed the color from #3498DB to #E67E22"]);
        let roles = entry(json!({"id": "1", "action_type": 25, "target_id": "5", "changes": [{"key": "$add", "new_value": [{"id": "9", "name": "Muted"}]}]}));
        assert_eq!(roles.details()[0].text, "Added the role Muted");
    }

    #[test]
    fn reads_override_entries() {
        let overrides = entry(json!({"id": "1", "action_type": 14, "target_id": "21", "options": {"type": "0", "id": "12", "role_name": "Muted"}, "changes": []}));
        let line = overrides.line();
        assert_eq!(line.target, Target::Named("Muted".into()));
        assert_eq!(line.tail.as_deref(), Some("in <#21>"));
    }

    #[test]
    fn keeps_unknown_changes_readable() {
        let page: AuditPage = serde_json::from_value(json!({"audit_log_entries": [{"id": "1", "action_type": 999, "changes": [{"key": "brand_new", "new_value": {"x": 1}}]}], "users": []})).unwrap();
        assert_eq!(page.audit_log_entries[0].details()[0].text, "Set the brand new to {\"x\":1}");
    }

    #[test]
    fn dates_entries_from_their_ids() {
        let entry = entry(json!({"id": "175928847299117063", "action_type": 1}));
        assert_eq!(entry.time_ms(), Some(1_462_015_105_796));
    }
}
