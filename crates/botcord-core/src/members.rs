//! The member list beside the chat: who can see the open channel, grouped
//! the way Discord groups them.

use std::cmp::Reverse;

use twilight_model::{
    gateway::presence::Status,
    guild::Permissions,
    id::{
        Id,
        marker::{ChannelMarker, GuildMarker, RoleMarker, UserMarker},
    },
};

use crate::{
    messages::{avatar_url, member_avatar_url},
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
    fn without_presences_everyone_is_listed_as_members() {
        let roles = [role(1, "Staff", 1, 0, true)];
        let members = vec![member(10, "b", &[], None), member(11, "a", &[1], None), member(12, "c", &[], None)];
        assert_eq!(layout(&group_members(members, &roles)), ["Staff 1", "  a None", "Members 2", "  b None", "  c None"]);
    }
}
