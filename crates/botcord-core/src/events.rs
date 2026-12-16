//! A server's scheduled events: listing them with how many are interested,
//! creating and changing them, starting, ending and canceling them, and who
//! is interested.
//!
//! Times here are Unix seconds. The cache keeps the events up to date from
//! the gateway, so lists come from there; Discord only gives interested
//! counts when asked, through the API.

use std::sync::Arc;

use jiff::{Timestamp, Zoned, civil, tz::TimeZone};
use serde_json::{Value, json};
use twilight_model::{
    guild::{
        Permissions,
        scheduled_event::{
            EntityType, GuildScheduledEvent, GuildScheduledEventUser, Status,
            recurrence_rule::{RecurrenceRule, RecurrenceRuleFrequency},
        },
    },
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, ScheduledEventMarker, UserMarker},
    },
};

use crate::server_settings::{data_uri, send_empty, send_json};
use crate::session::{Api, ApiFuture, Cache, RawMethod};

/// Longest name and description Discord takes.
pub const NAME_MAX: usize = 100;
pub const DESCRIPTION_MAX: usize = 1000;
/// Cover images over this size are refused.
pub const IMAGE_MAX_BYTES: usize = 10 * 1024 * 1024;

pub fn start(event: &GuildScheduledEvent) -> i64 {
    event.scheduled_start_time.as_secs()
}

pub fn end(event: &GuildScheduledEvent) -> Option<i64> {
    event.scheduled_end_time.map(|time| time.as_secs())
}

/// Where it happens, when it's somewhere else than a channel.
pub fn location(event: &GuildScheduledEvent) -> Option<&str> {
    event.entity_metadata.as_ref().and_then(|metadata| metadata.location.as_deref())
}

pub fn cover_url(event: &GuildScheduledEvent, size: u32) -> Option<String> {
    event.image.map(|hash| format!("https://cdn.discordapp.com/guild-events/{}/{hash}.png?size={size}", event.id))
}

/// The link Discord shares for an event.
pub fn link(guild: Id<GuildMarker>, event: Id<ScheduledEventMarker>) -> String {
    format!("https://discord.com/events/{guild}/{event}")
}

/// A server's events that haven't ended, live ones first, then soonest.
pub fn upcoming(cache: &Cache, guild: Id<GuildMarker>) -> Vec<GuildScheduledEvent> {
    let Some(ids) = cache.scheduled_events(guild) else { return Vec::new() };
    let mut events: Vec<GuildScheduledEvent> = ids
        .iter()
        .filter_map(|id| cache.scheduled_event(*id).map(|event| event.resource().clone()))
        .filter(|event| matches!(event.status, Status::Scheduled | Status::Active))
        .collect();
    events.sort_by_key(|event| (event.status != Status::Active, start(event), event.id));
    events
}

/// Whether `viewer` may make events: in a channel, for stage and voice ones.
pub fn can_create(cache: &Cache, guild: Id<GuildMarker>, channel: Option<Id<ChannelMarker>>, viewer: Id<UserMarker>) -> bool {
    permissions(cache, guild, channel, viewer).intersects(Permissions::CREATE_EVENTS | Permissions::MANAGE_EVENTS)
}

/// Whether `viewer` may change, start, end, cancel or delete an event: any
/// with Manage Events, or its own with Create Events.
pub fn can_manage(cache: &Cache, event: &GuildScheduledEvent, viewer: Id<UserMarker>) -> bool {
    let permissions = permissions(cache, event.guild_id, event.channel_id, viewer);
    permissions.contains(Permissions::MANAGE_EVENTS) || (event.creator_id == Some(viewer) && permissions.contains(Permissions::CREATE_EVENTS))
}

fn permissions(cache: &Cache, guild: Id<GuildMarker>, channel: Option<Id<ChannelMarker>>, viewer: Id<UserMarker>) -> Permissions {
    match channel {
        Some(channel) => cache.permissions().in_channel(viewer, channel).ok(),
        None => cache.permissions().root(viewer, guild).ok(),
    }
    .unwrap_or(Permissions::empty())
}

/// What an event is made or changed to.
#[derive(Debug, Clone, PartialEq)]
pub struct Draft {
    pub name: String,
    pub description: String,
    pub kind: EntityType,
    /// For stage and voice events.
    pub channel: Option<Id<ChannelMarker>>,
    /// For events somewhere else.
    pub location: String,
    pub start: i64,
    pub end: Option<i64>,
    /// A new cover: its bytes and file name, or `None` to remove it.
    /// Left out, it stays as it is.
    pub image: Option<Option<(Vec<u8>, String)>>,
    pub repeat: Repeat,
}

/// How often an event happens again, as Discord's event form offers it.
/// Discord only takes these few shapes of recurrence rule, each worked
/// out from the start.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Repeat {
    #[default]
    Never,
    Weekly,
    OtherWeek,
    /// On the same weekday of the month, like the second Tuesday.
    Monthly,
    Yearly,
    Weekdays,
    /// A rule Discord made some other way, left as it is.
    Other,
}

/// The choices the form shows, in Discord's order.
pub const REPEATS: [Repeat; 6] = [Repeat::Never, Repeat::Weekly, Repeat::OtherWeek, Repeat::Monthly, Repeat::Yearly, Repeat::Weekdays];

const NTH: [&str; 5] = ["first", "second", "third", "fourth", "fifth"];

impl Repeat {
    /// The rule's words for an event starting at `start`: "Weekly on
    /// Wednesday", "Monthly on the fourth Wednesday".
    pub fn label(self, start: i64, tz: &TimeZone) -> String {
        let at = zoned(start, tz);
        let day = at.strftime("%A");
        match self {
            Repeat::Never => "Does not repeat".into(),
            Repeat::Weekly => format!("Weekly on {day}"),
            Repeat::OtherWeek => format!("Every other {day}"),
            Repeat::Monthly => format!("Monthly on the {} {day}", NTH[(at.day() as usize - 1) / 7]),
            Repeat::Yearly => format!("Annually on {}", at.strftime("%B %-d")),
            Repeat::Weekdays => "Every weekday (Monday to Friday)".into(),
            Repeat::Other => "Repeats".into(),
        }
    }

    /// What an event's rule is.
    pub fn of(rule: Option<&RecurrenceRule>) -> Self {
        let Some(rule) = rule else { return Repeat::Never };
        let days = rule.by_weekday.as_ref().map_or(0, Vec::len);
        match (rule.frequency, rule.interval) {
            (RecurrenceRuleFrequency::Weekly, 1) if days <= 1 => Repeat::Weekly,
            (RecurrenceRuleFrequency::Weekly, 2) if days <= 1 => Repeat::OtherWeek,
            (RecurrenceRuleFrequency::Monthly, 1) if rule.by_n_weekday.is_some() => Repeat::Monthly,
            (RecurrenceRuleFrequency::Yearly, 1) => Repeat::Yearly,
            (RecurrenceRuleFrequency::Daily, 1) if days == 5 => Repeat::Weekdays,
            _ => Repeat::Other,
        }
    }

    /// The recurrence rule Discord takes for it. Discord reads the rule
    /// against the start in UTC, so the days come from that.
    fn rule(self, start: i64) -> Value {
        let at = zoned(start, &TimeZone::UTC);
        let weekday = at.weekday().to_monday_zero_offset();
        let mut rule = json!({"start": iso(start), "interval": 1});
        match self {
            Repeat::Never | Repeat::Other => return Value::Null,
            Repeat::Weekly => (rule["frequency"], rule["by_weekday"]) = (json!(2), json!([weekday])),
            Repeat::OtherWeek => (rule["frequency"], rule["by_weekday"], rule["interval"]) = (json!(2), json!([weekday]), json!(2)),
            Repeat::Monthly => (rule["frequency"], rule["by_n_weekday"]) = (json!(1), json!([{"n": (at.day() - 1) / 7 + 1, "day": weekday}])),
            Repeat::Yearly => (rule["frequency"], rule["by_month"], rule["by_month_day"]) = (json!(0), json!([at.month()]), json!([at.day()])),
            Repeat::Weekdays => (rule["frequency"], rule["by_weekday"]) = (json!(3), json!([0, 1, 2, 3, 4])),
        }
        rule
    }
}

impl Draft {
    /// What's wrong with it, if anything, at `now`. Only new events and
    /// changed start times have to be in the future.
    pub fn problem(&self, now: i64, check_start: bool) -> Option<String> {
        let name = self.name.trim();
        if name.is_empty() {
            return Some("Give the event a topic.".into());
        }
        if name.chars().count() > NAME_MAX {
            return Some(format!("The topic can be at most {NAME_MAX} characters."));
        }
        if self.description.chars().count() > DESCRIPTION_MAX {
            return Some(format!("The description can be at most {DESCRIPTION_MAX} characters."));
        }
        match self.kind {
            EntityType::External if self.location.trim().is_empty() => return Some("Say where the event is.".into()),
            EntityType::External if self.location.chars().count() > NAME_MAX => return Some(format!("The location can be at most {NAME_MAX} characters.")),
            EntityType::External if self.end.is_none() => return Some("Events somewhere else need an end time.".into()),
            EntityType::StageInstance | EntityType::Voice if self.channel.is_none() => return Some("Pick a channel.".into()),
            _ => {}
        }
        if check_start && self.start <= now {
            return Some("The start time has to be in the future.".into());
        }
        if self.end.is_some_and(|end| end <= self.start) {
            return Some("The end time has to be after the start.".into());
        }
        if let Some(Some((bytes, _))) = &self.image
            && bytes.len() > IMAGE_MAX_BYTES
        {
            return Some("Cover images can be at most 10 MB.".into());
        }
        None
    }

    fn body(&self, new: bool) -> Value {
        let external = self.kind == EntityType::External;
        let mut body = json!({
            "name": self.name.trim(),
            "description": self.description.trim(),
            "entity_type": u8::from(self.kind),
            "channel_id": if external { Value::Null } else { json!(self.channel.map(|channel| channel.to_string())) },
            "entity_metadata": if external { json!({"location": self.location.trim()}) } else { Value::Null },
            "scheduled_start_time": iso(self.start),
            "scheduled_end_time": self.end.map_or(Value::Null, |end| json!(iso(end))),
        });
        if new {
            body["privacy_level"] = json!(2);
            // A new event without these leaves them out.
            for key in ["channel_id", "entity_metadata", "scheduled_end_time"] {
                if body[key].is_null() {
                    body.as_object_mut().map(|body| body.remove(key));
                }
            }
        }
        match self.repeat {
            Repeat::Other => {}
            Repeat::Never if new => {}
            repeat => body["recurrence_rule"] = repeat.rule(self.start),
        }
        match &self.image {
            Some(Some((bytes, file))) => body["image"] = json!(data_uri(bytes, file)),
            Some(None) if !new => body["image"] = Value::Null,
            _ => {}
        }
        body
    }

    /// The form for an event that exists, to change it.
    pub fn of(event: &GuildScheduledEvent) -> Self {
        Self {
            name: event.name.clone(),
            description: event.description.clone().unwrap_or_default(),
            kind: event.entity_type,
            channel: event.channel_id,
            location: location(event).unwrap_or_default().to_owned(),
            start: start(event),
            end: end(event),
            image: None,
            repeat: Repeat::of(event.recurrence_rule.as_ref()),
        }
    }
}

/// A time as Discord writes them, which twilight reads back too.
fn iso(seconds: i64) -> String {
    Timestamp::from_second(seconds).unwrap_or(Timestamp::UNIX_EPOCH).strftime("%Y-%m-%dT%H:%M:%S+00:00").to_string()
}

fn path(guild: Id<GuildMarker>) -> String {
    format!("guilds/{guild}/scheduled-events")
}

/// The server's events, with how many are interested in each.
pub fn list(api: &Arc<dyn Api>, guild: Id<GuildMarker>) -> ApiFuture<Vec<GuildScheduledEvent>> {
    send_json(api, RawMethod::Get, format!("{}?with_user_count=true", path(guild)), None, None)
}

pub fn create(api: &Arc<dyn Api>, guild: Id<GuildMarker>, draft: &Draft) -> ApiFuture<GuildScheduledEvent> {
    send_json(api, RawMethod::Post, path(guild), Some(draft.body(true)), None)
}

pub fn edit(api: &Arc<dyn Api>, guild: Id<GuildMarker>, event: Id<ScheduledEventMarker>, draft: &Draft) -> ApiFuture<GuildScheduledEvent> {
    send_json(api, RawMethod::Patch, format!("{}/{event}", path(guild)), Some(draft.body(false)), None)
}

/// Starts, ends or cancels an event.
pub fn set_status(api: &Arc<dyn Api>, guild: Id<GuildMarker>, event: Id<ScheduledEventMarker>, status: Status) -> ApiFuture<GuildScheduledEvent> {
    send_json(api, RawMethod::Patch, format!("{}/{event}", path(guild)), Some(json!({"status": u8::from(status)})), None)
}

pub fn delete(api: &Arc<dyn Api>, guild: Id<GuildMarker>, event: Id<ScheduledEventMarker>) -> ApiFuture<()> {
    send_empty(api, RawMethod::Delete, format!("{}/{event}", path(guild)), None, None)
}

/// Who is interested: up to the first hundred.
pub fn interested(api: &Arc<dyn Api>, guild: Id<GuildMarker>, event: Id<ScheduledEventMarker>) -> ApiFuture<Vec<GuildScheduledEventUser>> {
    send_json(api, RawMethod::Get, format!("{}/{event}/users?limit=100&with_member=true", path(guild)), None, None)
}

fn zoned(seconds: i64, tz: &TimeZone) -> Zoned {
    Timestamp::from_second(seconds).unwrap_or(Timestamp::UNIX_EPOCH).to_zoned(tz.clone())
}

/// When it starts, as Discord's event cards put it: "Today at 8:00 PM",
/// "Tomorrow at 8:00 PM", "Sat, Dec 20 at 8:00 PM", with the year when
/// it isn't this one.
pub fn format_when(seconds: i64, now: i64, tz: &TimeZone) -> String {
    let at = zoned(seconds, tz);
    let today = zoned(now, tz).date();
    let time = at.strftime("%-I:%M %p");
    if at.date() == today {
        format!("Today at {time}")
    } else if today.tomorrow().ok() == Some(at.date()) {
        format!("Tomorrow at {time}")
    } else if at.date().year() == today.year() {
        format!("{} at {time}", at.strftime("%a, %b %-d"))
    } else {
        format!("{} at {time}", at.strftime("%a, %b %-d, %Y"))
    }
}

/// How long until it starts, for soon ones: "Starts in 25 minutes".
pub fn format_starts_in(seconds: i64, now: i64) -> Option<String> {
    let minutes = (seconds - now + 59) / 60;
    match minutes {
        ..=0 => Some("Starting soon".into()),
        1 => Some("Starts in 1 minute".into()),
        2..60 => Some(format!("Starts in {minutes} minutes")),
        _ => None,
    }
}

/// A time as the form's date and time boxes show it: "2026-12-20" and "20:00".
pub fn local_parts(seconds: i64, tz: &TimeZone) -> (String, String) {
    let at = zoned(seconds, tz);
    (at.strftime("%Y-%m-%d").to_string(), at.strftime("%H:%M").to_string())
}

/// Reads the form's date and time boxes. The date is YYYY-MM-DD; the time
/// 20:00, 8:00 PM or 8pm.
pub fn parse_local(date: &str, time: &str, tz: &TimeZone) -> Result<i64, String> {
    let day: civil::Date = date.trim().parse().map_err(|_| format!("\"{}\" isn't a date like 2026-12-20.", date.trim()))?;
    let (hour, minute) = parse_time(time).ok_or_else(|| format!("\"{}\" isn't a time like 20:00 or 8:00 PM.", time.trim()))?;
    let at = day.at(hour, minute, 0, 0).to_zoned(tz.clone()).map_err(|error| error.to_string())?;
    Ok(at.timestamp().as_second())
}

fn parse_time(time: &str) -> Option<(i8, i8)> {
    let text = time.trim().to_ascii_lowercase().replace(' ', "");
    let (text, half) = match text.strip_suffix("pm").map(|rest| (rest, Some(true))).or_else(|| text.strip_suffix("am").map(|rest| (rest, Some(false)))) {
        Some((rest, half)) => (rest.to_owned(), half),
        None => (text, None),
    };
    let (hour, minute) = match text.split_once(':') {
        Some((hour, minute)) if minute.len() == 2 => (hour.parse::<i8>().ok()?, minute.parse::<i8>().ok()?),
        None if half.is_some() => (text.parse::<i8>().ok()?, 0),
        _ => return None,
    };
    let hour = match half {
        Some(pm) if (1..=12).contains(&hour) => hour % 12 + if pm { 12 } else { 0 },
        Some(_) => return None,
        None => hour,
    };
    ((0..24).contains(&hour) && (0..60).contains(&minute)).then_some((hour, minute))
}

/// Where a new event starts: the next full hour, at least half an hour off.
pub fn default_start(now: i64) -> i64 {
    (now + 30 * 60) / 3600 * 3600 + 3600
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> Draft {
        Draft {
            name: "Movie night".into(),
            description: String::new(),
            kind: EntityType::External,
            channel: None,
            location: "The park".into(),
            start: 2000,
            end: Some(5000),
            image: None,
            repeat: Repeat::Never,
        }
    }

    #[test]
    fn builds_repeats() {
        let tz = TimeZone::UTC;
        let start = parse_local("2026-12-20", "20:00", &tz).unwrap();
        assert_eq!(Repeat::Weekly.label(start, &tz), "Weekly on Sunday");
        assert_eq!(Repeat::Monthly.label(start, &tz), "Monthly on the third Sunday");
        assert_eq!(Repeat::Yearly.label(start, &tz), "Annually on December 20");
        assert_eq!(Repeat::Weekly.rule(start)["by_weekday"], json!([6]));
        assert_eq!(Repeat::OtherWeek.rule(start)["interval"], 2);
        assert_eq!(Repeat::Monthly.rule(start)["by_n_weekday"], json!([{"n": 3, "day": 6}]));
        assert_eq!(Repeat::Yearly.rule(start)["by_month_day"], json!([20]));
        assert_eq!(Repeat::Weekdays.rule(start)["frequency"], 3);
        let draft = Draft { start, repeat: Repeat::Weekly, ..draft() };
        assert_eq!(draft.body(true)["recurrence_rule"]["frequency"], 2);
        assert!(Draft { repeat: Repeat::Never, ..draft.clone() }.body(true).get("recurrence_rule").is_none());
        assert_eq!(Draft { repeat: Repeat::Never, ..draft.clone() }.body(false)["recurrence_rule"], Value::Null);
        let rule: RecurrenceRule = serde_json::from_value(draft.body(true)["recurrence_rule"].clone()).unwrap();
        assert_eq!(Repeat::of(Some(&rule)), Repeat::Weekly);
    }

    #[test]
    fn checks_drafts() {
        assert_eq!(draft().problem(1000, true), None);
        assert!(draft().problem(3000, true).is_some());
        assert_eq!(draft().problem(3000, false), None);
        assert!(Draft { end: None, ..draft() }.problem(1000, true).is_some());
        assert!(Draft { end: Some(1500), ..draft() }.problem(1000, true).is_some());
        assert!(Draft { kind: EntityType::Voice, ..draft() }.problem(1000, true).is_some());
        assert_eq!(Draft { kind: EntityType::Voice, channel: Some(Id::new(5)), end: None, ..draft() }.problem(1000, true), None);
        assert!(Draft { name: " ".into(), ..draft() }.problem(1000, true).is_some());
    }

    #[test]
    fn builds_bodies() {
        let body = draft().body(true);
        assert_eq!(body["entity_type"], 3);
        assert_eq!(body["privacy_level"], 2);
        assert_eq!(body["entity_metadata"]["location"], "The park");
        assert_eq!(body["scheduled_start_time"], "1970-01-01T00:33:20+00:00");
        assert!(body.get("channel_id").is_none());
        let voice = Draft { kind: EntityType::Voice, channel: Some(Id::new(5)), end: None, image: Some(None), ..draft() };
        let body = voice.body(false);
        assert_eq!(body["channel_id"], "5");
        assert_eq!(body["entity_metadata"], Value::Null);
        assert_eq!(body["scheduled_end_time"], Value::Null);
        assert_eq!(body["image"], Value::Null);
        assert!(body.get("privacy_level").is_none());
    }

    #[test]
    fn reads_times() {
        let tz = TimeZone::UTC;
        let at = parse_local("2026-12-20", "20:00", &tz).unwrap();
        assert_eq!(parse_local("2026-12-20", "8:00 PM", &tz), Ok(at));
        assert_eq!(parse_local("2026-12-20", "8pm", &tz), Ok(at));
        assert_eq!(parse_local("2026-12-20", "12am", &tz), Ok(at - 20 * 3600));
        assert!(parse_local("2026-12-20", "25:00", &tz).is_err());
        assert!(parse_local("tomorrow", "20:00", &tz).is_err());
        assert_eq!(local_parts(at, &tz), ("2026-12-20".into(), "20:00".into()));
        assert_eq!(format_when(at, at - 3600, &tz), "Today at 8:00 PM");
        assert_eq!(format_when(at, at - 86_400, &tz), "Tomorrow at 8:00 PM");
        assert_eq!(format_when(at, at - 5 * 86_400, &tz), "Sun, Dec 20 at 8:00 PM");
        assert_eq!(format_when(at, at + 400 * 86_400, &tz), "Sun, Dec 20, 2026 at 8:00 PM");
        assert_eq!(format_starts_in(at, at - 25 * 60), Some("Starts in 25 minutes".into()));
        assert_eq!(format_starts_in(at, at - 3 * 3600), None);
        assert_eq!(default_start(3600 * 10 + 60), 3600 * 11);
        assert_eq!(default_start(3600 * 10 + 1900), 3600 * 12);
    }
}
