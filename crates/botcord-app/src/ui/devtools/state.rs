//! The State tab, for looking into the cache, and the Performance tab.

use std::{
    collections::VecDeque,
    time::{Duration, Instant},
};

use botcord_core::{devtools::recorder, session::Cache};
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use serde::Serialize;
use twilight_model::id::Id;

use super::{first_lines, mono, small_button};
use crate::{session::SessionModel, theme::ActiveColors};

/// Everything the cache holds under these IDs, as titled JSON. Two IDs can
/// also be a server and a user, for a membership.
pub fn lookup(cache: &Cache, ids: &[u64]) -> Vec<(String, String)> {
    fn json<T: Serialize>(value: &T) -> String {
        serde_json::to_string_pretty(value)
            .unwrap_or_else(|error| format!("Couldn't show this: {error}"))
    }

    let mut found = Vec::new();
    for &raw in ids {
        if raw == 0 {
            continue;
        }
        let id = raw;
        if let Some(guild) = cache.guild(Id::new(id)) {
            found.push((format!("Server {id}"), json(&*guild)));
        }
        if let Some(channel) = cache.channel(Id::new(id)) {
            found.push((format!("Channel {id}"), json(&*channel)));
        }
        if let Some(user) = cache.user(Id::new(id)) {
            found.push((format!("User {id}"), json(&*user)));
            if let Some(guilds) = cache.user_guilds(Id::new(id)) {
                let guilds: Vec<String> = guilds.iter().map(ToString::to_string).collect();
                found.push((format!("Servers user {id} is cached in"), json(&guilds)));
            }
        }
        if let Some(role) = cache.role(Id::new(id)) {
            found.push((
                format!("Role {id} in server {}", role.guild_id()),
                json(role.resource()),
            ));
        }
        if let Some(message) = cache.message(Id::new(id)) {
            found.push((format!("Message {id}"), json(&*message)));
        }
        if let Some(emoji) = cache.emoji(Id::new(id)) {
            found.push((
                format!("Emoji {id} in server {}", emoji.guild_id()),
                json(emoji.resource()),
            ));
        }
        if let Some(sticker) = cache.sticker(Id::new(id)) {
            found.push((
                format!("Sticker {id} in server {}", sticker.guild_id()),
                json(sticker.resource()),
            ));
        }
    }
    if let [guild, user] = ids
        && *guild != 0
        && *user != 0
    {
        let (guild, user) = (Id::new(*guild), Id::new(*user));
        if let Some(member) = cache.member(guild, user) {
            found.push((format!("Member {user} of server {guild}"), json(&*member)));
        }
        if let Some(presence) = cache.presence(guild, user) {
            found.push((
                format!("Presence of {user} in server {guild}"),
                json(&*presence),
            ));
        }
        if let Some(voice) = cache.voice_state(user, guild) {
            found.push((
                format!("Voice state of {user} in server {guild}"),
                json(&*voice),
            ));
        }
    }
    found
}

/// What the cache holds, by kind.
fn cache_counts(cache: &Cache) -> Vec<(&'static str, usize)> {
    let stats = cache.stats();
    vec![
        ("Servers", stats.guilds()),
        ("Unavailable servers", stats.unavailable_guilds()),
        ("Channels", stats.channels()),
        ("Roles", stats.roles()),
        ("Members", stats.members()),
        ("Users", stats.users()),
        ("Presences", stats.presences()),
        ("Emojis", stats.emojis()),
        ("Voice states", stats.voice_states()),
    ]
}

pub struct StateTab {
    session: Entity<SessionModel>,
    input: Entity<InputState>,
    results: Option<Result<Vec<(String, String)>, String>>,
    _subscription: Subscription,
}

impl StateTab {
    pub fn new(session: Entity<SessionModel>, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let input = cx.new(|cx| {
            InputState::new(window, cx).placeholder(
                "IDs to look up: a server, channel, user, role or message, or a server and a user",
            )
        });
        let subscription = cx.subscribe(&input, |this, _, event: &InputEvent, cx| {
            if let InputEvent::PressEnter { .. } = event {
                this.look_up(cx);
            }
        });
        Self {
            session,
            input,
            results: None,
            _subscription: subscription,
        }
    }

    fn look_up(&mut self, cx: &mut Context<Self>) {
        let text = self.input.read(cx).value();
        let ids: Result<Vec<u64>, _> = text
            .split(|ch: char| ch.is_whitespace() || ch == ',')
            .filter(|word| !word.is_empty())
            .map(str::parse)
            .collect();
        self.results = Some(match (ids, self.session.read(cx).cache()) {
            (Ok(ids), Some(cache)) if !ids.is_empty() => {
                let found = lookup(cache, &ids);
                if found.is_empty() {
                    Err("The cache has nothing with those IDs.".into())
                } else {
                    Ok(found)
                }
            }
            (Ok(_), None) => Err("Not logged in.".into()),
            _ => Err("Type one or two IDs, made of digits only.".into()),
        });
        cx.notify();
    }
}

impl Render for StateTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let counts = self
            .session
            .read(cx)
            .cache()
            .map(|cache| cache_counts(cache))
            .unwrap_or_default();
        let font = mono(cx);

        let results = match &self.results {
            None => div()
                .text_size(px(13.))
                .text_color(c.text_muted)
                .child(
                    "Copy an ID from a profile or the Gateway tab, paste it here and press Enter.",
                )
                .into_any_element(),
            Some(Err(error)) => div()
                .text_size(px(13.))
                .text_color(c.danger)
                .child(error.clone())
                .into_any_element(),
            Some(Ok(found)) => div()
                .flex()
                .flex_col()
                .gap(px(16.))
                .children(found.iter().enumerate().map(|(ix, (title, json))| {
                    let copy = json.clone();
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .child(
                            div()
                                .flex()
                                .items_center()
                                .justify_between()
                                .child(
                                    div()
                                        .text_size(px(14.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .child(title.clone()),
                                )
                                .child(small_button(("state-copy", ix), "Copy", cx).on_click(
                                    move |_, _, cx| {
                                        cx.write_to_clipboard(ClipboardItem::new_string(
                                            copy.clone(),
                                        ))
                                    },
                                )),
                        )
                        .child(
                            div()
                                .p(px(10.))
                                .rounded(px(6.))
                                .bg(c.sidebar)
                                .font_family(font.clone())
                                .text_size(px(12.5))
                                .line_height(px(18.))
                                .child(first_lines(json, 2000)),
                        )
                }))
                .into_any_element(),
        };

        div()
            .id("state-tab")
            .size_full()
            .overflow_y_scroll()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(
                div().flex().flex_wrap().gap(px(8.)).children(
                    counts
                        .into_iter()
                        .map(|(name, count)| stat_card(name, count.to_string(), None, cx)),
                ),
            )
            .child(Input::new(&self.input).cleanable(true))
            .child(results)
    }
}

fn stat_card(
    name: &'static str,
    value: String,
    note: Option<String>,
    cx: &App,
) -> impl IntoElement {
    let c = cx.colors();
    div()
        .w(px(168.))
        .px(px(12.))
        .py(px(10.))
        .rounded(px(8.))
        .bg(c.sidebar)
        .border_1()
        .border_color(c.border)
        .flex()
        .flex_col()
        .gap(px(2.))
        .child(
            div()
                .text_size(px(12.))
                .text_color(c.text_muted)
                .child(name),
        )
        .child(
            div()
                .text_size(px(20.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(value),
        )
        .when_some(note, |this, note| {
            this.child(
                div()
                    .text_size(px(11.))
                    .text_color(c.text_muted)
                    .child(note),
            )
        })
}

/// One reading of the counters, for working out rates.
struct Sample {
    at: Instant,
    received: u64,
    received_bytes: u64,
}

pub struct PerformanceTab {
    session: Entity<SessionModel>,
    samples: VecDeque<Sample>,
    memory: Option<usize>,
}

impl PerformanceTab {
    pub fn new(session: Entity<SessionModel>) -> Self {
        Self {
            session,
            samples: VecDeque::new(),
            memory: None,
        }
    }

    /// Called about once a second.
    pub fn tick(&mut self, cx: &mut Context<Self>) {
        let stats = recorder().snapshot().stats().clone();
        if self.samples.len() == 10 {
            self.samples.pop_front();
        }
        self.samples.push_back(Sample {
            at: Instant::now(),
            received: stats.received,
            received_bytes: stats.received_bytes,
        });
        self.memory = memory_stats::memory_stats().map(|usage| usage.physical_mem);
        cx.notify();
    }

    /// Events and bytes a second over the last few seconds.
    fn rates(&self) -> Option<(f64, f64)> {
        let (first, last) = (self.samples.front()?, self.samples.back()?);
        let seconds = last.at.duration_since(first.at).as_secs_f64();
        (seconds > 0.5).then(|| {
            (
                (last.received - first.received) as f64 / seconds,
                (last.received_bytes - first.received_bytes) as f64 / seconds,
            )
        })
    }
}

impl Render for PerformanceTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let snapshot = recorder().snapshot();
        let stats = snapshot.stats().clone();
        let kept = (
            snapshot.console().len(),
            snapshot.gateway().len(),
            snapshot.api().len(),
        );
        drop(snapshot);

        let (rate, byte_rate) = self.rates().unwrap_or_default();
        let average = (stats.api_calls > 0).then(|| stats.api_time / stats.api_calls as u32);
        let connected = stats
            .connected_since
            .map(|since| duration_text(since.elapsed()));
        let cache = self
            .session
            .read(cx)
            .cache()
            .map(|cache| cache_counts(cache))
            .unwrap_or_default();

        let section = |title: &'static str| {
            div()
                .mt(px(8.))
                .text_size(px(12.))
                .font_weight(FontWeight::BOLD)
                .text_color(c.text_muted)
                .child(title.to_uppercase())
        };
        let row = |cards: Vec<AnyElement>| div().flex().flex_wrap().gap(px(8.)).children(cards);

        div()
            .id("performance-tab")
            .size_full()
            .overflow_y_scroll()
            .p(px(16.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(section("Gateway"))
            .child(row(vec![
                stat_card(
                    "Latency",
                    stats
                        .latency
                        .map(|latency| format!("{} ms", latency.as_millis()))
                        .unwrap_or_else(|| "—".into()),
                    Some("Heartbeat round trip".into()),
                    cx,
                )
                .into_any_element(),
                stat_card(
                    "Connected for",
                    connected.unwrap_or_else(|| "—".into()),
                    None,
                    cx,
                )
                .into_any_element(),
                stat_card(
                    "Reconnects",
                    stats.connections.saturating_sub(1).to_string(),
                    Some(format!("{} connections", stats.connections)),
                    cx,
                )
                .into_any_element(),
                stat_card(
                    "Events a second",
                    format!("{rate:.1}"),
                    Some(format!("{}/s", bytes_text(byte_rate))),
                    cx,
                )
                .into_any_element(),
                stat_card(
                    "Received",
                    stats.received.to_string(),
                    Some(bytes_text(stats.received_bytes as f64)),
                    cx,
                )
                .into_any_element(),
                stat_card(
                    "Sent",
                    stats.sent.to_string(),
                    Some("Commands from BotCord".into()),
                    cx,
                )
                .into_any_element(),
            ]))
            .child(section("REST"))
            .child(row(vec![
                stat_card("Requests", stats.api_calls.to_string(), None, cx).into_any_element(),
                stat_card("Failed", stats.api_errors.to_string(), None, cx).into_any_element(),
                stat_card(
                    "Average time",
                    average
                        .map(|average| format!("{} ms", average.as_millis()))
                        .unwrap_or_else(|| "—".into()),
                    None,
                    cx,
                )
                .into_any_element(),
            ]))
            .child(section("App"))
            .child(row(vec![
                stat_card(
                    "Memory",
                    self.memory
                        .map(|bytes| bytes_text(bytes as f64))
                        .unwrap_or_else(|| "—".into()),
                    Some("Resident, the whole app".into()),
                    cx,
                )
                .into_any_element(),
                stat_card(
                    "DevTools keeps",
                    format!("{}", kept.0 + kept.1 + kept.2),
                    Some(format!(
                        "{} lines, {} events, {} requests",
                        kept.0, kept.1, kept.2
                    )),
                    cx,
                )
                .into_any_element(),
            ]))
            .child(section("Cache"))
            .child(row(cache
                .into_iter()
                .map(|(name, count)| {
                    stat_card(name, count.to_string(), None, cx).into_any_element()
                })
                .collect()))
            .child(
                div()
                    .mt(px(8.))
                    .text_size(px(12.))
                    .text_color(c.text_muted)
                    .child("Counts start when developer mode is turned on."),
            )
    }
}

fn bytes_text(bytes: f64) -> String {
    if bytes < 1024. {
        format!("{bytes:.0} B")
    } else if bytes < 1024. * 1024. {
        format!("{:.1} KB", bytes / 1024.)
    } else if bytes < 1024. * 1024. * 1024. {
        format!("{:.1} MB", bytes / (1024. * 1024.))
    } else {
        format!("{:.2} GB", bytes / (1024. * 1024. * 1024.))
    }
}

fn duration_text(duration: Duration) -> String {
    let seconds = duration.as_secs();
    match seconds {
        0..60 => format!("{seconds}s"),
        60..3600 => format!("{}m {}s", seconds / 60, seconds % 60),
        _ => format!("{}h {}m", seconds / 3600, seconds / 60 % 60),
    }
}
