//! Desktop notifications for mentions and DMs. Clicking one brings the
//! window up on the message.

use std::{path::PathBuf, sync::Arc};

use botcord_core::{APP_ID, APP_NAME, notices::Notice};
use futures::{AsyncReadExt as _, StreamExt as _, channel::mpsc};
use gpui_kit::*;
use twilight_model::id::{
    Id,
    marker::{ChannelMarker, GuildMarker, MessageMarker},
};

use crate::session::SessionModel;

/// Where a notification leads.
#[derive(Clone, Copy, Debug)]
pub struct Target {
    pub guild: Option<Id<GuildMarker>>,
    pub channel: Id<ChannelMarker>,
    pub message: Id<MessageMarker>,
}

struct Clicks(mpsc::UnboundedSender<Target>);

impl Global for Clicks {}

/// Opens what a clicked notification was about, in `window`.
pub fn init(session: Entity<SessionModel>, window: AnyWindowHandle, cx: &mut App) {
    let (clicked, mut clicks) = mpsc::unbounded();
    cx.set_global(Clicks(clicked));
    cx.spawn(async move |cx| {
        while let Some(target) = clicks.next().await {
            cx.update(|cx| {
                session.update(cx, |session, cx| session.go_to(target.guild, target.channel, Some(target.message), cx));
                window.update(cx, |_, window, _| window.activate_window()).ok();
            });
        }
    })
    .detach();
}

/// A notification that leads nowhere, to see that they show up.
pub fn test(cx: &mut App) {
    let notice = Notice { title: APP_NAME.to_owned(), body: "Notifications work! Mentions and DMs will show up like this.".to_owned(), avatar: String::new() };
    show(notice, None, cx);
}

/// Shows `notice`, with the author's picture once it's downloaded.
pub fn show(notice: Notice, target: Option<Target>, cx: &mut App) {
    let Some(clicked) = cx.try_global::<Clicks>().map(|clicks| clicks.0.clone()) else { return };
    let client = cx.http_client();
    cx.background_spawn(async move {
        let icon = if notice.avatar.is_empty() { app_icon() } else { avatar(client, &notice.avatar).await };
        let icon = icon.inspect_err(|error| tracing::debug!(%error, "no picture for the notification")).ok();
        // Waiting for a click blocks, so each notification gets a thread.
        std::thread::spawn(move || {
            let mut notification = notify_rust::Notification::new();
            notification.appname(APP_NAME).summary(&notice.title).body(&notice.body).action("default", "Open");
            if let Some(icon) = &icon {
                notification.icon(&icon.to_string_lossy());
            }
            #[cfg(all(unix, not(target_os = "macos")))]
            notification.hint(notify_rust::Hint::DesktopEntry(APP_ID.to_owned())).hint(notify_rust::Hint::Category("im.received".to_owned()));
            #[cfg(not(all(unix, not(target_os = "macos"))))]
            let _ = APP_ID;
            match notification.show() {
                Ok(handle) => handle.wait_for_action(|action| {
                    if action != "__closed"
                        && let Some(target) = target
                    {
                        clicked.unbounded_send(target).ok();
                    }
                }),
                Err(error) => tracing::warn!(%error, "could not show a notification"),
            }
        });
    })
    .detach();
}

/// BotCord's own icon as a file, for notifications from no one.
fn app_icon() -> anyhow::Result<PathBuf> {
    let dir = std::env::temp_dir().join("botcord-avatars");
    let path = dir.join("app-icon.png");
    if !path.exists() {
        let bytes = crate::assets::Assets.load(crate::assets::APP_ICON)?.ok_or_else(|| anyhow::anyhow!("no app icon"))?;
        std::fs::create_dir_all(&dir)?;
        std::fs::write(&path, bytes)?;
    }
    Ok(path)
}

/// The author's picture as a file, as notification servers want a path.
/// Kept in a temporary folder, by URL, so each is downloaded once.
async fn avatar(client: Arc<dyn http_client::HttpClient>, url: &str) -> anyhow::Result<PathBuf> {
    let name: String = url.chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '_' }).collect();
    let dir = std::env::temp_dir().join("botcord-avatars");
    let path = dir.join(format!("{name}.png"));
    if path.exists() {
        return Ok(path);
    }
    let mut response = client.get(url, http_client::AsyncBody::empty(), true).await?;
    anyhow::ensure!(response.status().is_success(), "HTTP {}", response.status());
    let mut bytes = Vec::new();
    response.body_mut().read_to_end(&mut bytes).await?;
    std::fs::create_dir_all(&dir)?;
    std::fs::write(&path, bytes)?;
    Ok(path)
}
