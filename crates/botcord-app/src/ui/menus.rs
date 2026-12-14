//! What right-clicking someone offers, wherever they're shown.

use botcord_core::{guilds, members};
use gpui_kit::assets::IconName;
use gpui_kit::*;
use twilight_model::id::{
    Id,
    marker::{GuildMarker, UserMarker},
};

use super::{
    context_menu::MenuItem,
    moderation_modal::{self, Kind},
    profile::{Mention, ProfilePopout, Side},
};
use crate::session::SessionModel;

/// Where the person was right-clicked, and what's around them.
pub struct UserMenu {
    pub session: Entity<SessionModel>,
    pub profile: Option<Entity<ProfilePopout>>,
    pub guild: Option<Id<GuildMarker>>,
    pub user: Id<UserMarker>,
    /// Where a profile opened from the menu goes.
    pub at: Point<Pixels>,
    pub side: Side,
}

impl UserMenu {
    /// Profile, Mention and Message, then moderation in servers, then
    /// copying. `extra` goes before copying, such as Close DM.
    pub fn items(self, extra: Vec<MenuItem>, cx: &App) -> Vec<MenuItem> {
        let Self { session, profile, guild, user, at, side } = self;
        let model = session.read(cx);
        let viewer = model.viewer();
        let cache = model.cache();
        let account = cache.and_then(|cache| cache.user(user).map(|user| (user.name.clone(), user.bot)));
        let (username, bot) = account.unwrap_or_else(|| (user.to_string(), false));
        let mut items = Vec::new();

        if let Some(profile) = profile.clone() {
            items.push(MenuItem::action("Profile", move |window, cx| {
                profile.update(cx, |profile, cx| profile.open(guild, user, at, side, window, cx));
            }));
        }
        if let Some(profile) = profile {
            items.push(MenuItem::action("Mention", move |_, cx| profile.update(cx, |_, cx| cx.emit(Mention(user)))));
        }
        // Discord doesn't let bots DM other bots.
        if !bot && viewer != Some(user) {
            let session = session.clone();
            items.push(MenuItem::action("Message", move |_, cx| {
                session.update(cx, |session, cx| session.start_dm(user, cx)).detach();
            }));
        }

        if let (Some(guild), Some(cache), Some(viewer)) = (guild, cache, viewer) {
            let can = guilds::moderation(cache, guild, viewer, user);
            if can.nickname {
                items.push(MenuItem::action("Change Nickname", move |window, cx| moderation_modal::open(Kind::Nickname, guild, user, window, cx)).icon(IconName::Pencil));
            }
            if can.any() {
                items.push(MenuItem::Separator);
                let now = jiff::Timestamp::now().as_second();
                let timed_out = cache
                    .member(guild, user)
                    .and_then(|member| member.communication_disabled_until())
                    .is_some_and(|until| until.as_secs() > now);
                // Their name in the server, as Discord's menu shows it.
                let name = members::author_look(cache, guild, user, 64).and_then(|look| look.name).unwrap_or_else(|| username.clone());
                if can.timeout && timed_out {
                    let session = session.clone();
                    items.push(MenuItem::action("Remove Timeout", move |_, cx| moderation_modal::remove_timeout(&session, guild, user, cx)).danger());
                } else if can.timeout {
                    items.push(MenuItem::action(format!("Timeout {name}"), move |window, cx| moderation_modal::open(Kind::Timeout, guild, user, window, cx)).danger());
                }
                if can.kick {
                    items.push(MenuItem::action(format!("Kick {name}"), move |window, cx| moderation_modal::open(Kind::Kick, guild, user, window, cx)).danger());
                }
                if can.ban {
                    items.push(MenuItem::action(format!("Ban {name}"), move |window, cx| moderation_modal::open(Kind::Ban, guild, user, window, cx)).danger());
                }
            }
        }

        if !extra.is_empty() {
            items.push(MenuItem::Separator);
            items.extend(extra);
        }
        items.push(MenuItem::Separator);
        items.push(MenuItem::copy("Copy Username", username));
        items.push(MenuItem::copy("Copy User ID", user.to_string()).icon(IconName::IdCard));
        items
    }
}
