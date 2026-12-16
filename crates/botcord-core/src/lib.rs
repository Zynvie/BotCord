//! Everything BotCord does with Discord, with no UI code.

use std::path::PathBuf;

/// Application ID, used as the Wayland app ID and the desktop file name.
pub const APP_ID: &str = "cat.emir.botcord";
pub const APP_NAME: &str = "BotCord";

/// Where BotCord keeps its settings, e.g. `~/.config/botcord` on Linux.
pub fn config_dir() -> Option<PathBuf> {
    dirs::config_dir().map(|dir| dir.join("botcord"))
}

pub mod accounts;
pub mod audit_log;
pub mod automod;
pub mod builder;
pub mod channel_settings;
pub mod community;
pub mod composer;
pub mod components;
pub mod devtools;
pub mod expressions;
pub mod integrations;
pub mod dms;
pub mod emoji;
pub mod events;
pub mod embeds;
pub mod guilds;
pub mod inbox;
pub mod invites;
pub mod markdown;
pub mod members;
pub mod message_actions;
pub mod messages;
pub mod mutes;
pub mod names;
pub mod notices;
pub mod places;
pub mod polls;
pub mod presence;
pub mod search;
pub mod server_settings;
pub mod session;
pub mod settings;
pub mod soundboard;
pub mod stage;
pub mod suggest;
pub mod templates;
pub mod upload;
pub mod switcher;
pub mod threads;
pub mod typing;
pub mod unread;
pub mod voice;
