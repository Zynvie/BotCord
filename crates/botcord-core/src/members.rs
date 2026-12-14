//! The member list beside the chat: who can see the open channel, grouped
//! the way Discord groups them.

use std::cmp::Reverse;

use twilight_model::{
    gateway::presence::{Activity, ActivityType, Status},
    guild::{Member, Permissions},
    user::{User, UserFlags},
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
    /// The color of their highest colored role, as 0xRRGGBB.
    pub color: Option<u32>,
    pub bot: bool,
    pub verified: bool,
    /// `None` without the Presence intent: nobody's status is known.
    pub presence: Option<Presence>,
    /// What shows under their name: their custom status, else what they're
    /// doing.
    pub activity: Option<ActivityLine>,
}

/// The line under a name in the member list, like "Playing **Minecraft**".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityLine {
    /// "Playing", "Listening to" and so on; empty for a custom status.
    pub verb: &'static str,
    /// The custom status, or the game or app's name, which goes in bold.
    pub text: String,
}

/// Someone's username as Discord shows it: with a #discriminator for
/// accounts that still have one, which bots do.
pub fn username(name: &str, discriminator: u16) -> String {
    if discriminator == 0 { name.to_owned() } else { format!("{name}#{discriminator:04}") }
}

/// A profile badge: one of the public flags Discord shows as a picture.
/// Nitro, boost and quest badges aren't sent to bots.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Badge {
    pub name: &'static str,
    /// The picture's hash on Discord's CDN.
    icon: &'static str,
}

impl Badge {
    pub fn icon_url(&self) -> String {
        format!("https://cdn.discordapp.com/badge-icons/{}.png", self.icon)
    }
}

/// In the order Discord shows them.
const BADGES: [(UserFlags, &str, &str); 12] = [
    (UserFlags::STAFF, "Discord Staff", "5e74e9b61934fc1f67c65515d1f7e60d"),
    (UserFlags::PARTNER, "Partnered Server Owner", "3f9748e53446a137a052f3454e2de41e"),
    (UserFlags::CERTIFIED_MODERATOR, "Moderator Programs Alumni", "fee1624003e2fee35cb398e125dc479b"),
    (UserFlags::HYPESQUAD, "HypeSquad Events", "bf01d1073931f921909045f3a39fd264"),
    (UserFlags::HYPESQUAD_ONLINE_HOUSE_1, "HypeSquad Bravery", "8a88d63823d8a71cd5e390baa45efa02"),
    (UserFlags::HYPESQUAD_ONLINE_HOUSE_2, "HypeSquad Brilliance", "011940fd013da3f7fb926e4a1cd2e618"),
    (UserFlags::HYPESQUAD_ONLINE_HOUSE_3, "HypeSquad Balance", "3aa41de486fa12454c3761e8e223442e"),
    (UserFlags::BUG_HUNTER_LEVEL_1, "Discord Bug Hunter", "2717692c7dca7289b35297368a940dd0"),
    (UserFlags::BUG_HUNTER_LEVEL_2, "Discord Bug Hunter", "848f79194d4be5ff5f81505cbd0ce1e6"),
    (UserFlags::ACTIVE_DEVELOPER, "Active Developer", "6bdc42827a38498929a4920da12695d9"),
    (UserFlags::VERIFIED_DEVELOPER, "Early Verified Bot Developer", "6df5892e0f35b051f8b61eace34f4967"),
    (UserFlags::PREMIUM_EARLY_SUPPORTER, "Early Supporter", "7060786766c9c840eb3019e725d2b358"),
];

/// The badges someone's public flags give them.
pub fn badges(flags: Option<UserFlags>) -> Vec<Badge> {
    let Some(flags) = flags else { return Vec::new() };
    BADGES.iter().filter(|(flag, _, _)| flags.contains(*flag)).map(|(_, name, icon)| Badge { name, icon }).collect()
}

/// Whether Discord has verified this bot.
pub fn verified_bot(user: &User) -> bool {
    user.bot && user.public_flags.is_some_and(|flags| flags.contains(UserFlags::VERIFIED_BOT))
}

/// Whether the cache knows `user` as a verified bot, the bot itself
/// included.
pub fn verified(cache: &Cache, user: Id<UserMarker>) -> bool {
    match cache.user(user) {
        Some(cached) => verified_bot(&cached),
        None => cache.current_user().is_some_and(|me| {
            me.id == user && me.bot && me.public_flags.is_some_and(|flags| flags.contains(UserFlags::VERIFIED_BOT))
        }),
    }
}

/// The member list's line for someone's activities.
pub fn activity_line(activities: &[Activity]) -> Option<ActivityLine> {
    if let Some(text) = custom_status(activities) {
        return Some(ActivityLine { verb: "", text });
    }
    activities.iter().find_map(|activity| {
        let verb = match activity.kind {
            ActivityType::Playing => "Playing",
            ActivityType::Streaming => "Streaming",
            ActivityType::Listening => "Listening to",
            ActivityType::Watching => "Watching",
            ActivityType::Competing => "Competing in",
            _ => return None,
        };
        (!activity.name.trim().is_empty()).then(|| ActivityLine { verb, text: activity.name.clone() })
    })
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
            let cached = presences.then(|| cache.presence(guild, id)).flatten();
            let presence = presences.then(|| cached.as_ref().map_or(Presence::Offline, |presence| Presence::from_status(presence.status())));
            // Offline people show no activity, as on Discord.
            let activity = cached.as_ref().filter(|_| presence != Some(Presence::Offline)).and_then(|presence| activity_line(presence.activities()));
            Some(ListMember {
                entry: MemberEntry { id, name, avatar_url, color: None, bot: user.bot, verified: verified_bot(&user), presence, activity },
                roles: member.roles().to_vec(),
            })
        })
        .collect();

    group_members(members, &roles)
}

/// How someone looks in a server's chat, as far as the cache knows: their
/// name there, their picture and the color of their highest colored role.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthorLook {
    pub name: Option<String>,
    pub avatar_url: Option<String>,
    pub color: Option<u32>,
}

/// `None` if they aren't a cached member of the server. Message history
/// from Discord carries no member info, so this is where nicknames, server
/// pictures and role colors come from.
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

/// What the bot knows of someone it shares servers with: those servers'
/// names, in the server bar's order, and their status in the first one that
/// says.
pub fn mutual(cache: &Cache, order: &[Id<GuildMarker>], user: Id<UserMarker>) -> (Vec<String>, Option<Presence>) {
    let mut names = Vec::new();
    let mut presence = None;
    for guild in order {
        if cache.member(*guild, user).is_none() {
            continue;
        }
        if let Some(summary) = guilds::guild(cache, *guild) {
            names.push(summary.name);
        }
        if presence.is_none() {
            presence = cache.presence(*guild, user).map(|found| Presence::from_status(found.status()));
        }
    }
    (names, presence)
}

/// The servers the bot shares with `user`, in the server bar's order.
pub fn mutual_guilds(cache: &Cache, order: &[Id<GuildMarker>], user: Id<UserMarker>) -> Vec<guilds::GuildSummary> {
    order.iter().filter(|guild| cache.member(**guild, user).is_some()).filter_map(|guild| guilds::guild(cache, *guild)).collect()
}

/// Someone to start a DM with.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Person {
    pub id: Id<UserMarker>,
    /// Their display name, or their username.
    pub name: String,
    pub username: String,
    pub avatar_url: String,
    pub bot: bool,
    pub verified: bool,
    pub servers: Vec<String>,
}

/// People in the bot's servers whose name or username starts with `query`,
/// or has a word that does, best matches first. Leaves out `viewer`.
pub fn find_people(cache: &Cache, order: &[Id<GuildMarker>], query: &str, viewer: Id<UserMarker>, limit: usize) -> Vec<Person> {
    let query = query.trim().to_lowercase();
    let mut seen = std::collections::HashSet::new();
    let mut found: Vec<(u8, Person)> = Vec::new();
    for guild in order {
        let Some(ids) = cache.guild_members(*guild) else { continue };
        let mut ids: Vec<_> = ids.iter().copied().collect();
        ids.sort();
        for id in ids {
            if id == viewer || !seen.insert(id) {
                continue;
            }
            let Some(user) = cache.user(id) else { continue };
            let name = user.global_name.clone().unwrap_or_else(|| user.name.clone());
            let rank = [name.to_lowercase(), user.name.to_lowercase()].iter().filter_map(|text| {
                if text.starts_with(&query) {
                    Some(0)
                } else if text.split(|ch: char| !ch.is_alphanumeric()).any(|word| word.starts_with(&query)) {
                    Some(1)
                } else {
                    text.contains(&query).then_some(2)
                }
            }).min();
            let Some(rank) = rank else { continue };
            found.push((rank, Person { id, name, username: username(&user.name, user.discriminator), avatar_url: avatar_url(id, user.avatar, 64), bot: user.bot, verified: verified_bot(&user), servers: Vec::new() }));
        }
    }
    found.sort_by(|(a, x), (b, y)| a.cmp(b).then_with(|| x.name.to_lowercase().cmp(&y.name.to_lowercase())));
    found.truncate(limit);
    found
        .into_iter()
        .map(|(_, mut person)| {
            person.servers = mutual(cache, order, person.id).0;
            person
        })
        .collect()
}

/// The color of the highest role that has one, like names in Discord.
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
    /// Whether the bot could take it away (or give it): below its own
    /// highest role, not managed by an integration, with Manage Roles.
    pub manageable: bool,
}

/// Something someone is doing, as Discord's profile shows it in a card.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ActivityCard {
    /// "Playing", or "Listening to Spotify" for music and the like.
    pub heading: String,
    pub title: String,
    pub details: Option<String>,
    pub state: Option<String>,
    /// When it started, in milliseconds since the epoch.
    pub started: Option<u64>,
    pub image_url: Option<String>,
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
    pub verified: bool,
    pub badges: Vec<Badge>,
    /// `None` without the Presence intent.
    pub presence: Option<Presence>,
    /// Their custom status, with its emoji if it's a plain one.
    pub custom_status: Option<String>,
    /// What they're doing, besides the custom status.
    pub activities: Vec<ActivityCard>,
    /// Highest first. @everyone isn't listed.
    pub roles: Vec<RoleChip>,
    /// Roles the bot could give them: below its own highest role, and only
    /// if it has Manage Roles.
    pub assignable: Vec<RoleChip>,
    /// When they made their account and joined the server, in microseconds.
    pub created: i64,
    pub joined: Option<i64>,
    /// The server it was opened from; `None` from a DM.
    pub guild: Option<GuildSummary>,
    pub banner_url: Option<String>,
    /// The color shown when there's no banner, as 0xRRGGBB.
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
    guild: Option<Id<GuildMarker>>,
    user: Id<UserMarker>,
    viewer: Id<UserMarker>,
    presences: bool,
    fetched: Option<&Fetched>,
) -> Option<Profile> {
    let member = match guild.and_then(|guild| cache.member(guild, user)) {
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
    let summary = match guild {
        Some(guild) => Some(guilds::guild(cache, guild)?),
        None => None,
    };
    let member_roles = member.as_ref().map_or(&[][..], |member| &member.roles[..]);
    let name = member
        .as_ref()
        .and_then(|member| member.nick.as_deref())
        .or(account.global_name.as_deref())
        .unwrap_or(&account.name)
        .to_owned();
    let username = username(&account.name, account.discriminator);
    let avatar_url = match guild.zip(member.as_ref().and_then(|member| member.avatar)) {
        Some((guild, hash)) => member_avatar_url(guild, user, hash, 256),
        None => avatar_url(user, account.avatar, 256),
    };

    let (presence, custom_status, activities) = if presences {
        // Out of a server, their status in any server that says.
        let found = match guild {
            Some(guild) => cache.presence(guild, user),
            None => cache.iter().guilds().find_map(|cached| cache.presence(cached.id(), user)),
        };
        match found {
            Some(presence) => (
                Some(Presence::from_status(presence.status())),
                custom_status(presence.activities()),
                presence.activities().iter().filter_map(activity_card).collect(),
            ),
            None => (Some(Presence::Offline), None, Vec::new()),
        }
    } else {
        (None, None, Vec::new())
    };

    let mut all_roles: Vec<_> = guild
        .and_then(|guild| cache.guild_roles(guild))
        .map(|ids| ids.iter().filter_map(|id| cache.role(*id)).map(|role| role.resource().clone()).collect())
        .unwrap_or_default();
    all_roles.sort_by_key(|role| (Reverse(role.position), role.id));

    let owner = guild.and_then(|guild| cache.guild(guild)).is_some_and(|guild| guild.owner_id() == viewer);
    let can_manage = guild.is_some_and(|guild| {
        cache.permissions().root(viewer, guild).is_ok_and(|permissions| permissions.contains(Permissions::MANAGE_ROLES))
    });
    // Bots can only hand out and take away roles below their own highest one.
    let highest = guild.and_then(|guild| cache.member(guild, viewer)).map_or(0, |me| {
        all_roles.iter().filter(|role| me.roles().contains(&role.id)).map(|role| role.position).max().unwrap_or(0)
    });
    let manageable = |role: &twilight_model::guild::Role| {
        can_manage && Some(role.id.cast()) != guild && !role.managed && (owner || role.position < highest)
    };
    let chip = |role: &twilight_model::guild::Role| RoleChip {
        id: role.id,
        name: role.name.clone(),
        color: (role.colors.primary_color != 0).then_some(role.colors.primary_color),
        manageable: manageable(role),
    };
    let roles = all_roles.iter().filter(|role| member_roles.contains(&role.id)).map(chip).collect();

    let mut mutual: Vec<GuildSummary> = cache
        .iter()
        .guilds()
        .map(|cached| cached.id())
        .filter(|id| Some(*id) == guild || cache.member(*id, user).is_some())
        .filter_map(|id| guilds::guild(cache, id))
        .collect();
    mutual.sort_by_key(|summary| (Some(summary.id) != guild, summary.name.to_lowercase()));

    // Roles only go to people in the server.
    let assignable = if member.is_some() {
        all_roles.iter().filter(|role| manageable(role) && !member_roles.contains(&role.id)).map(chip).collect()
    } else {
        Vec::new()
    };

    Some(Profile {
        id: user,
        name,
        username,
        avatar_url,
        bot: account.bot,
        verified: verified_bot(account),
        badges: badges(account.public_flags),
        presence,
        custom_status,
        activities,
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

/// Their custom status, the way Discord words it.
fn custom_status(activities: &[Activity]) -> Option<String> {
    let custom = activities.iter().find(|activity| activity.kind == ActivityType::Custom)?;
    let emoji = custom.emoji.as_ref().filter(|emoji| emoji.id.is_none()).map(|emoji| emoji.name.as_str());
    let text = [emoji, custom.state.as_deref()].into_iter().flatten().collect::<Vec<_>>().join(" ");
    (!text.is_empty()).then_some(text)
}

/// A card for anything but a custom status.
fn activity_card(activity: &Activity) -> Option<ActivityCard> {
    let nonempty = |text: &Option<String>| text.clone().filter(|text| !text.trim().is_empty());
    let (heading, title, details) = match activity.kind {
        ActivityType::Custom => return None,
        ActivityType::Playing => ("Playing".to_owned(), activity.name.clone(), nonempty(&activity.details)),
        ActivityType::Competing => ("Competing in".to_owned(), activity.name.clone(), nonempty(&activity.details)),
        // Music and videos lead with what's on, under the app's name.
        kind => {
            let verb = match kind {
                ActivityType::Streaming => "Streaming",
                ActivityType::Listening => "Listening to",
                ActivityType::Watching => "Watching",
                _ => "",
            };
            let heading = format!("{verb} {}", activity.name).trim().to_owned();
            match nonempty(&activity.details) {
                Some(details) => (heading, details, None),
                None => (heading, activity.name.clone(), None),
            }
        }
    };
    let image_url = activity
        .assets
        .as_ref()
        .and_then(|assets| assets.large_image.as_deref())
        .and_then(|asset| asset_url(activity.application_id.map(|id| id.get()), asset));
    Some(ActivityCard {
        heading,
        title,
        details,
        state: nonempty(&activity.state),
        started: activity.timestamps.as_ref().and_then(|timestamps| timestamps.start),
        image_url,
    })
}

/// Where an activity's picture is: an app asset, or one of the prefixed
/// kinds Discord proxies.
fn asset_url(application: Option<u64>, asset: &str) -> Option<String> {
    if let Some(path) = asset.strip_prefix("mp:") {
        return Some(format!("https://media.discordapp.net/{path}"));
    }
    if let Some(id) = asset.strip_prefix("spotify:") {
        return Some(format!("https://i.scdn.co/image/{id}"));
    }
    if asset.contains(':') {
        return None;
    }
    application.map(|application| format!("https://cdn.discordapp.com/app-assets/{application}/{asset}.png?size=128"))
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
                verified: false,
                presence,
                activity: None,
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
            role(3, "Color", 7, 0x0000ff, false),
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
        let activity = |kind, name: &str, details: Option<&str>, state: Option<&str>| {
            serde_json::from_value::<Activity>(serde_json::json!({
                "type": u8::from(kind), "name": name, "details": details, "state": state,
                "application_id": "42", "assets": {"large_image": "cover"},
            }))
            .unwrap()
        };
        let playing = activity_card(&activity(ActivityType::Playing, "Essential Mod", Some("Minecraft 26.3"), Some("On Server"))).unwrap();
        assert_eq!((playing.heading.as_str(), playing.title.as_str()), ("Playing", "Essential Mod"));
        assert_eq!(playing.details.as_deref(), Some("Minecraft 26.3"));
        assert_eq!(playing.image_url.as_deref(), Some("https://cdn.discordapp.com/app-assets/42/cover.png?size=128"));
        let music = activity_card(&activity(ActivityType::Listening, "Spotify", Some("Song"), Some("Artist"))).unwrap();
        assert_eq!((music.heading.as_str(), music.title.as_str()), ("Listening to Spotify", "Song"));
        assert_eq!(activity_card(&activity(ActivityType::Custom, "Custom Status", None, Some("exams"))), None);
        assert_eq!(
            custom_status(&[
                activity(ActivityType::Listening, "Spotify", None, None),
                activity(ActivityType::Custom, "Custom Status", None, Some("exams")),
            ])
            .as_deref(),
            Some("exams")
        );
        assert_eq!(custom_status(&[activity(ActivityType::Playing, "/help", None, None)]), None);
        let line = activity_line(&[activity(ActivityType::Listening, "Spotify", Some("Song"), None)]).unwrap();
        assert_eq!((line.verb, line.text.as_str()), ("Listening to", "Spotify"));
        let line = activity_line(&[
            activity(ActivityType::Playing, "Minecraft", None, None),
            activity(ActivityType::Custom, "Custom Status", None, Some("exams")),
        ])
        .unwrap();
        assert_eq!((line.verb, line.text.as_str()), ("", "exams"));
    }

    #[test]
    fn badges_follow_discords_order() {
        let flags = UserFlags::PREMIUM_EARLY_SUPPORTER | UserFlags::HYPESQUAD_ONLINE_HOUSE_3 | UserFlags::STAFF | UserFlags::VERIFIED_BOT;
        let names: Vec<_> = badges(Some(flags)).iter().map(|badge| badge.name).collect();
        assert_eq!(names, ["Discord Staff", "HypeSquad Balance", "Early Supporter"]);
        assert!(badges(None).is_empty());
    }

    #[test]
    fn without_presences_everyone_is_listed_as_members() {
        let roles = [role(1, "Staff", 1, 0, true)];
        let members = vec![member(10, "b", &[], None), member(11, "a", &[1], None), member(12, "c", &[], None)];
        assert_eq!(layout(&group_members(members, &roles)), ["Staff 1", "  a None", "Members 2", "  b None", "  c None"]);
    }
}
