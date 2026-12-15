//! What decorates a name beyond its text: the role color (or gradient), the
//! role icon after it, the server tag pill, the frame around the picture and
//! the nameplate behind it in lists.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::sync::{LazyLock, RwLock};

use serde_json::Value;
use twilight_model::guild::Role;
use twilight_model::id::Id;
use twilight_model::id::marker::{GuildMarker, RoleMarker, UserMarker};
use twilight_model::user::{AvatarDecorationData, User};

use crate::session::Cache;

/// Discord's fixed colors for a holographic role, the one style with three.
pub const HOLOGRAPHIC: [u32; 3] = [0xa9_c9ff, 0xff_bbec, 0xff_c3a0];

/// A role's name color: one color, or a gradient from `primary` to
/// `secondary`. A third color makes it Discord's holographic style.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct NameColors {
    pub primary: u32,
    pub secondary: Option<u32>,
    pub tertiary: Option<u32>,
}

impl NameColors {
    /// The colors the gradient runs through, or just the one.
    pub fn stops(&self) -> Vec<u32> {
        if self.tertiary.is_some() {
            return HOLOGRAPHIC.to_vec();
        }
        std::iter::once(self.primary).chain(self.secondary).collect()
    }
}

/// The picture after a name: the highest role that has one.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RoleIcon {
    Image { url: String, role: String },
    Emoji { emoji: String, role: String },
}

impl RoleIcon {
    pub fn role(&self) -> &str {
        match self {
            Self::Image { role, .. } | Self::Emoji { role, .. } => role,
        }
    }
}

/// The small pill after a name with the server someone picked to show.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServerTag {
    pub guild: Id<GuildMarker>,
    pub tag: String,
    pub badge_url: Option<String>,
}

/// What's drawn with a name that isn't the name.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flair {
    pub tag: Option<ServerTag>,
    /// The frame drawn over their picture.
    pub decoration: Option<String>,
}

impl Flair {
    pub fn of(user: &User, member_decoration: Option<&AvatarDecorationData>) -> Self {
        Self {
            tag: server_tag(user),
            decoration: member_decoration.or(user.avatar_decoration_data.as_ref()).map(decoration_url),
        }
    }

    /// Boxed for keeping in a message, or `None` when there's nothing.
    pub fn boxed(self) -> Option<Box<Self>> {
        (self != Self::default()).then(|| Box::new(self))
    }
}

fn colored(cache: &Cache, roles: &[Id<RoleMarker>]) -> Option<NameColors> {
    roles
        .iter()
        .filter_map(|id| cache.role(*id))
        .filter(|role| role.colors.primary_color != 0)
        .max_by_key(|role| (role.position, Reverse(role.id)))
        .map(|role| colors_of(&role))
}

fn colors_of(role: &Role) -> NameColors {
    NameColors { primary: role.colors.primary_color, secondary: role.colors.secondary_color, tertiary: role.colors.tertiary_color }
}

/// The color, or gradient, of the highest colored role.
pub fn name_colors(cache: &Cache, guild: Id<GuildMarker>, user: Id<UserMarker>) -> Option<NameColors> {
    colored(cache, cache.member(guild, user)?.roles())
}

/// The icon of the highest role that has one.
pub fn role_icon(cache: &Cache, guild: Id<GuildMarker>, user: Id<UserMarker>) -> Option<RoleIcon> {
    let member = cache.member(guild, user)?;
    let role = member
        .roles()
        .iter()
        .filter_map(|id| cache.role(*id))
        .filter(|role| role.icon.is_some() || role.unicode_emoji.as_deref().is_some_and(|emoji| !emoji.is_empty()))
        .max_by_key(|role| (role.position, Reverse(role.id)))?;
    Some(match role.icon {
        Some(hash) => RoleIcon::Image { url: format!("https://cdn.discordapp.com/role-icons/{}/{hash}.png?size=40", role.id), role: role.name.clone() },
        None => RoleIcon::Emoji { emoji: role.unicode_emoji.clone().unwrap_or_default(), role: role.name.clone() },
    })
}

/// The tag someone shows after their name, if they turned it on.
pub fn server_tag(user: &User) -> Option<ServerTag> {
    let primary = user.primary_guild.as_ref()?;
    if primary.identity_enabled == Some(false) {
        return None;
    }
    let tag = primary.tag.clone().filter(|tag| !tag.trim().is_empty())?;
    let guild = primary.identity_guild_id?;
    let badge_url = primary.badge.map(|badge| format!("https://cdn.discordapp.com/guild-tag-badges/{guild}/{badge}.png?size=32"));
    Some(ServerTag { guild, tag, badge_url })
}

/// The frame's picture. Animated ones are shown still, like Discord does
/// until they're hovered.
pub fn decoration_url(data: &AvatarDecorationData) -> String {
    format!("https://cdn.discordapp.com/avatar-decoration-presets/{}.png?size=96&passthrough=false", data.asset)
}

/// Their tag and frame as the cache knows them. The cache keeps no
/// server-only frame, so it's the account's.
pub fn cached_flair(cache: &Cache, user: Id<UserMarker>) -> Option<Flair> {
    Some(Flair::of(cache.user(user)?.value(), None))
}

/// The picture behind a name in the member and DM lists.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Nameplate {
    pub url: String,
    /// Discord's name for its colors, like "violet".
    pub palette: String,
    pub label: String,
}

impl Nameplate {
    /// The color the palette fades from, as 0xRRGGBB.
    pub fn color(&self) -> u32 {
        match self.palette.as_str() {
            "crimson" => 0x90_0007,
            "berry" => 0x89_3a99,
            "sky" => 0x0d_7cbf,
            "teal" => 0x00_6d6d,
            "forest" => 0x2d_5401,
            "bubble_gum" => 0xd9_4fa3,
            "violet" => 0x58_1fc0,
            "cobalt" => 0x00_33ab,
            "clover" => 0x04_6e3a,
            "lemon" => 0xb5_9c00,
            "white" => 0xff_ffff,
            _ => 0x58_65f2,
        }
    }
}

static NAMEPLATES: LazyLock<RwLock<HashMap<u64, Nameplate>>> = LazyLock::new(Default::default);

/// Someone's nameplate, if a gateway event showed one.
pub fn nameplate(user: Id<UserMarker>) -> Option<Nameplate> {
    NAMEPLATES.read().ok()?.get(&user.get()).cloned()
}

/// Picks nameplates out of a gateway message. They aren't in twilight's
/// models, so they're read from the JSON before it's turned into events.
pub fn scan(json: &str) {
    if !json.contains("\"collectibles\"") {
        return;
    }
    let Ok(value) = serde_json::from_str::<Value>(json) else { return };
    let mut found = Vec::new();
    walk(&value, &mut found);
    let Ok(mut plates) = NAMEPLATES.write() else { return };
    for (user, plate) in found {
        match plate {
            Some(plate) => plates.insert(user, plate),
            None => plates.remove(&user),
        };
    }
}

fn walk(value: &Value, found: &mut Vec<(u64, Option<Nameplate>)>) {
    match value {
        Value::Object(map) => {
            if let (Some(collectibles), Some(id)) = (map.get("collectibles"), map.get("id").and_then(Value::as_str).and_then(|id| id.parse().ok()))
                && map.contains_key("username")
            {
                found.push((id, read_plate(collectibles)));
            }
            map.values().for_each(|value| walk(value, found));
        }
        Value::Array(items) => items.iter().for_each(|value| walk(value, found)),
        _ => {}
    }
}

fn read_plate(collectibles: &Value) -> Option<Nameplate> {
    let plate = collectibles.get("nameplate")?;
    let asset = plate.get("asset")?.as_str()?;
    Some(Nameplate {
        url: format!("https://cdn.discordapp.com/assets/collectibles/{asset}static.png"),
        palette: plate.get("palette").and_then(Value::as_str).unwrap_or_default().to_owned(),
        label: plate.get("label").and_then(Value::as_str).unwrap_or_default().to_owned(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_nameplates() {
        scan(r#"{"t":"GUILD_MEMBERS_CHUNK","d":{"members":[{"user":{"id":"77","username":"a","collectibles":{"nameplate":{"asset":"nameplates/bonsai/","palette":"forest","label":"Bonsai","sku_id":"1"}}}}]}}"#);
        let plate = nameplate(Id::new(77)).unwrap();
        assert_eq!(plate.url, "https://cdn.discordapp.com/assets/collectibles/nameplates/bonsai/static.png");
        assert_eq!(plate.color(), 0x2d_5401);
        scan(r#"{"t":"GUILD_MEMBER_UPDATE","d":{"user":{"id":"77","username":"a","collectibles":null}}}"#);
        assert!(nameplate(Id::new(77)).is_none());
    }

    #[test]
    fn holographic_has_three_stops() {
        let colors = NameColors { primary: 1, secondary: Some(2), tertiary: Some(3) };
        assert_eq!(colors.stops(), HOLOGRAPHIC.to_vec());
        assert_eq!(NameColors { primary: 1, secondary: Some(2), tertiary: None }.stops(), vec![1, 2]);
    }
}
