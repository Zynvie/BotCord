//! The member list beside the chat: who can see the open channel, grouped
//! the way Discord groups them.

use std::cmp::Reverse;

use twilight_model::{
    gateway::presence::{Activity, ActivityType, Status},
    guild::{Member, Permissions},
    user::User,
    util::ImageHash,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, RoleMarker, UserMarker},
    },
};

use crate::{
    guilds::{self, GuildSummary},
    messages::{avatar_url, banner_url, member_avatar_url, snowflake_micros},
    session::Cache,
};

/// Discord stops listing offline members in servers bigger than this.
const OFFLINE_LIST_LIMIT: usize = 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Online,
    Idle,
    DoNotDisturb,
    Offline,
}

impl Presence {
    fn from_status(status: Status) -> Self {
        match status {
            Status::Online => Self::Online,
            Status::Idle => Self::Idle,
            Status::DoNotDisturb => Self::DoNotDisturb,
            Status::Invisible | Status::Offline => Self::Offline,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MemberEntry {
    pub id: Id<UserMarker>,
    /// Their nickname here, else their display name, else their username.
    pub name: String,
    pub avatar_url: String,
    /// The colour of their highest coloured role, as 0xRRGGBB.
    pub color: Option<u32>,
    pub bot: bool,
    /// `None` without the Presence intent: nobody's status is known.
    pub presence: Option<Presence>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MemberRow {
    /// A role, "Online", "Offline" or "Members", with how many are under it.
    Section { name: String, count: usize },
    Member(MemberEntry),
}

/// A role as far as the member list cares.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListRole {
    pub id: Id<RoleMarker>,
    pub name: String,
    pub position: i64,
    pub color: u32,
    /// Shown as its own section.
    pub hoist: bool,
}

/// A member before grouping: who they are and which roles they have.
#[derive(Debug, Clone)]
pub struct ListMember {
    pub entry: MemberEntry,
    pub roles: Vec<Id<RoleMarker>>,
}

/// The rows of the member list for `channel` in `guild`.
pub fn member_list(
    cache: &Cache,
    guild: Id<GuildMarker>,
    channel: Option<Id<ChannelMarker>>,
    presences: bool,
) -> Vec<MemberRow> {
    let Some(user_ids) = cache.guild_members(guild).map(|ids| ids.iter().copied().collect::<Vec<_>>()) else {
        return Vec::new();
    };
    let roles = cache
        .guild_roles(guild)
        .map(|ids| {
            ids.iter()
                .filter_map(|id| cache.role(*id))
                .map(|role| ListRole {
                    id: role.id,
                    name: role.name.clone(),
                    position: role.position,
                    color: role.colors.primary_color,
                    hoist: role.hoist,
                })
                .collect::<Vec<_>>()
        })
        .unwrap_or_default();
    let permissions = cache.permissions();

    let members = user_ids
        .into_iter()
        .filter(|id| {
            // Like Discord, only those who can see the channel. If it can't be
            // worked out, for example a role isn't cached yet, keep them.
            channel.is_none_or(|channel| {
                permissions
                    .in_channel(*id, channel)
                    .map_or(true, |permissions| permissions.contains(Permissions::VIEW_CHANNEL))
            })
        })
        .filter_map(|id| {
            let member = cache.member(guild, id)?;
            let user = cache.user(id)?;
            let name = member
                .nick()
                .or(user.global_name.as_deref())
                .unwrap_or(&user.name)
                .to_owned();
            let avatar_url = match member.avatar() {
                Some(hash) => member_avatar_url(guild, id, hash, 64),
                None => avatar_url(id, user.avatar, 64),
            };
            let presence = presences.then(|| {
                cache
                    .presence(guild, id)
                    .map_or(Presence::Offline, |presence| Presence::from_status(presence.status()))
            });
            Some(ListMember {
                entry: MemberEntry { id, name, avatar_url, color: None, bot: user.bot, presence },
                roles: member.roles().to_vec(),
            })
        })
        .collect();

    group_members(members, &roles)
}

/// How someone looks in a server's chat, as far as the cache knows: their
/// name there, their picture and the colour of their highest coloured role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorLook {
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    pub color: Option<u32>,
}

/// `None` if they aren't a cached member of the server. Message history
/// from Discord carries no member info, so this is where nicknames, server
/// pictures and role colours come from.
pub fn author_look(cache: &Cache, guild: Id<GuildMarker>, user: Id<UserMarker>, size: u16) -> Option<AuthorLook> {
    let member = cache.member(guild, user)?;
    let account = cache.user(user);
    let name = member
        .nick()
        .map(str::to_owned)
        .or_else(|| account.as_ref().map(|account| account.global_name.clone().unwrap_or_else(|| account.name.clone())));
    let avatar_url = match member.avatar() {
        Some(hash) => Some(member_avatar_url(guild, user, hash, size)),
        None => account.as_ref().map(|account| avatar_url(user, account.avatar, size)),
    };
    Some(AuthorLook { name, avatar_url, color: role_color(cache, member.roles()) })
}

/// The colour of the highest role that has one, like names in Discord.
pub fn role_color(cache: &Cache, roles: &[Id<RoleMarker>]) -> Option<u32> {
    roles
        .iter()
        .filter_map(|id| cache.role(*id))
        .filter(|role| role.colors.primary_color != 0)
        .max_by_key(|role| (role.position, Reverse(role.id)))
        .map(|role| role.colors.primary_color)
}

/// Sorts members into sections: online members under their highest hoisted
/// role, or "Online"; then everyone offline. Without presences everyone
/// counts as online, and the catch-all section is called "Members".
pub fn group_members(members: Vec<ListMember>, roles: &[ListRole]) -> Vec<MemberRow> {
    let mut roles = roles.to_vec();
    // Highest first. Discord breaks ties by the older (smaller) id.
    roles.sort_by_key(|role| (Reverse(role.position), role.id));
    let hoisted: Vec<&ListRole> = roles.iter().filter(|role| role.hoist).collect();
    let knows_presence = members.iter().any(|member| member.entry.presence.is_some());
    let show_offline = members.len() <= OFFLINE_LIST_LIMIT;

    // One bucket per hoisted role, then the catch-all, then offline.
    let mut buckets: Vec<Vec<MemberEntry>> = vec![Vec::new(); hoisted.len() + 2];
    for ListMember { mut entry, roles: member_roles } in members {
        let has = |role: &ListRole| member_roles.contains(&role.id);
        entry.color = roles.iter().find(|role| role.color != 0 && has(role)).map(|role| role.color);
        let bucket = if entry.presence == Some(Presence::Offline) {
            if !show_offline {
                continue;
            }
            hoisted.len() + 1
        } else {
            hoisted.iter().position(|role| has(role)).unwrap_or(hoisted.len())
        };
        buckets[bucket].push(entry);
    }

    let catch_all = if knows_presence { "Online" } else { "Members" };
    let names = hoisted
        .iter()
        .map(|role| role.name.as_str())
        .chain([catch_all, "Offline"]);
    let mut rows = Vec::new();
    for (name, mut entries) in names.zip(buckets) {
        if entries.is_empty() {
            continue;
        }
        entries.sort_by_cached_key(|entry| (entry.name.to_lowercase(), entry.id));
        rows.push(MemberRow::Section { name: name.to_owned(), count: entries.len() });
        rows.extend(entries.into_iter().map(MemberRow::Member));
    }
    rows
}

/// A role on someone's profile.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RoleChip {
    pub id: Id<RoleMarker>,
    pub name: String,
    pub color: Option<u32>,
}

/// What the profile popout shows about someone in a server.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    pub id: Id<UserMarker>,
    /// Nickname, display name or username, as in the member list.
    pub name: String,
    pub username: String,
    pub avatar_url: String,
    pub bot: bool,
    /// `None` without the Presence intent.
    pub presence: Option<Presence>,
    /// Their custom status, or for others what they're doing, like
    /// "Playing /help".
    pub activity: Option<String>,
    /// Highest first. @everyone isn't listed.
    pub roles: Vec<RoleChip>,
    /// Roles the bot could give them: below its own highest role, and only
    /// if it has Manage Roles.
    pub assignable: Vec<RoleChip>,
    /// When they made their account and joined the server, in microseconds.
    pub created: i64,
    pub joined: Option<i64>,
    pub guild: GuildSummary,
    pub banner_url: Option<String>,
    /// The colour shown when there's no banner, as 0xRRGGBB.
    pub accent_color: Option<u32>,
    /// Servers both they and the bot are in, the open one first.
    pub mutual: Vec<GuildSummary>,
    /// A bot's description from its application. Bots can't read people's
    /// bios.
    pub bio: Option<String>,
}

/// What the REST API said about someone, for what the cache doesn't have.
#[derive(Debug, Clone)]
pub struct Fetched {
    pub user: User,
    /// `None` if they aren't in the server (any more).
    pub member: Option<Member>,
    /// For bots, their application's description.
    pub bio: Option<String>,
}

/// The parts of a membership the profile uses, from the cache or the API.
struct MemberInfo {
    nick: Option<String>,
    avatar: Option<ImageHash>,
    roles: Vec<Id<RoleMarker>>,
    joined: Option<i64>,
}

/// `user`'s profile in `guild`, from the cache, else from what was fetched.
/// `viewer` is the bot, to work out which roles it could hand out.
pub fn profile(
    cache: &Cache,
    guild: Id<GuildMarker>,
    user: Id<UserMarker>,
    viewer: Id<UserMarker>,
    presences: bool,
    fetched: Option<&Fetched>,
) -> Option<Profile> {
    let member = match cache.member(guild, user) {
        Some(member) => Some(MemberInfo {
            nick: member.nick().map(str::to_owned),
            avatar: member.avatar(),
            roles: member.roles().to_vec(),
            joined: member.joined_at().map(|joined| joined.as_micros()),
        }),
        None => fetched.and_then(|fetched| fetched.member.as_ref()).map(|member| MemberInfo {
            nick: member.nick.clone(),
            avatar: member.avatar,
            roles: member.roles.clone(),
            joined: member.joined_at.map(|joined| joined.as_micros()),
        }),
    };
    let cached_user = cache.user(user).map(|user| user.clone());
    let account = cached_user.as_ref().or(fetched.map(|fetched| &fetched.user))?;
    let summary = guilds::guild(cache, guild)?;
    let member_roles = member.as_ref().map_or(&[][..], |member| &member.roles[..]);
    let name = member
        .as_ref()
        .and_then(|member| member.nick.as_deref())
        .or(account.global_name.as_deref())
        .unwrap_or(&account.name)
        .to_owned();
    let username = if account.discriminator == 0 {
        account.name.clone()
    } else {
        format!("{}#{:04}", account.name, account.discriminator)
    };
    let avatar_url = match member.as_ref().and_then(|member| member.avatar) {
        Some(hash) => member_avatar_url(guild, user, hash, 256),
        None => avatar_url(user, account.avatar, 256),
    };

    let (presence, activity) = if presences {
        match cache.presence(guild, user) {
            Some(presence) => (Some(Presence::from_status(presence.status())), activity_text(presence.activities())),
            None => (Some(Presence::Offline), None),
        }
    } else {
        (None, None)
    };

    let mut all_roles: Vec<_> = cache
        .guild_roles(guild)
        .map(|ids| ids.iter().filter_map(|id| cache.role(*id)).map(|role| role.resource().clone()).collect())
        .unwrap_or_default();
    all_roles.sort_by_key(|role| (Reverse(role.position), role.id));
    let chip = |role: &twilight_model::guild::Role| RoleChip {
        id: role.id,
        name: role.name.clone(),
        color: (role.colors.primary_color != 0).then_some(role.colors.primary_color),
    };
    let roles = all_roles.iter().filter(|role| member_roles.contains(&role.id)).map(chip).collect();

    let mut mutual: Vec<GuildSummary> = cache
        .iter()
        .guilds()
        .map(|cached| cached.id())
        .filter(|id| *id == guild || cache.member(*id, user).is_some())
        .filter_map(|id| guilds::guild(cache, id))
        .collect();
    mutual.sort_by_key(|summary| (summary.id != guild, summary.name.to_lowercase()));

    let owner = cache.guild(guild).is_some_and(|guild| guild.owner_id() == viewer);
    let can_manage = cache
        .permissions()
        .root(viewer, guild)
        .is_ok_and(|permissions| permissions.contains(Permissions::MANAGE_ROLES));
    // Roles only go to people in the server.
    let assignable = if can_manage && member.is_some() {
        // Bots can only hand out roles below their own highest one.
        let highest = cache.member(guild, viewer).map_or(0, |me| {
            all_roles.iter().filter(|role| me.roles().contains(&role.id)).map(|role| role.position).max().unwrap_or(0)
        });
        all_roles
            .iter()
            .filter(|role| role.id.cast() != guild && !role.managed && !member_roles.contains(&role.id))
            .filter(|role| owner || role.position < highest)
            .map(chip)
            .collect()
    } else {
        Vec::new()
    };

    Some(Profile {
        id: user,
        name,
        username,
        avatar_url,
        bot: account.bot,
        presence,
        activity,
        roles,
        assignable,
        created: snowflake_micros(user.get()),
        joined: member.as_ref().and_then(|member| member.joined),
        guild: summary,
        // The gateway never sends these; only a fetched account has them.
        banner_url: fetched.and_then(|fetched| fetched.user.banner).map(|hash| banner_url(user, hash, 600)),
        accent_color: fetched.and_then(|fetched| fetched.user.accent_color),
        mutual,
        bio: fetched.and_then(|fetched| fetched.bio.clone()).filter(|bio| !bio.trim().is_empty()),
    })
}

/// A custom status, else the first other activity, the way Discord words it.
fn activity_text(activities: &[Activity]) -> Option<String> {
    if let Some(custom) = activities.iter().find(|activity| activity.kind == ActivityType::Custom) {
        let emoji = custom.emoji.as_ref().filter(|emoji| emoji.id.is_none()).map(|emoji| emoji.name.as_str());
        let text = [emoji, custom.state.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
        if !text.is_empty() {
            return Some(text);
        }
    }
    let activity = activities.iter().find(|activity| activity.kind != ActivityType::Custom)?;
    let verb = match activity.kind {
        ActivityType::Playing => "Playing",
        ActivityType::Streaming => "Streaming",
        ActivityType::Listening => "Listening to",
        ActivityType::Watching => "Watching",
        ActivityType::Competing => "Competing in",
        _ => return Some(activity.name.clone()),
    };
    Some(format!("{verb} {}", activity.name))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn role(id: u64, name: &str, position: i64, color: u32, hoist: bool) -> ListRole {
        ListRole { id: Id::new(id), name: name.into(), position, color, hoist }
    }

    fn member(id: u64, name: &str, roles: &[u64], presence: Option<Presence>) -> ListMember {
        ListMember {
            entry: MemberEntry {
                id: Id::new(id),
                name: name.into(),
                avatar_url: String::new(),
                color: None,
                bot: false,
                presence,
            },
            roles: roles.iter().map(|id| Id::new(*id)).collect(),
        }
    }

    fn layout(rows: &[MemberRow]) -> Vec<String> {
        rows.iter()
            .map(|row| match row {
                MemberRow::Section { name, count } => format!("{name} {count}"),
                MemberRow::Member(entry) => format!("  {} {:?}", entry.name, entry.color),
            })
            .collect()
    }

    #[test]
    fn groups_by_highest_hoisted_role_then_online_then_offline() {
        use Presence::*;
        let roles = [
            role(1, "Admin", 10, 0xff0000, true),
            role(2, "Mod", 5, 0x00ff00, true),
            role(3, "Colour", 7, 0x0000ff, false),
        ];
        let members = vec![
            member(10, "zed", &[2], Some(Online)),
            member(11, "amy", &[1, 2], Some(Idle)),
            member(12, "Bob", &[2, 3], Some(DoNotDisturb)),
            member(13, "cat", &[], Some(Online)),
            member(14, "dan", &[1], Some(Offline)),
        ];
        assert_eq!(
            layout(&group_members(members, &roles)),
            [
                "Admin 1",
                "  amy Some(16711680)",
                "Mod 2",
                "  Bob Some(255)",
                "  zed Some(65280)",
                "Online 1",
                "  cat None",
                "Offline 1",
                "  dan Some(16711680)",
            ]
        );
    }

    #[test]
    fn words_activities_like_discord() {
        let activity = |kind, name: &str, state: Option<&str>| {
            serde_json::from_value::<Activity>(serde_json::json!({
                "type": u8::from(kind), "name": name, "state": state,
            }))
            .unwrap()
        };
        assert_eq!(activity_text(&[activity(ActivityType::Playing, "/help", None)]).as_deref(), Some("Playing /help"));
        assert_eq!(
            activity_text(&[
                activity(ActivityType::Listening, "Spotify", None),
                activity(ActivityType::Custom, "Custom Status", Some("exams")),
            ])
            .as_deref(),
            Some("exams")
        );
        assert_eq!(activity_text(&[]), None);
    }

    #[test]
    fn without_presences_everyone_is_listed_as_members() {
        let roles = [role(1, "Staff", 1, 0, true)];
        let members = vec![member(10, "b", &[], None), member(11, "a", &[1], None), member(12, "c", &[], None)];
        assert_eq!(layout(&group_members(members, &roles)), ["Staff 1", "  a None", "Members 2", "  b None", "  c None"]);
    }
}
