//! The audit log: who did what in the server, newest first, filtered by
//! person or kind, with what changed under each entry.

use std::collections::{HashMap, HashSet};

use botcord_core::{
    audit_log::{self, ACTIONS, AuditEntry, Sign, Target, Tone},
    messages::{self, avatar_url},
    session::Cache,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;
use jiff::tz::TimeZone;
use twilight_model::{
    id::{
        Id,
        marker::{GuildMarker, UserMarker},
    },
    user::User,
};

use super::{ServerSettings, solid_button};
use crate::{
    theme::ActiveColors,
    ui::{avatar::Avatar, context_menu::MenuItem},
};

#[derive(Default)]
pub(super) struct AuditPage {
    entries: Vec<AuditEntry>,
    /// The people the pages named, for those not in the cache.
    users: HashMap<Id<UserMarker>, User>,
    loading: bool,
    /// The last page was full, so there may be older entries.
    more: bool,
    user: Option<Id<UserMarker>>,
    action: Option<u16>,
    /// The entries opened to show what changed.
    open: HashSet<String>,
}

impl AuditPage {
    pub fn clear(&mut self) {
        *self = Self::default();
    }
}

/// A person's name in the server: nickname, display name or username.
pub(super) fn person(cache: &Cache, guild: Id<GuildMarker>, users: &HashMap<Id<UserMarker>, User>, user: Id<UserMarker>) -> (String, Option<u32>, String) {
    let member = cache.member(guild, user);
    let color = member.as_ref().and_then(|member| botcord_core::members::role_color(cache, member.roles()));
    let account = cache.user(user).map(|user| (user.name.clone(), user.global_name.clone(), user.avatar)).or_else(|| users.get(&user).map(|user| (user.name.clone(), user.global_name.clone(), user.avatar)));
    let avatar = avatar_url(user, account.as_ref().and_then(|(_, _, avatar)| *avatar), 64);
    let name = member
        .as_ref()
        .and_then(|member| member.nick().map(str::to_owned))
        .or_else(|| account.as_ref().and_then(|(_, global, _)| global.clone()))
        .or_else(|| account.as_ref().map(|(name, _, _)| name.clone()))
        .unwrap_or_else(|| format!("Unknown user {user}"));
    (name, color, avatar)
}

/// "in <#123>" with the channel's name put in.
fn readable(text: &str, cache: &Cache) -> String {
    let mut out = String::new();
    let mut rest = text;
    while let Some(start) = rest.find("<#") {
        out.push_str(&rest[..start]);
        let after = &rest[start + 2..];
        match after.find('>').and_then(|end| after[..end].parse::<u64>().ok().filter(|id| *id != 0).map(|id| (end, id))) {
            Some((end, id)) => {
                let name = cache.channel(Id::new(id)).and_then(|channel| channel.name.clone()).unwrap_or_else(|| "deleted-channel".into());
                out.push('#');
                out.push_str(&name);
                rest = &after[end + 1..];
            }
            None => {
                out.push_str("<#");
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

impl ServerSettings {
    /// Fetches the newest entries, or the next older page with `more`.
    pub(super) fn load_audit(&mut self, more: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(guild) = self.guild else { return };
        let Some(api) = self.session.read(cx).api() else { return };
        if !self.powers(cx).is_some_and(|powers| powers.can(super::Section::AuditLog.needs())) {
            return;
        }
        let page = &mut self.audit;
        if !more {
            page.entries.clear();
            page.open.clear();
        }
        page.loading = true;
        let before = more.then(|| page.entries.last().map(|entry| entry.id.clone())).flatten();
        let call = audit_log::fetch(&api, guild, page.user, page.action, before.as_deref());
        let (user, action) = (page.user, page.action);
        self.run(call, move |this, fetched, _, _| {
            let page = &mut this.audit;
            page.loading = false;
            // A filter changed while this was on its way.
            if (page.user, page.action) != (user, action) {
                return;
            }
            page.more = fetched.audit_log_entries.len() >= 50;
            page.users.extend(fetched.users.into_iter().map(|user| (user.id, user)));
            let known: HashSet<String> = page.entries.iter().map(|entry| entry.id.clone()).collect();
            page.entries.extend(fetched.audit_log_entries.into_iter().filter(|entry| !known.contains(&entry.id)));
        }, window, cx);
    }

    fn audit_filter(&mut self, user: Option<Option<Id<UserMarker>>>, action: Option<Option<u16>>, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(user) = user {
            self.audit.user = user;
        }
        if let Some(action) = action {
            self.audit.action = action;
        }
        self.load_audit(false, window, cx);
        cx.notify();
    }

    pub(super) fn render_audit_log(&self, guild: Id<GuildMarker>, allowed: bool, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let Some(cache) = self.session.read(cx).cache().cloned() else { return div().into_any_element() };
        let page = &self.audit;
        let entity = cx.entity().downgrade();

        // Everyone who shows up as doing something, for the user filter.
        let mut actors: Vec<(Id<UserMarker>, String)> = page
            .entries
            .iter()
            .filter_map(AuditEntry::actor)
            .chain(page.user)
            .collect::<HashSet<_>>()
            .into_iter()
            .map(|user| (user, person(&cache, guild, &page.users, user).0))
            .collect();
        actors.sort_by_key(|(_, name)| name.to_lowercase());
        let user_label = page.user.map(|user| person(&cache, guild, &page.users, user).0).unwrap_or_else(|| "All".into());
        let action_label = page.action.and_then(|action| ACTIONS.iter().find(|(_, kind)| *kind == action)).map(|(name, _)| *name).unwrap_or("All");

        let user_entity = entity.clone();
        let user_select = self.select(
            "audit-user",
            format!("User: {user_label}"),
            move |_| {
                std::iter::once((None, "All".to_owned()))
                    .chain(actors.iter().map(|(id, name)| (Some(*id), name.clone())))
                    .map(|(id, name)| {
                        let entity = user_entity.clone();
                        MenuItem::action(name, move |window, cx| {
                            entity.update(cx, |this, cx| this.audit_filter(Some(id), None, window, cx)).ok();
                        })
                    })
                    .collect()
            },
            allowed,
            cx,
        );
        let action_entity = entity.clone();
        let action_select = self.select(
            "audit-action",
            format!("Action: {action_label}"),
            move |_| {
                std::iter::once(("All", None))
                    .chain(ACTIONS.iter().map(|(name, kind)| (*name, Some(*kind))))
                    .map(|(name, kind)| {
                        let entity = action_entity.clone();
                        MenuItem::action(name, move |window, cx| {
                            entity.update(cx, |this, cx| this.audit_filter(None, Some(kind), window, cx)).ok();
                        })
                    })
                    .collect()
            },
            allowed,
            cx,
        );

        let now = messages::now_micros();
        let tz = TimeZone::system();
        let rows: Vec<AnyElement> = page.entries.iter().map(|entry| self.audit_row(entry, guild, &cache, now, &tz, cx).into_any_element()).collect();
        let empty = rows.is_empty() && !page.loading && allowed;
        let filtered = page.user.is_some() || page.action.is_some();

        div()
            .flex()
            .flex_col()
            .child(
                div()
                    .flex()
                    .items_center()
                    .justify_between()
                    .gap(px(16.))
                    .mb(px(20.))
                    .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).child("Audit Log"))
                    .child(div().flex().gap(px(8.)).child(div().w(px(200.)).child(user_select)).child(div().w(px(220.)).child(action_select))),
            )
            .child(div().flex().flex_col().gap(px(8.)).children(rows))
            .when(empty, |this| {
                this.child(
                    div()
                        .py(px(48.))
                        .flex()
                        .flex_col()
                        .items_center()
                        .gap(px(8.))
                        .text_color(c.text_muted)
                        .child(Icon::new(IconName::ScrollText).size(px(40.)))
                        .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text).child("No logs yet"))
                        .child(div().text_size(px(14.)).child(if filtered { "Nothing matches these filters." } else { "Changes made in this server will show up here." })),
                )
            })
            .when(page.loading, |this| this.child(div().py(px(20.)).flex().justify_center().text_size(px(14.)).text_color(c.text_muted).child("Loading…")))
            .when(page.more && !page.loading, |this| {
                this.child(
                    div().mt(px(16.)).flex().justify_center().child(solid_button("audit-more", "Load More", c.card).on_click(cx.listener(|this, _, window, cx| {
                        this.load_audit(true, window, cx);
                        cx.notify();
                    }))),
                )
            })
            .when(allowed, |this| this.child(div().mt(px(20.)).text_size(px(12.)).text_color(c.text_muted).child("Discord keeps entries for 45 days.")))
            .into_any_element()
    }

    fn audit_row(&self, entry: &AuditEntry, guild: Id<GuildMarker>, cache: &Cache, now: i64, tz: &TimeZone, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let users = &self.audit.users;
        let line = entry.line();
        let (tone, icon) = match line.tone {
            Tone::Create => (rgb(0x248046), IconName::Plus),
            Tone::Update => (rgb(0xb9851a), IconName::Pencil),
            Tone::Delete => (rgb(0xda373c), IconName::Trash),
        };
        let (actor, actor_color, avatar) = match entry.actor() {
            Some(user) => person(cache, guild, users, user),
            None => ("Someone".into(), None, String::new()),
        };
        let color_of = |color: Option<u32>| color.map(|color| Hsla::from(rgb(color))).unwrap_or(c.text);
        let (target, target_color) = match &line.target {
            Target::User(user) => {
                let (name, color, _) = person(cache, guild, users, *user);
                (Some(name), color_of(color))
            }
            Target::Role(role) => match cache.role(*role) {
                Some(role) => (Some(format!("@{}", role.name)), color_of(Some(role.colors.primary_color).filter(|color| *color != 0))),
                None => (Some("a deleted role".into()), c.text),
            },
            Target::Channel(channel) => (Some(cache.channel(*channel).and_then(|channel| channel.name.clone()).map(|name| format!("#{name}")).unwrap_or_else(|| "a deleted channel".into())), c.text),
            Target::Named(name) => (Some(name.clone()), c.text),
            Target::None => (None, c.text),
        };
        let details = entry.details();
        let reason = entry.reason.clone().filter(|reason| !reason.trim().is_empty());
        let expandable = !details.is_empty() || reason.is_some();
        let open = expandable && self.audit.open.contains(&entry.id);
        let time = entry.time_ms().map(|ms| messages::format_timestamp(ms * 1000, now, tz)).unwrap_or_default();
        let id = entry.id.clone();
        let seed = entry.actor().map(|user| user.get()).unwrap_or(0);

        let words = div()
            .flex()
            .flex_wrap()
            .items_baseline()
            .gap_x(px(4.))
            .text_size(px(15.))
            .child(div().font_weight(FontWeight::SEMIBOLD).text_color(color_of(actor_color)).child(actor.clone()))
            .child(div().text_color(c.text_muted).child(line.verb))
            .children(target.map(|target| div().font_weight(FontWeight::SEMIBOLD).text_color(target_color).child(target)))
            .children(line.tail.map(|tail| div().text_color(c.text_muted).child(readable(&tail, cache))));

        div()
            .id(SharedString::from(format!("audit-{id}")))
            .rounded(px(8.))
            .bg(c.sidebar)
            .border_1()
            .border_color(if open { c.border } else { c.sidebar })
            .flex()
            .flex_col()
            .child(
                div()
                    .id(SharedString::from(format!("audit-head-{id}")))
                    .px(px(16.))
                    .py(px(12.))
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .when(expandable, |this| {
                        let id = id.clone();
                        this.cursor_pointer().hover(move |style| style.bg(c.hover)).rounded(px(8.)).on_click(cx.listener(move |this, _, _, cx| {
                            if !this.audit.open.remove(&id) {
                                this.audit.open.insert(id.clone());
                            }
                            cx.notify();
                        }))
                    })
                    .child(
                        div()
                            .relative()
                            .flex_none()
                            .size(px(40.))
                            .child(Avatar::new(avatar, actor, seed).size(px(40.)))
                            .child(
                                div()
                                    .absolute()
                                    .right(px(-4.))
                                    .bottom(px(-4.))
                                    .size(px(20.))
                                    .rounded_full()
                                    .border_2()
                                    .border_color(c.sidebar)
                                    .bg(tone)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .text_color(rgb(0xffffff))
                                    .child(Icon::new(icon).size(px(11.))),
                            ),
                    )
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.)).child(words).child(div().text_size(px(12.)).text_color(c.text_muted).child(time)))
                    .when(expandable, |this| this.child(Icon::new(if open { IconName::ChevronUp } else { IconName::ChevronDown }).size(px(18.)).text_color(c.text_muted))),
            )
            .when(open, |this| {
                this.child(
                    div()
                        .px(px(16.))
                        .pt(px(10.))
                        .pb(px(14.))
                        .ml(px(54.))
                        .flex()
                        .flex_col()
                        .gap(px(6.))
                        .text_size(px(14.))
                        .children(details.into_iter().map(|detail| {
                            let (mark, color): (&str, Hsla) = match detail.sign {
                                Sign::Added => ("+", rgb(0x23a55a).into()),
                                Sign::Removed => ("−", rgb(0xf23f43).into()),
                                Sign::Changed => ("•", c.text_muted),
                            };
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(div().w(px(10.)).flex_none().font_weight(FontWeight::BOLD).text_color(color).child(mark))
                                .child(div().flex_1().min_w_0().child(readable(&detail.text, cache)))
                        }))
                        .children(reason.map(|reason| {
                            div()
                                .mt(px(4.))
                                .flex()
                                .gap(px(6.))
                                .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).text_color(c.text_muted).child("Reason:"))
                                .child(div().flex_1().min_w_0().child(reason))
                        })),
                )
            })
    }
}
