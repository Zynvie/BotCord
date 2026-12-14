//! The bot's own status and activity, which bots can only set through the
//! gateway. Kept per account in `accounts.toml` so it comes back on the next
//! connection.

use serde::{Deserialize, Serialize};
use twilight_model::{
    gateway::{
        payload::outgoing::{UpdatePresence, update_presence::UpdatePresencePayload},
        presence::{Activity, ActivityType, MinimalActivity, Status},
    },
    gateway::OpCode,
};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct BotPresence {
    pub status: PresenceStatus,
    pub activity: Option<BotActivity>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PresenceStatus {
    #[default]
    Online,
    Idle,
    DoNotDisturb,
    Invisible,
}

impl PresenceStatus {
    pub const ALL: [Self; 4] = [Self::Online, Self::Idle, Self::DoNotDisturb, Self::Invisible];

    pub fn label(self) -> &'static str {
        match self {
            Self::Online => "Online",
            Self::Idle => "Idle",
            Self::DoNotDisturb => "Do Not Disturb",
            Self::Invisible => "Invisible",
        }
    }

    /// What Discord's menu says under each one.
    pub fn hint(self) -> Option<&'static str> {
        match self {
            Self::DoNotDisturb => Some("People see the bot as busy"),
            Self::Invisible => Some("The bot shows as offline but keeps working"),
            _ => None,
        }
    }

    pub fn twilight(self) -> Status {
        match self {
            Self::Online => Status::Online,
            Self::Idle => Status::Idle,
            Self::DoNotDisturb => Status::DoNotDisturb,
            Self::Invisible => Status::Invisible,
        }
    }

    /// How others see it: invisible looks offline.
    pub fn seen_as(self) -> Status {
        match self {
            Self::Invisible => Status::Offline,
            other => other.twilight(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct BotActivity {
    pub kind: ActivityKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ActivityKind {
    /// Just text, like a person's custom status.
    #[default]
    Custom,
    Playing,
    Listening,
    Watching,
    Competing,
}

impl ActivityKind {
    pub const ALL: [Self; 5] = [Self::Custom, Self::Playing, Self::Listening, Self::Watching, Self::Competing];

    /// The menu's name for it.
    pub fn label(self) -> &'static str {
        match self {
            Self::Custom => "Custom Status",
            Self::Playing => "Playing",
            Self::Listening => "Listening to",
            Self::Watching => "Watching",
            Self::Competing => "Competing in",
        }
    }

    fn twilight(self) -> ActivityType {
        match self {
            Self::Custom => ActivityType::Custom,
            Self::Playing => ActivityType::Playing,
            Self::Listening => ActivityType::Listening,
            Self::Watching => ActivityType::Watching,
            Self::Competing => ActivityType::Competing,
        }
    }
}

impl BotActivity {
    /// How it reads on a profile, such as "Playing Minecraft".
    pub fn describe(&self) -> String {
        match self.kind {
            ActivityKind::Custom => self.text.clone(),
            kind => format!("{} {}", kind.label(), self.text),
        }
    }

    pub fn twilight(&self) -> Activity {
        let mut activity: Activity = MinimalActivity { kind: self.kind.twilight(), name: self.text.clone(), url: None }.into();
        if self.kind == ActivityKind::Custom {
            // Discord shows a custom status's state; its name is ignored.
            activity.name = "Custom Status".into();
            activity.state = Some(self.text.clone());
        }
        activity
    }
}

impl BotPresence {
    pub fn activities(&self) -> Vec<Activity> {
        self.activity.iter().filter(|activity| !activity.text.trim().is_empty()).map(BotActivity::twilight).collect()
    }

    /// What goes in IDENTIFY, so the bot comes online as set.
    pub fn payload(&self) -> UpdatePresencePayload {
        // Built by hand: `new` won't take an empty list, which Discord does.
        UpdatePresencePayload { activities: self.activities(), afk: false, since: None, status: self.status.twilight() }
    }

    /// The command that changes it while connected.
    pub fn command(&self) -> UpdatePresence {
        UpdatePresence { d: self.payload(), op: OpCode::PresenceUpdate }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn custom_status_uses_state() {
        let presence = BotPresence {
            status: PresenceStatus::Idle,
            activity: Some(BotActivity { kind: ActivityKind::Custom, text: "fixing bugs".into() }),
        };
        let json = serde_json::to_value(presence.command()).unwrap();
        assert_eq!(json["op"], 3);
        assert_eq!(json["d"]["status"], "idle");
        assert_eq!(json["d"]["activities"][0]["type"], 4);
        assert_eq!(json["d"]["activities"][0]["state"], "fixing bugs");

        let playing = BotActivity { kind: ActivityKind::Playing, text: "Minecraft".into() };
        assert_eq!(playing.describe(), "Playing Minecraft");
        assert_eq!(playing.twilight().name, "Minecraft");

        // An empty activity isn't sent at all.
        let empty = BotPresence { activity: Some(BotActivity { kind: ActivityKind::Playing, text: " ".into() }), ..Default::default() };
        assert!(empty.activities().is_empty());
    }
}
