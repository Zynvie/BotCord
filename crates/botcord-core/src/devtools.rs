//! What DevTools shows: logs, raw gateway traffic and REST calls, kept in
//! bounded buffers. Nothing is recorded unless developer mode turns the
//! recorder on, and the bot token is scrubbed from everything kept.

use std::{
    collections::VecDeque,
    sync::{
        LazyLock, Mutex, MutexGuard,
        atomic::{AtomicBool, AtomicU64, Ordering},
    },
    time::{Duration, Instant},
};

use jiff::Timestamp;

/// How many of each kind of entry are kept; the oldest go first.
const MAX_LOGS: usize = 3000;
const MAX_GATEWAY: usize = 3000;
const MAX_API: usize = 1000;
/// Payloads and bodies longer than this are cut short.
const MAX_PAYLOAD: usize = 256 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Error,
    Warn,
    Info,
    Debug,
    Trace,
}

impl Level {
    pub fn name(self) -> &'static str {
        match self {
            Self::Error => "ERROR",
            Self::Warn => "WARN",
            Self::Info => "INFO",
            Self::Debug => "DEBUG",
            Self::Trace => "TRACE",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ConsoleKind {
    Log { level: Level, target: String },
    /// A command typed into the console.
    Input,
    /// What a command answered.
    Output { ok: bool },
    /// Help, or a question like "press Enter again".
    Hint,
}

/// A line in the console: a log, or a command and its answer.
#[derive(Debug, Clone)]
pub struct ConsoleEntry {
    pub id: u64,
    pub at: Timestamp,
    pub kind: ConsoleKind,
    pub text: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    /// From Discord.
    Received,
    /// From BotCord.
    Sent,
}

#[derive(Debug, Clone)]
pub struct GatewayEntry {
    pub id: u64,
    pub at: Timestamp,
    pub direction: Direction,
    pub op: Option<u8>,
    /// The dispatch event's name, like `MESSAGE_CREATE`.
    pub name: Option<String>,
    pub seq: Option<u64>,
    /// The size before any cutting short.
    pub size: usize,
    pub json: String,
}

impl GatewayEntry {
    /// What the payload is, like `MESSAGE_CREATE` or `Heartbeat ACK`.
    pub fn label(&self) -> String {
        if let Some(name) = &self.name {
            return name.clone();
        }
        match self.op {
            Some(op) => op_name(op).to_owned(),
            None => "Unknown".to_owned(),
        }
    }
}

pub fn op_name(op: u8) -> &'static str {
    match op {
        0 => "Dispatch",
        1 => "Heartbeat",
        2 => "Identify",
        3 => "Presence Update",
        4 => "Voice State Update",
        6 => "Resume",
        7 => "Reconnect",
        8 => "Request Guild Members",
        9 => "Invalid Session",
        10 => "Hello",
        11 => "Heartbeat ACK",
        31 => "Request Soundboard Sounds",
        _ => "Unknown",
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ApiSource {
    /// Something BotCord did, like loading messages.
    App,
    /// A request typed into the console.
    Console,
}

#[derive(Debug, Clone)]
pub struct ApiEntry {
    pub id: u64,
    pub at: Timestamp,
    pub source: ApiSource,
    pub method: String,
    pub path: String,
    /// `None` until it finishes, or when it never got an answer.
    pub status: Option<u16>,
    pub duration: Option<Duration>,
    pub request_body: Option<String>,
    pub response_body: Option<String>,
    pub error: Option<String>,
}

impl ApiEntry {
    pub fn pending(&self) -> bool {
        self.duration.is_none()
    }
}

/// Counters for the Performance tab.
#[derive(Debug, Clone, Default)]
pub struct Stats {
    pub received: u64,
    pub received_bytes: u64,
    pub sent: u64,
    pub api_calls: u64,
    pub api_errors: u64,
    pub api_time: Duration,
    /// Gateway connections opened, counted by their Hello.
    pub connections: u64,
    pub latency: Option<Duration>,
    pub connected_since: Option<Instant>,
}

#[derive(Default)]
struct Buffers {
    console: VecDeque<ConsoleEntry>,
    gateway: VecDeque<GatewayEntry>,
    api: VecDeque<ApiEntry>,
    stats: Stats,
    /// Scrubbed from everything recorded.
    secrets: Vec<String>,
}

pub struct Recorder {
    enabled: AtomicBool,
    next_id: AtomicU64,
    /// Goes up with every change, so the UI knows when to redraw.
    version: AtomicU64,
    buffers: Mutex<Buffers>,
}

static RECORDER: LazyLock<Recorder> = LazyLock::new(|| Recorder {
    enabled: AtomicBool::new(false),
    next_id: AtomicU64::new(1),
    version: AtomicU64::new(0),
    buffers: Mutex::new(Buffers::default()),
});

/// The one recorder.
pub fn recorder() -> &'static Recorder {
    &RECORDER
}

/// A snapshot of what was recorded.
pub struct Snapshot<'a>(MutexGuard<'a, Buffers>);

impl Snapshot<'_> {
    pub fn console(&self) -> &VecDeque<ConsoleEntry> {
        &self.0.console
    }

    pub fn gateway(&self) -> &VecDeque<GatewayEntry> {
        &self.0.gateway
    }

    pub fn api(&self) -> &VecDeque<ApiEntry> {
        &self.0.api
    }

    pub fn stats(&self) -> &Stats {
        &self.0.stats
    }
}

impl Recorder {
    pub fn is_enabled(&self) -> bool {
        self.enabled.load(Ordering::Relaxed)
    }

    /// Turning it off forgets everything recorded.
    pub fn set_enabled(&self, enabled: bool) {
        if self.enabled.swap(enabled, Ordering::Relaxed) != enabled && !enabled {
            let mut buffers = self.lock();
            let secrets = std::mem::take(&mut buffers.secrets);
            *buffers = Buffers { secrets, ..Buffers::default() };
            self.changed();
        }
    }

    pub fn version(&self) -> u64 {
        self.version.load(Ordering::Relaxed)
    }

    pub fn snapshot(&self) -> Snapshot<'_> {
        Snapshot(self.lock())
    }

    /// Never records `secret`, even while turned off, so turning it on later
    /// is safe too.
    pub fn add_secret(&self, secret: &str) {
        if secret.len() >= 8 {
            let mut buffers = self.lock();
            if !buffers.secrets.iter().any(|known| known == secret) {
                buffers.secrets.push(secret.to_owned());
            }
        }
    }

    pub fn clear_console(&self) {
        self.lock().console.clear();
        self.changed();
    }

    pub fn clear_gateway(&self) {
        self.lock().gateway.clear();
        self.changed();
    }

    pub fn clear_api(&self) {
        self.lock().api.clear();
        self.changed();
    }

    pub fn log(&self, level: Level, target: &str, message: String) {
        self.console(ConsoleKind::Log { level, target: target.to_owned() }, message);
    }

    pub fn console(&self, kind: ConsoleKind, text: String) {
        if !self.is_enabled() {
            return;
        }
        let mut buffers = self.lock();
        let text = scrub(&buffers.secrets, text);
        let entry = ConsoleEntry { id: self.id(), at: Timestamp::now(), kind, text };
        push(&mut buffers.console, entry, MAX_LOGS);
        drop(buffers);
        self.changed();
    }

    /// A payload Discord sent, as it arrived.
    pub fn received(&self, json: &str, latency: Option<Duration>) {
        if !self.is_enabled() {
            return;
        }
        let header = Header::read(json);
        let mut buffers = self.lock();
        buffers.stats.received += 1;
        buffers.stats.received_bytes += json.len() as u64;
        buffers.stats.latency = latency.or(buffers.stats.latency);
        if header.op == Some(10) {
            buffers.stats.connections += 1;
            buffers.stats.connected_since = Some(Instant::now());
        }
        let entry = self.gateway_entry(&buffers.secrets, Direction::Received, header, json);
        push(&mut buffers.gateway, entry, MAX_GATEWAY);
        drop(buffers);
        self.changed();
    }

    /// A command BotCord sent on the gateway.
    pub fn sent(&self, json: &str) {
        if !self.is_enabled() {
            return;
        }
        let header = Header::read(json);
        let mut buffers = self.lock();
        buffers.stats.sent += 1;
        let entry = self.gateway_entry(&buffers.secrets, Direction::Sent, header, json);
        push(&mut buffers.gateway, entry, MAX_GATEWAY);
        drop(buffers);
        self.changed();
    }

    /// The connection closed; it may reconnect.
    pub fn disconnected(&self) {
        if self.is_enabled() {
            self.lock().stats.connected_since = None;
            self.changed();
        }
    }

    /// Records a request starting; finish it with [`Recorder::api_finished`].
    /// `None` while turned off.
    pub fn api_started(&self, source: ApiSource, method: &str, path: &str, body: Option<&str>) -> Option<u64> {
        if !self.is_enabled() {
            return None;
        }
        let id = self.id();
        let mut buffers = self.lock();
        let entry = ApiEntry {
            id,
            at: Timestamp::now(),
            source,
            method: method.to_owned(),
            path: scrub(&buffers.secrets, path.to_owned()),
            status: None,
            duration: None,
            request_body: body.map(|body| scrub(&buffers.secrets, cut(body))),
            response_body: None,
            error: None,
        };
        push(&mut buffers.api, entry, MAX_API);
        drop(buffers);
        self.changed();
        Some(id)
    }

    pub fn api_finished(
        &self,
        id: Option<u64>,
        duration: Duration,
        status: Option<u16>,
        response_body: Option<&str>,
        error: Option<&str>,
    ) {
        let Some(id) = id else { return };
        let mut buffers = self.lock();
        buffers.stats.api_calls += 1;
        buffers.stats.api_time += duration;
        if error.is_some() || status.is_some_and(|status| status >= 400) {
            buffers.stats.api_errors += 1;
        }
        let response_body = response_body.map(|body| scrub(&buffers.secrets, cut(body)));
        let error = error.map(|error| scrub(&buffers.secrets, error.to_owned()));
        if let Some(entry) = buffers.api.iter_mut().rev().find(|entry| entry.id == id) {
            entry.duration = Some(duration);
            entry.status = status;
            entry.response_body = response_body;
            entry.error = error;
        }
        drop(buffers);
        self.changed();
    }

    fn gateway_entry(&self, secrets: &[String], direction: Direction, header: Header, json: &str) -> GatewayEntry {
        GatewayEntry {
            id: self.id(),
            at: Timestamp::now(),
            direction,
            op: header.op,
            name: header.name,
            seq: header.seq,
            size: json.len(),
            json: scrub(secrets, cut(json)),
        }
    }

    fn id(&self) -> u64 {
        self.next_id.fetch_add(1, Ordering::Relaxed)
    }

    fn changed(&self) {
        self.version.fetch_add(1, Ordering::Relaxed);
    }

    fn lock(&self) -> MutexGuard<'_, Buffers> {
        self.buffers.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
    }
}

fn push<T>(buffer: &mut VecDeque<T>, entry: T, max: usize) {
    if buffer.len() == max {
        buffer.pop_front();
    }
    buffer.push_back(entry);
}

fn cut(text: &str) -> String {
    if text.len() <= MAX_PAYLOAD {
        return text.to_owned();
    }
    let mut end = MAX_PAYLOAD;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    format!("{}… ({} more bytes)", &text[..end], text.len() - end)
}

fn scrub(secrets: &[String], mut text: String) -> String {
    for secret in secrets {
        if text.contains(secret.as_str()) {
            text = text.replace(secret.as_str(), "[token hidden]");
        }
    }
    hide_tokens(&text)
}

const HIDDEN: &str = "[token hidden]";

/// Hides tokens that come before they could be known: any JSON `"token"`
/// value, like a webhook's in a list of them, and the token in a
/// `webhooks/{id}/{token}` path.
fn hide_tokens(text: &str) -> String {
    if !text.contains("token") && !text.contains("webhooks/") {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    loop {
        let key = rest.find("\"token\"");
        let path = rest.find("webhooks/");
        let Some(at) = [key, path].into_iter().flatten().min() else { break };
        if Some(at) == key {
            // "token" : "…"
            let after = at + "\"token\"".len();
            let value = rest[after..].trim_start();
            let skipped = rest.len() - after - value.len();
            if let Some(value) = value.strip_prefix(':').map(str::trim_start).and_then(|value| value.strip_prefix('"')) {
                let start = rest.len() - value.len();
                let end = value.find('"').map_or(rest.len(), |end| start + end);
                out.push_str(&rest[..start]);
                out.push_str(HIDDEN);
                rest = &rest[end..];
            } else {
                out.push_str(&rest[..after + skipped]);
                rest = &rest[after + skipped..];
            }
        } else {
            // webhooks/{id}/{token}
            let after = at + "webhooks/".len();
            let digits = rest[after..].bytes().take_while(u8::is_ascii_digit).count();
            let slash = after + digits;
            if digits > 0 && rest[slash..].starts_with('/') {
                let start = slash + 1;
                let len = rest[start..].find(|c: char| matches!(c, '/' | '?' | '"' | '#') || c.is_whitespace()).unwrap_or(rest.len() - start);
                out.push_str(&rest[..start]);
                if len > 0 {
                    out.push_str(HIDDEN);
                }
                rest = &rest[start + len..];
            } else {
                out.push_str(&rest[..slash]);
                rest = &rest[slash..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// The parts of a gateway payload shown in the list, read without parsing
/// the whole thing.
#[derive(Default)]
struct Header {
    op: Option<u8>,
    name: Option<String>,
    seq: Option<u64>,
}

impl Header {
    fn read(json: &str) -> Self {
        #[derive(serde::Deserialize)]
        struct Raw<'a> {
            op: Option<u8>,
            #[serde(borrow)]
            t: Option<&'a str>,
            s: Option<u64>,
        }
        // Serde skips `d` without building it.
        match serde_json::from_str::<Raw>(json) {
            Ok(raw) => Self { op: raw.op, name: raw.t.map(str::to_owned), seq: raw.s },
            Err(_) => Self::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh() -> Recorder {
        Recorder {
            enabled: AtomicBool::new(true),
            next_id: AtomicU64::new(1),
            version: AtomicU64::new(0),
            buffers: Mutex::new(Buffers::default()),
        }
    }

    #[test]
    fn reads_headers_and_scrubs_the_token() {
        let recorder = fresh();
        recorder.add_secret("secret.token.value");
        recorder.received(r#"{"op":0,"t":"MESSAGE_CREATE","s":42,"d":{"content":"secret.token.value"}}"#, None);
        recorder.received(r#"{"op":11,"t":null,"s":null,"d":null}"#, Some(Duration::from_millis(40)));

        let snapshot = recorder.snapshot();
        let entries: Vec<_> = snapshot.gateway().iter().collect();
        assert_eq!(entries[0].label(), "MESSAGE_CREATE");
        assert_eq!(entries[0].seq, Some(42));
        assert!(!entries[0].json.contains("secret.token.value"));
        assert_eq!(entries[1].label(), "Heartbeat ACK");
        assert_eq!(snapshot.stats().latency, Some(Duration::from_millis(40)));
    }

    #[test]
    fn records_nothing_while_off_and_forgets_when_turned_off() {
        let recorder = fresh();
        recorder.log(Level::Info, "test", "kept".into());
        recorder.set_enabled(false);
        recorder.log(Level::Info, "test", "dropped".into());
        assert!(recorder.api_started(ApiSource::App, "GET", "users/@me", None).is_none());
        assert!(recorder.snapshot().console().is_empty());
    }

    #[test]
    fn keeps_only_the_newest() {
        let recorder = fresh();
        for i in 0..MAX_LOGS + 5 {
            recorder.log(Level::Info, "test", i.to_string());
        }
        let snapshot = recorder.snapshot();
        assert_eq!(snapshot.console().len(), MAX_LOGS);
        assert_eq!(snapshot.console().front().unwrap().text, "5");
    }

    #[test]
    fn cuts_long_payloads_on_a_char_boundary() {
        let long = "é".repeat(MAX_PAYLOAD);
        let cut = cut(&long);
        assert!(cut.len() < long.len());
        assert!(cut.ends_with("more bytes)"));
    }

    #[test]
    fn hides_webhook_tokens() {
        assert_eq!(hide_tokens(r#"[{"id":"1","token": "abc.def"},{"token":"x"}]"#), r#"[{"id":"1","token": "[token hidden]"},{"token":"[token hidden]"}]"#);
        assert_eq!(hide_tokens("webhooks/123/abcDEF?wait=true"), "webhooks/123/[token hidden]?wait=true");
        assert_eq!(hide_tokens("webhooks/123/abc/messages/9"), "webhooks/123/[token hidden]/messages/9");
        assert_eq!(hide_tokens("webhooks/123"), "webhooks/123");
        assert_eq!(hide_tokens("guilds/1/webhooks"), "guilds/1/webhooks");
        assert_eq!(hide_tokens(r#"{"tokens": 3, "token": null}"#), r#"{"tokens": 3, "token": null}"#);
    }
}
