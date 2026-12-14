//! A logged-in bot. Networking runs on a background tokio runtime, so the UI
//! only ever sees [`SessionEvent`]s arriving on a channel.

use std::sync::LazyLock;

use tokio::{runtime::Runtime, sync::mpsc, task::JoinHandle};
use twilight_gateway::{Event, EventTypeFlags, Intents, Shard, ShardId, StreamExt as _};
use twilight_http::{Client, error::ErrorType};
use twilight_model::{gateway::CloseCode, user::CurrentUser};

/// Members and message content are privileged: they must be turned on for the
/// bot in the Discord Developer Portal.
pub const INTENTS: Intents = Intents::GUILDS
    .union(Intents::GUILD_MEMBERS)
    .union(Intents::GUILD_MESSAGES)
    .union(Intents::MESSAGE_CONTENT);

static RUNTIME: LazyLock<Runtime> = LazyLock::new(|| {
    // rustls needs a crypto provider picked before the first TLS connection.
    // ring builds everywhere without extra tools; it is deprecated only for
    // lacking post-quantum key exchange.
    #[allow(deprecated)]
    let _ = rustls::crypto::ring::default_provider().install_default();
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .thread_name("botcord-net")
        .enable_all()
        .build()
        .expect("failed to start the network runtime")
});

/// The runtime all of BotCord's networking runs on.
pub fn runtime() -> &'static Runtime {
    &RUNTIME
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BotUser {
    pub id: u64,
    pub name: String,
    pub avatar: Option<String>,
}

impl From<&CurrentUser> for BotUser {
    fn from(user: &CurrentUser) -> Self {
        Self {
            id: user.id.get(),
            name: user.global_name.clone().unwrap_or_else(|| user.name.clone()),
            avatar: user.avatar.map(|hash| hash.to_string()),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum LoginError {
    #[error("That token isn't valid. Copy it again from the Bot page in the Discord Developer Portal.")]
    InvalidToken,
    #[error(
        "The bot is missing privileged intents. Turn on Server Members Intent and Message Content Intent on the Bot page in the Discord Developer Portal."
    )]
    MissingIntents,
    #[error("Couldn't reach Discord: {0}")]
    Network(String),
    #[error("Discord closed the connection ({code}): {reason}")]
    Closed { code: u16, reason: String },
}

#[derive(Debug, Clone)]
pub enum SessionEvent {
    /// The gateway is connected and the bot is ready.
    Ready(BotUser),
    /// The connection ended for good; the user has to log in again.
    Failed(LoginError),
}

/// Accepts a token pasted with or without the `Bot ` prefix.
pub fn clean_token(token: &str) -> String {
    let token = token.trim();
    token.strip_prefix("Bot ").unwrap_or(token).trim().to_owned()
}

/// Checks a token against `/users/@me` and returns the bot it belongs to.
pub fn check_token(token: String) -> JoinHandle<Result<BotUser, LoginError>> {
    runtime().spawn(async move {
        let response = Client::new(token).current_user().await.map_err(|error| match error.kind() {
            ErrorType::Unauthorized => LoginError::InvalidToken,
            ErrorType::Response { status, .. } if status.get() == 401 => LoginError::InvalidToken,
            _ => LoginError::Network(error_chain(&error)),
        })?;
        let user = response
            .model()
            .await
            .map_err(|error| LoginError::Network(error_chain(&error)))?;
        Ok(BotUser::from(&user))
    })
}

/// An error and its causes, like "request failed: connection refused".
fn error_chain(error: &dyn std::error::Error) -> String {
    let mut text = error.to_string();
    let mut source = error.source();
    while let Some(cause) = source {
        text.push_str(": ");
        text.push_str(&cause.to_string());
        source = cause.source();
    }
    text
}

/// A running gateway connection. Dropping it disconnects.
pub struct Session {
    task: JoinHandle<()>,
}

impl Session {
    pub fn connect(token: String) -> (Self, mpsc::UnboundedReceiver<SessionEvent>) {
        let (events, receiver) = mpsc::unbounded_channel();
        let task = runtime().spawn(run_gateway(token, events));
        (Self { task }, receiver)
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
    }
}

async fn run_gateway(token: String, events: mpsc::UnboundedSender<SessionEvent>) {
    let mut shard = Shard::new(ShardId::ONE, token, INTENTS);

    while let Some(item) = shard.next_event(EventTypeFlags::READY).await {
        let event = match item {
            Ok(event) => event,
            Err(error) => {
                tracing::warn!(%error, "gateway error");
                continue;
            }
        };

        let sent = match event {
            Event::Ready(ready) => events.send(SessionEvent::Ready(BotUser::from(&ready.user))),
            Event::GatewayClose(Some(frame)) => match fatal_close(frame.code, &frame.reason) {
                Some(error) => {
                    let _ = events.send(SessionEvent::Failed(error));
                    return;
                }
                None => Ok(()),
            },
            _ => Ok(()),
        };

        if sent.is_err() {
            return;
        }
    }
}

/// The error for a close code Discord won't let us reconnect after.
fn fatal_close(code: u16, reason: &str) -> Option<LoginError> {
    let close_code = CloseCode::try_from(code).ok()?;
    if close_code.can_reconnect() {
        return None;
    }
    Some(match close_code {
        CloseCode::AuthenticationFailed => LoginError::InvalidToken,
        CloseCode::InvalidIntents | CloseCode::DisallowedIntents => LoginError::MissingIntents,
        _ => LoginError::Closed { code, reason: reason.to_owned() },
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleans_bot_prefix_and_whitespace() {
        assert_eq!(clean_token("  Bot abc.def  "), "abc.def");
        assert_eq!(clean_token("abc.def\n"), "abc.def");
    }

    #[test]
    fn maps_fatal_close_codes() {
        assert_eq!(fatal_close(4004, ""), Some(LoginError::InvalidToken));
        assert_eq!(fatal_close(4014, ""), Some(LoginError::MissingIntents));
        assert_eq!(fatal_close(4000, ""), None);
        assert_eq!(fatal_close(1000, ""), None);
    }
}

#[cfg(test)]
mod network_tests {
    use super::*;

    /// Talks to the real Discord API, so it only runs with `--ignored`.
    #[test]
    #[ignore]
    fn rejects_a_fake_token() {
        let result = runtime().block_on(check_token("not.a.real-token".into())).unwrap();
        assert_eq!(result, Err(LoginError::InvalidToken));
    }
}
