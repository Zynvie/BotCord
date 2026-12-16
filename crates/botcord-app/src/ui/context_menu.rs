//! Right-click menus, drawn by BotCord itself since its window has no GPUI
//! Kit root. One menu is open at a time; anything can open it with [`open`].

use std::rc::Rc;

use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use crate::theme::ActiveColors;

type Run = Rc<dyn Fn(&mut Window, &mut App)>;
type Draw = Rc<dyn Fn(&mut Window, &mut App) -> AnyElement>;

/// One line of a menu.
pub enum MenuItem {
    Action(Action),
    /// Opens more items beside it on hover.
    Submenu { label: SharedString, icon: Option<IconName>, items: Vec<MenuItem> },
    Separator,
    /// Something drawn in place of a row, like a volume slider; drawn
    /// again whenever the menu is.
    Custom(Draw),
}

pub struct Action {
    label: SharedString,
    icon: Option<IconName>,
    danger: bool,
    run: Run,
}

impl MenuItem {
    pub fn action(label: impl Into<SharedString>, run: impl Fn(&mut Window, &mut App) + 'static) -> Self {
        Self::Action(Action { label: label.into(), icon: None, danger: false, run: Rc::new(run) })
    }

    pub fn custom(draw: impl Fn(&mut Window, &mut App) -> AnyElement + 'static) -> Self {
        Self::Custom(Rc::new(draw))
    }

    pub fn submenu(label: impl Into<SharedString>, items: Vec<MenuItem>) -> Self {
        Self::Submenu { label: label.into(), icon: None, items }
    }

    /// Copies `text` to the clipboard.
    pub fn copy(label: impl Into<SharedString>, text: impl Into<String>) -> Self {
        let text = text.into();
        Self::action(label, move |_, cx| cx.write_to_clipboard(ClipboardItem::new_string(text.clone()))).icon(IconName::Copy)
    }

    pub fn icon(mut self, icon: IconName) -> Self {
        match &mut self {
            Self::Action(action) => action.icon = Some(icon),
            Self::Submenu { icon: slot, .. } => *slot = Some(icon),
            Self::Separator | Self::Custom(_) => {}
        }
        self
    }

    /// Red, for things that delete or remove.
    pub fn danger(mut self) -> Self {
        if let Self::Action(action) = &mut self {
            action.danger = true;
        }
        self
    }
}

/// Removes separators at the ends and doubled ones, left when items in
/// between were not added.
fn tidy(items: Vec<MenuItem>) -> Vec<MenuItem> {
    let mut out: Vec<MenuItem> = Vec::with_capacity(items.len());
    for item in items {
        let separator = matches!(item, MenuItem::Separator);
        if separator && out.last().is_none_or(|last| matches!(last, MenuItem::Separator)) {
            continue;
        }
        out.push(item);
    }
    while out.last().is_some_and(|last| matches!(last, MenuItem::Separator)) {
        out.pop();
    }
    out
}

const WIDTH: f32 = 220.;
const ITEM_HEIGHT: f32 = 32.;

struct Opened {
    items: Rc<Vec<MenuItem>>,
    at: Point<Pixels>,
    /// Which corner of the menu sits at `at`.
    corner: Anchor,
    /// The submenu shown, by its item's place.
    submenu: Option<usize>,
    /// How wide the top list is.
    width: Pixels,
}

pub struct ContextMenu {
    opened: Option<Opened>,
    focus: FocusHandle,
}

struct Menus(Entity<ContextMenu>);

impl Global for Menus {}

impl ContextMenu {
    /// Makes the menu and lets [`open`] find it. The view that renders it
    /// draws it over everything.
    pub fn install(cx: &mut App) -> Entity<Self> {
        let menu = cx.new(|cx| {
            // Sliders in menus show settings as they change.
            cx.observe_global::<crate::settings::AppSettings>(|this: &mut Self, cx| {
                if this.opened.is_some() {
                    cx.notify();
                }
            })
            .detach();
            Self { opened: None, focus: cx.focus_handle() }
        });
        cx.set_global(Menus(menu.clone()));
        menu
    }

    fn close(&mut self, cx: &mut Context<Self>) {
        if self.opened.take().is_some() {
            cx.notify();
        }
    }
}

/// Opens a menu at `at`, replacing any open one. Does nothing if `items`
/// is empty.
pub fn open(items: Vec<MenuItem>, at: Point<Pixels>, window: &mut Window, cx: &mut App) {
    show(items, at, Anchor::TopLeft, window, cx);
}

/// Opens a menu just above `button`, lined up with its left edge, the way
/// tooltips sit over what they're about.
pub fn open_above(items: Vec<MenuItem>, button: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    show(items, point(button.left(), button.top() - px(8.)), Anchor::BottomLeft, window, cx);
}

/// Opens a menu just under `field`, as wide as it, the way a dropdown
/// opens.
pub fn open_under(items: Vec<MenuItem>, field: Bounds<Pixels>, window: &mut Window, cx: &mut App) {
    show_wide(items, field.bottom_left() + point(px(0.), px(4.)), Anchor::TopLeft, field.size.width.max(px(WIDTH)), window, cx);
}

fn show(items: Vec<MenuItem>, at: Point<Pixels>, corner: Anchor, window: &mut Window, cx: &mut App) {
    show_wide(items, at, corner, px(WIDTH), window, cx);
}

fn show_wide(items: Vec<MenuItem>, at: Point<Pixels>, corner: Anchor, width: Pixels, window: &mut Window, cx: &mut App) {
    let items = tidy(items);
    let Some(menu) = cx.try_global::<Menus>().map(|menus| menus.0.clone()) else { return };
    menu.update(cx, |menu, cx| {
        menu.opened = (!items.is_empty()).then(|| Opened { items: Rc::new(items), at, corner, submenu: None, width });
        menu.focus.focus(window, cx);
        cx.notify();
    });
}

impl Render for ContextMenu {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let Some(opened) = &self.opened else { return div().into_any_element() };
        // Submenus open to the left when there's no room on the right.
        let flip = opened.at.x + opened.width + px(WIDTH) + px(16.) > window.viewport_size().width;
        let list = self.list(opened.items.clone(), opened.submenu, flip, true, window, cx);
        let menu = div()
            .id("context-menu")
            .track_focus(&self.focus)
            .occlude()
            .on_mouse_down_out(cx.listener(|this, _, _, cx| this.close(cx)))
            .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                if event.keystroke.key == "escape" {
                    this.close(cx);
                    cx.stop_propagation();
                }
            }))
            .child(list);
        deferred(anchored().position(opened.at).anchor(opened.corner).snap_to_window_with_margin(px(8.)).child(menu)).with_priority(10).into_any_element()
    }
}

impl ContextMenu {
    /// A box of items. `top` is the menu itself, whose hovered submenu
    /// shows beside it.
    fn list(&self, items: Rc<Vec<MenuItem>>, submenu: Option<usize>, flip: bool, top: bool, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let rows: Vec<AnyElement> = (0..items.len())
            .map(|ix| match &items[ix] {
                MenuItem::Separator => div().mx_1().my_1().h(px(1.)).bg(c.border).into_any_element(),
                MenuItem::Custom(draw) => draw(window, cx),
                MenuItem::Action(action) => {
                    let run = action.run.clone();
                    let danger = action.danger;
                    row(("menu-item", ix + if top { 0 } else { 1000 }), action.label.clone(), action.icon, danger, cx)
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.close(cx);
                            run(window, cx);
                        }))
                        .when(top, |this| this.on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered && let Some(opened) = &mut this.opened && opened.submenu.is_some() {
                                opened.submenu = None;
                                cx.notify();
                            }
                        })))
                        .into_any_element()
                }
                MenuItem::Submenu { label, icon, .. } => {
                    let open = submenu == Some(ix);
                    let inner = match (&items[ix], open) {
                        (MenuItem::Submenu { items: inner, .. }, true) => Some(Rc::new(tidy_clone(inner))),
                        _ => None,
                    };
                    let side = inner.map(|inner| {
                        let list = self.list(inner, None, flip, false, window, cx);
                        div()
                            .absolute()
                            .top(px(-6.))
                            .when(!flip, |this| this.left(px(WIDTH) - px(4.)))
                            .when(flip, |this| this.right(px(WIDTH) - px(4.)))
                            .child(list)
                    });
                    // Its own icon is left out: the arrow goes there.
                    let _ = icon;
                    row(("menu-submenu", ix), label.clone(), Some(IconName::ChevronRight), false, cx)
                        .relative()
                        .when(open, |this| this.bg(c.accent).text_color(white()))
                        .on_hover(cx.listener(move |this, hovered: &bool, _, cx| {
                            if *hovered && let Some(opened) = &mut this.opened {
                                opened.submenu = Some(ix);
                                cx.notify();
                            }
                        }))
                        .children(side)
                        .into_any_element()
                }
            })
            .collect();
        // A long menu scrolls instead of running off the window; one with
        // submenus can't, as scrolling would cut them off.
        let scrolls = !items.iter().any(|item| matches!(item, MenuItem::Submenu { .. }));
        let tallest = window.viewport_size().height - px(16.);
        div()
            .id(if top { "menu-list" } else { "menu-sublist" })
            .when(scrolls, |this| this.max_h(tallest).overflow_y_scroll())
            .w(if top { self.opened.as_ref().map_or(px(WIDTH), |opened| opened.width) } else { px(WIDTH) })
            .p(px(6.))
            .rounded(px(8.))
            .bg(c.tooltip)
            .border_1()
            .border_color(c.border)
            .shadow_lg()
            .text_size(px(14.))
            .child(div().flex().flex_col().children(rows))
    }
}

/// Submenus are built from borrowed items; their actions are shared.
fn tidy_clone(items: &[MenuItem]) -> Vec<MenuItem> {
    items
        .iter()
        .map(|item| match item {
            MenuItem::Action(action) => MenuItem::Action(Action {
                label: action.label.clone(),
                icon: action.icon,
                danger: action.danger,
                run: action.run.clone(),
            }),
            MenuItem::Submenu { label, icon, items } => MenuItem::Submenu { label: label.clone(), icon: *icon, items: tidy_clone(items) },
            MenuItem::Separator => MenuItem::Separator,
            MenuItem::Custom(draw) => MenuItem::Custom(draw.clone()),
        })
        .collect()
}

fn row(id: impl Into<ElementId>, label: SharedString, icon: Option<IconName>, danger: bool, cx: &App) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id(id)
        .h(px(ITEM_HEIGHT))
        .px_2()
        .flex()
        .items_center()
        .gap_2()
        .rounded(px(4.))
        .cursor_pointer()
        .font_weight(FontWeight::MEDIUM)
        .when(danger, |this| this.text_color(c.danger))
        .hover(move |style| if danger { style.bg(c.danger).text_color(white()) } else { style.bg(c.accent).text_color(white()) })
        .child(div().flex_1().min_w_0().truncate().child(label))
        .children(icon.map(|icon| Icon::new(icon).size(px(16.))))
}
