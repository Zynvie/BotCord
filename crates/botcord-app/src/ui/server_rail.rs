use botcord_core::guilds;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use super::{
    context_menu::{self, MenuItem},
    scroll_list::ScrollList,
    tooltip::{Side, Tooltip, TooltipExt as _},
};
use crate::{assets::LOGO, session::SessionModel, theme::ActiveColors};

const TILE: f32 = 48.;
/// A critically damped spring: quick, with no wobble.
const SHAPE_SPRING: SpringConfig = SpringConfig::new(700., 53., 1.);
/// The pill on the left bounces a little, like Discord's.
const PILL_SPRING: SpringConfig = SpringConfig::new(600., 34., 1.);

/// The column of server icons on the far left.
#[derive(IntoElement)]
pub struct ServerRail {
    pub session: Entity<SessionModel>,
}

impl RenderOnce for ServerRail {
    fn render(self, window: &mut Window, cx: &mut App) -> impl IntoElement {
        let c = cx.colors();
        let model = self.session.read(cx);
        let selected = model.selected_guild;
        let home_open = model.home;
        let servers = model
            .cache()
            .map(|cache| {
                model
                    .guild_order
                    .iter()
                    .filter_map(|id| guilds::guild(cache, *id))
                    .collect::<Vec<_>>()
            })
            .unwrap_or_default();

        // Like Discord, DMs with something new wait under the home button,
        // except on the home screen, which lists them anyway.
        let unread_dms: Vec<_> = if home_open {
            Vec::new()
        } else {
            model.unread_dms().into_iter().take(5).map(|(dm, mentions)| (dm.channel, dm.name.clone(), dm.avatar_url(96), mentions)).collect()
        };
        let session = self.session.clone();
        let home = ServerTile::new("home", window, cx)
            .tooltip("Direct Messages")
            .on_click(move |cx| session.update(cx, |session, cx| session.open_home(cx)))
            .render(home_open, c.card, c.accent, cx)
            .child(svg().path(LOGO).w(px(28.)).h(px(21.)).text_color(c.text));
        let unread_dms = unread_dms.into_iter().map(|(channel, name, avatar, mentions)| {
            let session = self.session.clone();
            let initials = guilds::initials(&name);
            ServerTile::new(format!("dm-{channel}"), window, cx)
                .tooltip(name)
                .unread(true, mentions)
                .on_click(move |cx| session.update(cx, |session, cx| session.open_dm(twilight_model::id::Id::new(channel), cx)))
                .on_menu({
                    let session = self.session.clone();
                    move |at, window, cx| {
                        let items = super::channel_sidebar::channel_menu(&session, None, twilight_model::id::Id::new(channel), cx);
                        context_menu::open(items, at, window, cx);
                    }
                })
                .render(false, c.card, c.accent, cx)
                .font_weight(FontWeight::SEMIBOLD)
                .text_size(px(15.))
                .icon(Some(SharedString::from(avatar)), initials)
        });

        let list = div()
            .w(px(72.))
            .flex()
            .flex_col()
            .items_center()
            .gap_2()
            .pt(px(6.))
            .pb_2()
            .child(home)
            .children(unread_dms)
            .child(div().w(px(32.)).h(px(2.)).flex_none().rounded(px(1.)).bg(c.border))
            .children(servers.into_iter().map(|server| {
                let id = server.id;
                let session = self.session.clone();
                let (unread, mentions) = self.session.read(cx).guild_unread(id);
                ServerTile::new(format!("guild-{id}"), window, cx)
                    .tooltip(server.name.clone())
                    .unread(unread, mentions)
                    .on_click(move |cx| session.update(cx, |session, cx| session.select_guild(id, cx)))
                    .on_menu({
                        let session = self.session.clone();
                        move |at, window, cx| {
                            let items = server_menu(&session, id, cx);
                            context_menu::open(items, at, window, cx);
                        }
                    })
                    .render(!home_open && selected == Some(id), c.card, c.accent, cx)
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(15.))
                    .icon(server.icon_url.map(SharedString::from), guilds::initials(&server.name))
            }));

        // Ends above the floating user panel instead of scrolling behind it.
        div()
            .w(px(72.))
            .h_full()
            .flex_none()
            .flex()
            .flex_col()
            .child(div().flex_1().min_h_0().mb(px(super::left_column_bottom_space(cx))).child(ScrollList::new("server-rail", list)))
    }
}

/// Right-clicking a server: its settings, mark it read, mute it, copy its ID.
pub(super) fn server_menu(session: &Entity<SessionModel>, guild: twilight_model::id::Id<twilight_model::id::marker::GuildMarker>, cx: &App) -> Vec<MenuItem> {
    let model = session.read(cx);
    let (unread, mentions) = model.guild_unread(guild);
    let muted = model.mutes.guild(guild.get());
    let mut items = vec![
        MenuItem::action("Server Settings", move |window, cx| super::server_settings::open(guild, window, cx)).icon(gpui_kit::assets::IconName::Settings),
        MenuItem::action("Edit Server Profile", move |window, cx| super::server_settings::open_profile(guild, window, cx)).icon(gpui_kit::assets::IconName::CircleUser),
        MenuItem::Separator,
    ];
    let manages = model.cache().zip(model.viewer()).is_some_and(|(cache, viewer)| botcord_core::channel_settings::can_manage_channels(cache, guild, viewer));
    if manages {
        items.push(MenuItem::action("Create Channel", move |window, cx| super::channel_admin::create(guild, None, false, window, cx)).icon(gpui_kit::assets::IconName::Plus));
        items.push(MenuItem::action("Create Category", move |window, cx| super::channel_admin::create(guild, None, true, window, cx)).icon(gpui_kit::assets::IconName::FolderPlus));
        items.push(MenuItem::Separator);
    }
    if unread || mentions > 0 {
        let session = session.clone();
        items.push(MenuItem::action("Mark As Read", move |_, cx| session.update(cx, |session, cx| session.mark_guild_read(guild, cx))).icon(gpui_kit::assets::IconName::Check));
        items.push(MenuItem::Separator);
    }
    let mute = session.clone();
    items.push(
        MenuItem::action(if muted { "Unmute Server" } else { "Mute Server" }, move |_, cx| mute.update(cx, |session, cx| session.set_guild_muted(guild, !muted, cx)))
            .icon(if muted { gpui_kit::assets::IconName::Bell } else { gpui_kit::assets::IconName::BellOff }),
    );
    items.push(MenuItem::Separator);
    items.push(MenuItem::copy("Copy Server ID", guild.to_string()).icon(gpui_kit::assets::IconName::IdCard));
    items
}

type ClickHandler = Box<dyn Fn(&mut App)>;
type MenuHandler = Box<dyn Fn(Point<Pixels>, &mut Window, &mut App)>;

/// One round button in the server bar. It turns into a rounded square and
/// grows a pill on its left when hovered or selected, springing between the
/// two instead of snapping.
struct ServerTile {
    id: SharedString,
    hovered: Entity<bool>,
    tooltip: Option<Tooltip>,
    on_click: Option<ClickHandler>,
    on_menu: Option<MenuHandler>,
    unread: bool,
    mentions: u32,
}

impl ServerTile {
    fn new(id: impl Into<SharedString>, window: &mut Window, cx: &mut App) -> Self {
        let id = id.into();
        let hovered = window.use_keyed_state(SharedString::from(format!("{id}-hovered")), cx, |_, _| false);
        Self { id, hovered, tooltip: None, on_click: None, on_menu: None, unread: false, mentions: 0 }
    }

    fn tooltip(mut self, text: impl Into<SharedString>) -> Self {
        self.tooltip = Some(Tooltip::text(text).side(Side::Right).gap(px(14.)));
        self
    }

    /// Something new in the server: a short pill, and a count of mentions.
    fn unread(mut self, unread: bool, mentions: u32) -> Self {
        self.unread = unread || mentions > 0;
        self.mentions = mentions;
        self
    }

    fn on_click(mut self, handler: impl Fn(&mut App) + 'static) -> Self {
        self.on_click = Some(Box::new(handler));
        self
    }

    /// What right-clicking it does, given where.
    fn on_menu(mut self, handler: impl Fn(Point<Pixels>, &mut Window, &mut App) + 'static) -> Self {
        self.on_menu = Some(Box::new(handler));
        self
    }

    /// Lays out the tile; the caller adds what goes inside it.
    fn render(self, selected: bool, idle_bg: Hsla, active_bg: Hsla, cx: &App) -> TileContent {
        let c = cx.colors();
        let hovered = *self.hovered.read(cx);
        let active = selected || hovered;
        let pill_height = if selected {
            40.
        } else if hovered {
            20.
        } else if self.unread {
            8.
        } else {
            0.
        };
        let hovered_state = self.hovered.clone();
        let tooltip = self.tooltip;
        let on_click = self.on_click;
        let on_menu = self.on_menu;

        let pill = div()
            .absolute()
            .left_0()
            .w(px(4.))
            .rounded_r(px(4.))
            .bg(c.text)
            .with_spring(
                SharedString::from(format!("{}-pill", self.id)),
                SpringAnimation::new(PILL_SPRING).to(pill_height),
                |pill, height: f32| {
                    let height = height.max(0.);
                    pill.top(px((TILE - height) / 2.))
                        .h(px(height))
                        // Half the width while it's tiny, so it slides in from the edge.
                        .w(px((height / 2.).min(4.)))
                },
            );

        let tile = div()
            .id(self.id.clone())
            .size(px(TILE))
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .on_hover(move |is_hovered, _, cx| {
                hovered_state.update(cx, |hovered, cx| {
                    if *hovered != *is_hovered {
                        *hovered = *is_hovered;
                        cx.notify();
                    }
                })
            })
            .when_some(on_click, |tile, on_click| tile.on_click(move |_, _, cx| on_click(cx)))
            .when_some(on_menu, |tile, on_menu| {
                tile.on_mouse_down(MouseButton::Right, move |event, window, cx| {
                    cx.stop_propagation();
                    on_menu(event.position, window, cx);
                })
            });

        let badge = (self.mentions > 0).then(|| div().absolute().right(px(8.)).bottom(px(-4.)).child(mention_badge(self.mentions, cx)).into_any_element());
        TileContent { id: self.id, tooltip, active, idle_bg, active_bg, pill, tile, badge }
    }
}

/// A [`ServerTile`] waiting for its contents.
struct TileContent {
    id: SharedString,
    tooltip: Option<Tooltip>,
    active: bool,
    idle_bg: Hsla,
    active_bg: Hsla,
    pill: SpringAnimationElement<Div>,
    tile: Stateful<Div>,
    badge: Option<AnyElement>,
}

impl TileContent {
    fn child(mut self, child: impl IntoElement) -> impl IntoElement {
        self.tile = self.tile.child(child);
        self.build(None::<fn(Pixels) -> AnyElement>)
    }

    /// `picture` draws a picture covering the tile, given its corner radius
    /// for this frame.
    fn build(self, picture: Option<impl Fn(Pixels) -> AnyElement + 'static>) -> impl IntoElement {
        let (idle_bg, active_bg) = (self.idle_bg, self.active_bg);
        let tile = self.tile.with_spring(
            SharedString::from(format!("{}-shape", self.id)),
            SpringAnimation::new(SHAPE_SPRING).to(self.active),
            move |tile, phase: AnimationPhase| {
                let t = phase.0.clamp(0., 1.);
                let radius = px(24. - 8. * t);
                tile.rounded(radius)
                    .bg(mix(idle_bg, active_bg, t))
                    .when_some(picture.as_ref(), |tile, picture| tile.child(picture(radius)))
            },
        );

        let tile = match self.tooltip {
            Some(tooltip) => tile.with_tooltip(SharedString::from(format!("{}-tooltip", self.id)), tooltip).into_any_element(),
            None => tile.into_any_element(),
        };

        div()
            .relative()
            .w(px(72.))
            .flex_none()
            .flex()
            .justify_center()
            .child(self.pill)
            .child(tile)
            .children(self.badge)
    }

    fn font_weight(mut self, weight: FontWeight) -> Self {
        self.tile = self.tile.font_weight(weight);
        self
    }

    /// A server picture, rounded with the tile as it changes shape, or the
    /// server's initials while it loads or if it has none.
    fn icon(self, url: Option<SharedString>, initials: String) -> impl IntoElement {
        let Some(url) = url else { return self.child(initials).into_any_element() };
        let fallback = move || {
            div().size_full().flex().items_center().justify_center().child(initials.clone()).into_any_element()
        };
        self.build(Some(move |radius: Pixels| {
            img(url.clone())
                .size_full()
                .rounded(radius)
                .object_fit(ObjectFit::Cover)
                .with_loading(fallback.clone())
                .with_fallback(fallback.clone())
                .into_any_element()
        }))
        .into_any_element()
    }

    fn text_size(mut self, size: Pixels) -> Self {
        self.tile = self.tile.text_size(size);
        self
    }
}

/// Blends two colors; `t` of 0 is `from` and 1 is `to`.
fn mix(from: Hsla, to: Hsla, t: f32) -> Hsla {
    let (a, b) = (from.to_rgb(), to.to_rgb());
    let lerp = |x: f32, y: f32| x + (y - x) * t;
    Rgba { r: lerp(a.r, b.r), g: lerp(a.g, b.g), b: lerp(a.b, b.b), a: lerp(a.a, b.a) }.into()
}

/// A red count of mentions, ringed in the color behind it like Discord's.
fn mention_badge(count: u32, cx: &App) -> impl IntoElement + use<> {
    let c = cx.colors();
    let text = if count > 99 { "99+".to_string() } else { count.to_string() };
    div()
        .h(px(22.))
        .min_w(px(22.))
        .px(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .rounded_full()
        .border(px(3.))
        .border_color(c.base)
        .bg(c.danger)
        .text_color(white())
        .text_size(px(12.))
        .font_weight(FontWeight::BOLD)
        .child(text)
}
