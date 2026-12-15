//! The builder's editor for messages laid out with Discord's newer
//! components: a card for each piece, containers holding their own.

use botcord_core::builder::{self as core, Accessory, ButtonDraft, Kind, Media, OptionDraft, Part, Row, Style};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::component::input::Textarea;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;

use super::{MessageBuilder, add_button, card, chip, icon_button, label, labeled, line_input, style_color};
use crate::ui::context_menu::{self, MenuItem};
use crate::{theme::ActiveColors, zoom::px};

/// Marks a box's uid as one of the layout's, which name it by place.
const LAYOUT: u64 = 1 << 40;

/// Where a piece is: its place at the top, then in its container.
type Path = (usize, Option<usize>);

/// A box's uid from where it is: the piece, then a text, picture, button
/// or option in it.
fn uid(path: Path, item: Option<usize>) -> u64 {
    LAYOUT | (path.0 as u64) << 16 | (path.1.map_or(0, |i| i as u64 + 1)) << 8 | item.map_or(0, |i| i as u64 + 1)
}

/// The other way: `None` for uids that aren't the layout's.
pub(super) fn place(uid: u64) -> Option<(Path, Option<usize>)> {
    if uid & LAYOUT == 0 {
        return None;
    }
    let inner = (uid >> 8 & 0xff) as usize;
    let item = (uid & 0xff) as usize;
    Some((((uid >> 16 & 0xffff) as usize, inner.checked_sub(1)), item.checked_sub(1)))
}

impl MessageBuilder {
    fn parts_mut(&mut self) -> Option<&mut Vec<Part>> {
        self.draft.layout.as_mut()
    }

    fn part_mut(&mut self, path: Path) -> Option<&mut Part> {
        let top = self.parts_mut()?.get_mut(path.0)?;
        match (top, path.1) {
            (part, None) => Some(part),
            (Part::Container { parts, .. }, Some(i)) => parts.get_mut(i),
            _ => None,
        }
    }

    /// The list a piece is in: the message's, or its container's.
    fn siblings_mut(&mut self, path: Path) -> Option<&mut Vec<Part>> {
        match path.1 {
            None => self.parts_mut(),
            Some(_) => match self.parts_mut()?.get_mut(path.0)? {
                Part::Container { parts, .. } => Some(parts),
                _ => None,
            },
        }
    }

    pub(super) fn set_layout_text(&mut self, path: Path, item: Option<usize>, key: &'static str, value: String, cx: &mut Context<Self>) {
        if let Some(part) = self.part_mut(path) {
            part.set(item, key, value);
        }
        self.error = None;
        cx.notify();
    }

    /// After pieces moved or went: their boxes are made again from the
    /// draft, since boxes are named by place.
    fn layout_changed(&mut self, cx: &mut Context<Self>) {
        self.lines.retain(|(uid, _), _| uid & LAYOUT == 0);
        self.areas.retain(|(uid, _), _| uid & LAYOUT == 0);
        self.error = None;
        cx.notify();
    }

    /// Switches between text and embeds, and the newer components. The
    /// text and embeds stay as they were for switching back.
    pub(super) fn set_layout(&mut self, on: bool, cx: &mut Context<Self>) {
        if on == self.draft.layout.is_some() {
            return;
        }
        // Discord can't take a message back out of its layout.
        if !on && self.editing.is_some() && !self.first_layout {
            return;
        }
        self.draft.layout = on.then(|| self.draft.to_layout());
        self.layout_changed(cx);
    }

    fn new_part(&self, kind: Kind) -> Part {
        let draft = &self.draft;
        Part::new(kind, |base| core::new_custom_id(draft, base))
    }

    fn add_part(&mut self, container: Option<usize>, kind: Kind, cx: &mut Context<Self>) {
        let part = self.new_part(kind);
        let list = match container {
            None => self.parts_mut(),
            Some(c) => self.siblings_mut((c, Some(0))),
        };
        if let Some(list) = list {
            list.push(part);
        }
        self.layout_changed(cx);
    }

    fn move_part(&mut self, path: Path, up: bool, cx: &mut Context<Self>) {
        let at = path.1.unwrap_or(path.0);
        if let Some(list) = self.siblings_mut(path) {
            let other = if up { at.checked_sub(1) } else { Some(at + 1).filter(|other| *other < list.len()) };
            if let Some(other) = other {
                list.swap(at, other);
            }
        }
        self.layout_changed(cx);
    }

    fn remove_part(&mut self, path: Path, cx: &mut Context<Self>) {
        let at = path.1.unwrap_or(path.0);
        if let Some(list) = self.siblings_mut(path)
            && at < list.len()
        {
            list.remove(at);
        }
        self.layout_changed(cx);
    }

    /// Adds a section's text, a gallery's picture, or a row's button or
    /// option.
    fn add_layout_item(&mut self, path: Path, cx: &mut Context<Self>) {
        let id = core::new_custom_id(&self.draft, "button");
        match self.part_mut(path) {
            Some(Part::Section { texts, .. }) if texts.len() < core::MAX_SECTION_TEXTS => texts.push(String::new()),
            Some(Part::Gallery(items)) if items.len() < core::MAX_GALLERY => items.push(Media::default()),
            Some(Part::Row(Row::Buttons(buttons))) if buttons.len() < core::MAX_BUTTONS => {
                buttons.push(ButtonDraft { style: Style::Secondary, label: "Button".into(), target: id, ..ButtonDraft::default() });
            }
            Some(Part::Row(Row::Select(select))) if select.options.len() < core::MAX_OPTIONS => {
                let n = select.options.len() + 1;
                select.options.push(OptionDraft { label: format!("Option {n}"), value: format!("option-{n}"), ..OptionDraft::default() });
            }
            _ => return,
        }
        self.layout_changed(cx);
    }

    fn remove_layout_item(&mut self, path: Path, item: usize, cx: &mut Context<Self>) {
        match self.part_mut(path) {
            Some(Part::Section { texts, .. }) if texts.len() > 1 => drop(texts.remove(item)),
            Some(Part::Gallery(items)) => drop(items.remove(item)),
            Some(Part::Row(Row::Buttons(buttons))) => drop(buttons.remove(item)),
            Some(Part::Row(Row::Select(select))) => drop(select.options.remove(item)),
            _ => return,
        }
        self.layout_changed(cx);
    }

    /// The button at `item` in a row, or a section's button with none.
    fn button_mut(&mut self, path: Path, item: Option<usize>) -> Option<&mut ButtonDraft> {
        match (self.part_mut(path)?, item) {
            (Part::Section { accessory: Accessory::Button(button), .. }, None) => Some(button),
            (Part::Row(Row::Buttons(buttons)), Some(i)) => buttons.get_mut(i),
            _ => None,
        }
    }

    fn set_layout_style(&mut self, path: Path, item: Option<usize>, style: Style, cx: &mut Context<Self>) {
        let id = core::new_custom_id(&self.draft, "button");
        if let Some(button) = self.button_mut(path, item) {
            let was_link = button.style == Style::Link;
            button.style = style;
            if was_link != (style == Style::Link) {
                button.target = if style == Style::Link { "https://".into() } else { id };
            }
        }
        self.layout_changed(cx);
    }

    /// Flips a yes-or-no setting of a piece: `what` names which.
    fn toggle(&mut self, path: Path, item: Option<usize>, what: &'static str, cx: &mut Context<Self>) {
        let id = core::new_custom_id(&self.draft, "button");
        let Some(part) = self.part_mut(path) else { return };
        match (part, what) {
            (Part::Separator { divider, .. }, "divider") => *divider = !*divider,
            (Part::Separator { large, .. }, "large") => *large = !*large,
            (Part::Container { spoiler, .. }, "spoiler") => *spoiler = !*spoiler,
            (Part::Gallery(items), "spoiler") => {
                if let Some(media) = item.and_then(|i| items.get_mut(i)) {
                    media.spoiler = !media.spoiler;
                }
            }
            (Part::Section { accessory: Accessory::Thumbnail(media), .. }, "spoiler") => media.spoiler = !media.spoiler,
            (Part::Section { accessory, .. }, "accessory") => {
                *accessory = match accessory {
                    Accessory::Thumbnail(_) => Accessory::Button(ButtonDraft { label: "Button".into(), target: id, ..ButtonDraft::default() }),
                    Accessory::Button(_) => Accessory::Thumbnail(Media::default()),
                };
            }
            (part, "disabled") => {
                let button = match (part, item) {
                    (Part::Section { accessory: Accessory::Button(button), .. }, None) => Some(button),
                    (Part::Row(Row::Buttons(buttons)), Some(i)) => buttons.get_mut(i),
                    _ => None,
                };
                if let Some(button) = button {
                    button.disabled = !button.disabled;
                }
            }
            _ => return,
        }
        self.layout_changed(cx);
    }

    // Drawing.

    pub(super) fn render_layout(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Vec<AnyElement> {
        let c = cx.colors();
        let parts = self.draft.layout.clone().unwrap_or_default();
        let count = core::layout_components(&parts);
        let length = core::layout_text_length(&parts);
        let meter = div()
            .flex()
            .justify_between()
            .child(label("COMPONENTS", cx))
            .child(
                div()
                    .text_size(px(12.))
                    .text_color(if count > core::MAX_COMPONENTS || length > core::MAX_TEXT { c.danger } else { c.text_muted })
                    .child(format!("{count} / {} components · {length} / {} characters", core::MAX_COMPONENTS, core::MAX_TEXT)),
            );
        let mut out = vec![meter.into_any_element()];
        for p in 0..parts.len() {
            out.push(self.render_part((p, None), parts.len(), window, cx));
        }
        let adds = div().flex().flex_wrap().gap(px(8.)).children(Kind::ALL.into_iter().map(|kind| {
            add_button(kind.name(), kind.name(), true, cx).flex_1().min_w(px(120.)).on_click(cx.listener(move |this, _, _, cx| this.add_part(None, kind, cx)))
        }));
        out.push(adds.into_any_element());
        out
    }

    fn render_part(&mut self, path: Path, siblings: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let Some(part) = self.part_mut(path).cloned() else { return div().into_any_element() };
        let at = path.1.unwrap_or(path.0);
        let id = uid(path, None);
        let summary = match &part {
            Part::Text(text) => text.lines().next().unwrap_or_default().to_owned(),
            Part::Section { texts, .. } => texts.first().and_then(|text| text.lines().next()).unwrap_or_default().to_owned(),
            Part::Gallery(items) => format!("{} / {} pictures", items.len(), core::MAX_GALLERY),
            Part::Container { parts, .. } => format!("{} inside", parts.len()),
            Part::Row(Row::Buttons(buttons)) => format!("{} / {} buttons", buttons.len(), core::MAX_BUTTONS),
            Part::Row(Row::Select(select)) => format!("{} / {} options", select.options.len(), core::MAX_OPTIONS),
            _ => String::new(),
        };
        let header = div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_none().font_weight(FontWeight::SEMIBOLD).child(format!("{} {}", part.name(), at + 1)))
            .child(div().flex_1().min_w_0().truncate().text_size(px(13.)).text_color(c.text_muted).child(summary))
            .when(at > 0, |this| this.child(icon_button(("part-up", id), IconName::ChevronUp, false, cx).on_click(cx.listener(move |this, _, _, cx| this.move_part(path, true, cx)))))
            .when(at + 1 < siblings, |this| this.child(icon_button(("part-down", id), IconName::ChevronDown, false, cx).on_click(cx.listener(move |this, _, _, cx| this.move_part(path, false, cx)))))
            .child(icon_button(("part-remove", id), IconName::Trash, true, cx).on_click(cx.listener(move |this, _, _, cx| this.remove_part(path, cx))));

        let body: AnyElement = match &part {
            Part::Text(text) => Textarea::new(&self.area(id, "content", text, "Text, with markdown: # headings, -# small text, lists", window, cx)).into_any_element(),
            Part::Section { texts, accessory } => self.render_section(path, texts, accessory, window, cx),
            Part::Gallery(items) => self.render_gallery(path, items, window, cx),
            Part::Separator { divider, large } => div()
                .flex()
                .gap(px(6.))
                .child(chip(("divider", id), "Line", *divider, cx).on_click(cx.listener(move |this, _, _, cx| this.toggle(path, None, "divider", cx))))
                .child(chip(("large", id), "Large Space", *large, cx).on_click(cx.listener(move |this, _, _, cx| this.toggle(path, None, "large", cx))))
                .into_any_element(),
            Part::Container { color, spoiler, parts } => return self.render_container(path, header, *color, *spoiler, parts.len(), window, cx),
            Part::Row(row) => self.render_layout_row(path, row, window, cx),
            Part::Kept(_) => div().text_size(px(13.)).text_color(c.text_muted).child("The builder can't change this, so it's kept as it is.").into_any_element(),
        };
        card(cx).when(path.1.is_some(), |this| this.bg(c.chat)).child(header).child(body).into_any_element()
    }

    #[allow(clippy::too_many_arguments)]
    fn render_container(&mut self, path: Path, header: Div, color: Option<u32>, spoiler: bool, inside: usize, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let id = uid(path, None);
        let color_text = color.map(core::format_color).unwrap_or_default();
        let color_input = self.line(id, "color", &color_text, "None", window, cx);
        let swatch = div().size(px(18.)).flex_none().rounded(px(4.)).border_1().border_color(c.border).when_some(color, |this, color| this.bg(rgb(color)));
        let children: Vec<AnyElement> = (0..inside).map(|i| self.render_part((path.0, Some(i)), inside, window, cx)).collect();
        let this = cx.weak_entity();
        let container = path.0;
        let add = chip(("container-add", id), "+ Add", false, cx).on_mouse_down(MouseButton::Left, move |event, window, cx| {
            let items = Kind::INSIDE
                .into_iter()
                .map(|kind| {
                    let this = this.clone();
                    MenuItem::action(kind.name(), move |_, cx| {
                        this.update(cx, |this, cx| this.add_part(Some(container), kind, cx)).ok();
                    })
                })
                .collect();
            context_menu::open(items, event.position, window, cx);
            cx.stop_propagation();
        });
        let settings = div()
            .flex()
            .items_end()
            .gap(px(8.))
            .child(div().w(px(150.)).flex_none().flex().flex_col().gap(px(4.)).child(label("ACCENT COLOR", cx)).child(div().flex().items_center().gap(px(6.)).child(swatch).child(div().flex_1().min_w_0().child(line_input(&color_input, "Accent color")))))
            .child(chip(("container-spoiler", id), "Spoiler", spoiler, cx).on_click(cx.listener(move |this, _, _, cx| this.toggle(path, None, "spoiler", cx))));
        div()
            .flex()
            .rounded(px(8.))
            .overflow_hidden()
            .bg(c.sidebar)
            .border_1()
            .border_color(c.border)
            .child(div().w(px(4.)).flex_none().bg(color.map_or(c.border, |color| rgb(color).into())))
            .child(div().flex_1().min_w_0().p(px(12.)).flex().flex_col().gap(px(10.)).child(header).child(settings).children(children).child(div().flex().child(add)))
            .into_any_element()
    }

    fn render_section(&mut self, path: Path, texts: &[String], accessory: &Accessory, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let id = uid(path, None);
        let count = texts.len();
        let mut body = div().flex().flex_col().gap(px(8.)).child(label("TEXT", cx));
        for (i, text) in texts.iter().enumerate() {
            let area = self.area(uid(path, Some(i)), "text", text, "Text, with markdown", window, cx);
            body = body.child(
                div()
                    .flex()
                    .items_start()
                    .gap(px(6.))
                    .child(div().flex_1().min_w_0().child(Textarea::new(&area)))
                    .when(count > 1, |this| this.child(icon_button(("section-text-remove", uid(path, Some(i))), IconName::X, true, cx).on_click(cx.listener(move |this, _, _, cx| this.remove_layout_item(path, i, cx))))),
            );
        }
        let is_button = matches!(accessory, Accessory::Button(_));
        body = body.child(
            div()
                .flex()
                .gap(px(6.))
                .when(count < core::MAX_SECTION_TEXTS, |this| this.child(chip(("section-add", id), "+ Text", false, cx).on_click(cx.listener(move |this, _, _, cx| this.add_layout_item(path, cx)))))
                .child(div().flex_1())
                .child(div().text_size(px(12.)).text_color(cx.colors().text_muted).flex().items_center().child("At the right:"))
                .child(chip(("accessory-thumbnail", id), "Thumbnail", !is_button, cx).on_click(cx.listener(move |this, _, _, cx| if this.part_is_button(path) { this.toggle(path, None, "accessory", cx) })))
                .child(chip(("accessory-button", id), "Button", is_button, cx).on_click(cx.listener(move |this, _, _, cx| if !this.part_is_button(path) { this.toggle(path, None, "accessory", cx) }))),
        );
        body = body.child(match accessory {
            Accessory::Thumbnail(media) => self.render_media(path, None, media, false, window, cx),
            Accessory::Button(button) => self.render_layout_button(path, None, button, window, cx),
        });
        body.into_any_element()
    }

    fn part_is_button(&mut self, path: Path) -> bool {
        matches!(self.part_mut(path), Some(Part::Section { accessory: Accessory::Button(_), .. }))
    }

    fn render_gallery(&mut self, path: Path, items: &[Media], window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let rows: Vec<AnyElement> = items.iter().enumerate().map(|(i, media)| self.render_media(path, Some(i), media, true, window, cx)).collect();
        div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .children(rows)
            .when(items.len() < core::MAX_GALLERY, |this| {
                this.child(div().flex().child(chip(("gallery-add", uid(path, None)), "+ Picture", false, cx).on_click(cx.listener(move |this, _, _, cx| this.add_layout_item(path, cx)))))
            })
            .into_any_element()
    }

    /// A picture's link and description: a gallery's at `item`, or a
    /// section's thumbnail.
    fn render_media(&mut self, path: Path, item: Option<usize>, media: &Media, removable: bool, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let id = uid(path, item);
        let url = self.line(id, "url", &media.url, "https:// link to a picture or video", window, cx);
        let description = self.line(id, "description", &media.description, "Description, for screen readers", window, cx);
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(div().flex_1().min_w_0().child(line_input(&url, "Picture link")))
            .child(div().flex_1().min_w_0().child(line_input(&description, "Picture description")))
            .child(chip(("media-spoiler", id), "Spoiler", media.spoiler, cx).on_click(cx.listener(move |this, _, _, cx| this.toggle(path, item, "spoiler", cx))))
            .when(removable, |this| {
                this.child(icon_button(("media-remove", id), IconName::X, true, cx).on_click(cx.listener(move |this, _, _, cx| {
                    if let Some(i) = item {
                        this.remove_layout_item(path, i, cx);
                    }
                })))
            })
            .into_any_element()
    }

    fn render_layout_button(&mut self, path: Path, item: Option<usize>, button: &ButtonDraft, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let id = uid(path, item);
        let link = button.style == Style::Link;
        let label_input = self.line(id, "label", &button.label, "Label", window, cx);
        let emoji = self.line(id, "emoji", &button.emoji, "Emoji", window, cx);
        let target = self.line(id, "target", &button.target, if link { "https://" } else { "Custom ID" }, window, cx);
        let this = cx.weak_entity();
        let style = div()
            .id(("layout-button-style", id))
            .w(px(118.))
            .flex_none()
            .h(px(32.))
            .px(px(8.))
            .flex()
            .items_center()
            .gap(px(6.))
            .rounded(px(4.))
            .bg(c.input)
            .border_1()
            .border_color(c.border)
            .cursor_pointer()
            .text_size(px(13.))
            .on_mouse_down(MouseButton::Left, move |event, window, cx| {
                let items = Style::ALL
                    .into_iter()
                    .map(|style| {
                        let this = this.clone();
                        MenuItem::action(style.name(), move |_, cx| {
                            this.update(cx, |this, cx| this.set_layout_style(path, item, style, cx)).ok();
                        })
                    })
                    .collect();
                context_menu::open(items, event.position, window, cx);
                cx.stop_propagation();
            })
            .child(div().size(px(12.)).flex_none().rounded(px(3.)).bg(style_color(button.style)))
            .child(div().flex_1().child(button.style.name()))
            .child(Icon::new(IconName::ChevronDown).size(px(12.)).text_color(c.text_muted));
        div()
            .flex()
            .items_center()
            .gap(px(6.))
            .child(style)
            .child(div().flex_1().min_w_0().child(line_input(&label_input, "Button label")))
            .child(div().w(px(64.)).flex_none().child(line_input(&emoji, "Button emoji")))
            .child(div().flex_1().min_w_0().child(line_input(&target, if link { "Button link" } else { "Button custom ID" })))
            .child(chip(("layout-button-disabled", id), "Off", button.disabled, cx).on_click(cx.listener(move |this, _, _, cx| this.toggle(path, item, "disabled", cx))))
            .when_some(item, |this, i| {
                this.child(icon_button(("layout-button-remove", id), IconName::X, true, cx).on_click(cx.listener(move |this, _, _, cx| this.remove_layout_item(path, i, cx))))
            })
            .into_any_element()
    }

    fn render_layout_row(&mut self, path: Path, row: &Row, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let id = uid(path, None);
        match row {
            Row::Buttons(buttons) => {
                let items: Vec<AnyElement> = buttons.iter().enumerate().map(|(i, button)| self.render_layout_button(path, Some(i), button, window, cx)).collect();
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .children(items)
                    .when(buttons.len() < core::MAX_BUTTONS, |this| {
                        this.child(div().flex().child(chip(("layout-add-button", id), "+ Button", false, cx).on_click(cx.listener(move |this, _, _, cx| this.add_layout_item(path, cx)))))
                    })
                    .into_any_element()
            }
            Row::Select(select) => {
                let custom_id = self.line(id, "custom_id", &select.custom_id, "What the bot gets", window, cx);
                let placeholder = self.line(id, "placeholder", &select.placeholder, "Make a selection", window, cx);
                let min = self.line(id, "min", &select.min.to_string(), "1", window, cx);
                let max = self.line(id, "max", &select.max.to_string(), "1", window, cx);
                let mut options = Vec::new();
                for (i, option) in select.options.iter().enumerate() {
                    let item = uid(path, Some(i));
                    let emoji = self.line(item, "emoji", &option.emoji, "Emoji", window, cx);
                    let label_input = self.line(item, "label", &option.label, "Label", window, cx);
                    let value = self.line(item, "value", &option.value, "Value", window, cx);
                    let description = self.line(item, "description", &option.description, "Description", window, cx);
                    options.push(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .child(div().w(px(56.)).flex_none().child(line_input(&emoji, "Option emoji")))
                            .child(div().flex_1().min_w_0().child(line_input(&label_input, "Option label")))
                            .child(div().flex_1().min_w_0().child(line_input(&value, "Option value")))
                            .child(div().flex_1().min_w_0().child(line_input(&description, "Option description")))
                            .child(icon_button(("layout-option-remove", item), IconName::X, true, cx).on_click(cx.listener(move |this, _, _, cx| this.remove_layout_item(path, i, cx)))),
                    );
                }
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .flex()
                            .gap(px(8.))
                            .child(labeled("CUSTOM ID", line_input(&custom_id, "Custom ID"), cx))
                            .child(labeled("PLACEHOLDER", line_input(&placeholder, "Placeholder"), cx))
                            .child(div().w(px(56.)).flex_none().child(labeled("MIN", line_input(&min, "Fewest picks"), cx)))
                            .child(div().w(px(56.)).flex_none().child(labeled("MAX", line_input(&max, "Most picks"), cx))),
                    )
                    .child(label("OPTIONS", cx))
                    .children(options)
                    .when(select.options.len() < core::MAX_OPTIONS, |this| {
                        this.child(div().flex().child(chip(("layout-add-option", id), "+ Option", false, cx).on_click(cx.listener(move |this, _, _, cx| this.add_layout_item(path, cx)))))
                    })
                    .into_any_element()
            }
            Row::Kept(value) => div().text_size(px(13.)).text_color(cx.colors().text_muted).child(Row::kept_summary(value)).into_any_element(),
        }
    }
}
