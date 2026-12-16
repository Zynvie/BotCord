//! Server templates and paused invites: a snapshot of the server others can
//! start theirs from, and Discord's safety switch that stops new joins and
//! DMs for a while.

use std::sync::Arc;

use serde::Deserialize;
use serde_json::{Value, json};
use twilight_model::id::{Id, marker::GuildMarker};

use crate::server_settings::{send_empty, send_json};
use crate::session::{Api, ApiFuture, RawMethod};

/// A server template, read loosely.
#[derive(Debug, Clone, Deserialize, PartialEq)]
pub struct Template {
    pub code: String,
    pub name: String,
    #[serde(default)]
    pub description: Option<String>,
    #[serde(default)]
    pub usage_count: u64,
    #[serde(default)]
    pub updated_at: Option<String>,
    /// Whether the server changed since the last sync.
    #[serde(default)]
    pub is_dirty: Option<bool>,
}

impl Template {
    pub fn link(&self) -> String {
        format!("https://discord.new/{}", self.code)
    }
}

pub const NAME_MAX: usize = 100;
pub const DESCRIPTION_MAX: usize = 120;

pub fn templates(api: &Arc<dyn Api>, guild: Id<GuildMarker>) -> ApiFuture<Vec<Template>> {
    send_json(api, RawMethod::Get, format!("guilds/{guild}/templates"), None, None)
}

pub fn create_template(api: &Arc<dyn Api>, guild: Id<GuildMarker>, name: &str, description: &str) -> ApiFuture<Template> {
    send_json(api, RawMethod::Post, format!("guilds/{guild}/templates"), Some(json!({ "name": name, "description": description })), None)
}

/// Updates the template to how the server is now.
pub fn sync_template(api: &Arc<dyn Api>, guild: Id<GuildMarker>, code: &str) -> ApiFuture<Template> {
    send_json(api, RawMethod::Put, format!("guilds/{guild}/templates/{code}"), None, None)
}

pub fn edit_template(api: &Arc<dyn Api>, guild: Id<GuildMarker>, code: &str, name: &str, description: &str) -> ApiFuture<Template> {
    send_json(api, RawMethod::Patch, format!("guilds/{guild}/templates/{code}"), Some(json!({ "name": name, "description": description })), None)
}

pub fn delete_template(api: &Arc<dyn Api>, guild: Id<GuildMarker>, code: &str) -> ApiFuture<()> {
    send_empty(api, RawMethod::Delete, format!("guilds/{guild}/templates/{code}"), None, None)
}

/// What's paused in a server, and until when.
#[derive(Debug, Clone, Default, Deserialize, PartialEq)]
pub struct Incidents {
    #[serde(default)]
    pub invites_disabled_until: Option<String>,
    #[serde(default)]
    pub dms_disabled_until: Option<String>,
}

impl Incidents {
    /// When invites come back, if they're paused now.
    pub fn invites_paused(&self) -> Option<jiff::Timestamp> {
        still_paused(self.invites_disabled_until.as_deref())
    }

    /// When DMs come back, if they're paused now.
    pub fn dms_paused(&self) -> Option<jiff::Timestamp> {
        still_paused(self.dms_disabled_until.as_deref())
    }
}

fn still_paused(until: Option<&str>) -> Option<jiff::Timestamp> {
    until?.parse::<jiff::Timestamp>().ok().filter(|until| *until > jiff::Timestamp::now())
}

/// Longest a pause can be, in hours.
pub const PAUSE_MAX_HOURS: i64 = 24;
/// Pause lengths Discord offers, in hours.
pub const PAUSE_HOURS: &[(i64, &str)] = &[(1, "1 hour"), (3, "3 hours"), (6, "6 hours"), (12, "12 hours"), (24, "24 hours")];

/// Reads what's paused from the server itself.
pub fn incidents(api: &Arc<dyn Api>, guild: Id<GuildMarker>) -> ApiFuture<Incidents> {
    let call: ApiFuture<Value> = send_json(api, RawMethod::Get, format!("guilds/{guild}"), None, None);
    Box::pin(async move {
        let mut guild = call.await?;
        Ok(serde_json::from_value(guild["incidents_data"].take()).unwrap_or_default())
    })
}

/// The time `hours` from now, as Discord wants it.
pub fn hours_from_now(hours: i64) -> String {
    let until = jiff::Timestamp::now() + jiff::SignedDuration::from_hours(hours.clamp(1, PAUSE_MAX_HOURS));
    until.strftime("%Y-%m-%dT%H:%M:%S%.6f+00:00").to_string()
}

/// Pauses or unpauses invites and DMs. Both are sent: None turns one back on.
pub fn set_incidents(api: &Arc<dyn Api>, guild: Id<GuildMarker>, invites_until: Option<String>, dms_until: Option<String>) -> ApiFuture<Incidents> {
    send_json(
        api,
        RawMethod::Put,
        format!("guilds/{guild}/incident-actions"),
        Some(json!({ "invites_disabled_until": invites_until, "dms_disabled_until": dms_until })),
        None,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_pauses() {
        let later = hours_from_now(2);
        let incidents = Incidents { invites_disabled_until: Some(later), dms_disabled_until: Some("2020-01-01T00:00:00+00:00".into()) };
        assert!(incidents.invites_paused().is_some());
        assert!(incidents.dms_paused().is_none());
        assert!(Incidents::default().invites_paused().is_none());
    }

    #[test]
    fn reads_templates() {
        let template: Template = serde_json::from_str(r#"{"code":"abc","name":"T","description":null,"usage_count":3,"is_dirty":true}"#).unwrap();
        assert_eq!(template.link(), "https://discord.new/abc");
        assert_eq!(template.is_dirty, Some(true));
    }
}
