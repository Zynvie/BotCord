//! Buttons, menus and layout pieces bots put in messages, drawn like
//! Discord's. A bot can't press buttons (only people can), so only link
//! buttons do anything here.

use botcord_core::{
    components::{Accessory, Block, Button, ButtonStyle, Item, Picture as Part, Select},
    messages::ChatMessage,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use super::{
    attachments::{PICTURE_MAX, file_card, fit, picture_box, scaled},
    chat::{RowContext, reaction_picture},
    image_viewer::Picture,
    link_modal::open_link,
    markdown::markdown,
};
use crate::theme::ActiveColors;

/// The widest a box of components gets.
const BOX_MAX_WIDTH: f32 = 520.;
/// Where picture and spoiler numbers start, apart from attachments'.
const PICTURES: usize = 10_000;
const BOXES: usize = 20_000;

/// Counts pictures and boxes as they're drawn, for their IDs and for
/// remembering which spoilers were uncovered.
struct Counter {
    pictures: usize,
    boxes: usize,
}

/// A message's components, or None if it has none.
pub fn components(message: &ChatMessage, context: &RowContext, cx: &App) -> Option<AnyElement> {
    if message.components.is_empty() {
        return None;
    }
    let mut counter = Counter { pictures: 0, boxes: 0 };
    Some(column(&message.components, message, context, &mut counter, cx).into_any_element())
}

fn column(blocks: &[Block], message: &ChatMessage, context: &RowContext, counter: &mut Counter, cx: &App) -> Div {
    let mut column = div().flex().flex_col().gap_2().min_w_0();
    for block in blocks {
        column = column.child(block_element(block, message, context, counter, cx));
    }
    column
}

fn block_element(block: &Block, message: &ChatMessage, context: &RowContext, counter: &mut Counter, cx: &App) -> AnyElement {
    let c = cx.colors();
    let id = message.id;
    match block {
        Block::Row(items) => div()
            .flex()
            .flex_wrap()
            .gap_2()
            .children(items.iter().map(|item| match item {
                Item::Button(button) => {
                    counter.pictures += 1;
                    button_element(button, format!("button-{id}-{}", counter.pictures), cx).into_any_element()
                }
                Item::Select(select) => select_element(select, cx).into_any_element(),
            }))
            .into_any_element(),
        Block::Text(text) => {
            counter.pictures += 1;
            div().min_w_0().child(markdown(format!("component-text-{id}-{}", counter.pictures).into(), text, &message.mentions, false, context, cx)).into_any_element()
        }
        Block::Section { text, accessory } => {
            let mut texts = div().flex_1().min_w_0().flex().flex_col().gap_1();
            for part in text {
                counter.pictures += 1;
                texts = texts.child(markdown(format!("component-text-{id}-{}", counter.pictures).into(), part, &message.mentions, false, context, cx));
            }
            let side = accessory.as_ref().map(|accessory| match accessory {
                Accessory::Button(button) => {
                    counter.pictures += 1;
                    button_element(button, format!("button-{id}-{}", counter.pictures), cx).into_any_element()
                }
                Accessory::Thumbnail(part) => picture(part, size(px(85.), px(85.)), true, message, context, counter, cx).into_any_element(),
            });
            div().flex().items_start().gap_4().child(texts).children(side.map(|side| div().flex_none().child(side))).into_any_element()
        }
        Block::Gallery(parts) => gallery(parts, message, context, counter, cx).into_any_element(),
        Block::Separator { divider, large } => {
            let space = px(if *large { 16. } else { 4. });
            div().py(space).child(div().h(px(1.)).when(*divider, |this| this.bg(c.border))).into_any_element()
        }
        Block::File(file) => {
            counter.pictures += 1;
            div().max_w(px(BOX_MAX_WIDTH)).child(file_card(message, PICTURES + counter.pictures, file, cx)).into_any_element()
        }
        Block::Container { color, spoiler, blocks } => {
            counter.boxes += 1;
            let ix = BOXES + counter.boxes;
            let covered = *spoiler && !context.revealed.contains(&(id, ix));
            let inner = column(blocks, message, context, counter, cx);
            // Rounded itself: the box's clip is square, so its corners would stick out.
            let bar = color.map(|color| div().flex_none().w(px(4.)).rounded_l(px(7.)).bg(rgb(color)));
            let body = div().flex_1().min_w_0().p_4().child(inner);
            let mut boxed = div()
                .id(SharedString::from(format!("component-box-{id}-{ix}")))
                .relative()
                .max_w(px(BOX_MAX_WIDTH))
                .flex()
                .rounded(px(8.))
                .overflow_hidden()
                .bg(c.card)
                .border_1()
                .border_color(c.border)
                .children(bar)
                .child(body);
            if covered {
                let view = context.view.clone();
                boxed = boxed.cursor_pointer().on_click(move |_, _, cx| {
                    view.update(cx, |view, cx| view.reveal(id, ix, cx)).ok();
                })
                .child(spoiler_cover());
            }
            boxed.into_any_element()
        }
    }
}

fn spoiler_cover() -> impl IntoElement {
    div()
        .absolute()
        .inset_0()
        .bg(rgb(0x1e1f22))
        .flex()
        .items_center()
        .justify_center()
        .child(div().px_3().py_1().rounded_full().bg(hsla(0., 0., 0., 0.6)).text_size(px(14.)).font_weight(FontWeight::BOLD).text_color(white()).child("SPOILER"))
}

fn gallery(parts: &[Part], message: &ChatMessage, context: &RowContext, counter: &mut Counter, cx: &App) -> impl IntoElement {
    let count = parts.len();
    let columns = match count {
        1 => 1,
        2 | 4 => 2,
        _ => 3,
    };
    let gap = 4.;
    let side = (BOX_MAX_WIDTH - 32. - gap * (columns as f32 - 1.)) / columns as f32;
    div().flex().flex_wrap().gap_1().max_w(px(BOX_MAX_WIDTH)).children(parts.iter().map(|part| {
        let shown = if count == 1 { fit(part.media.width, part.media.height, PICTURE_MAX) } else { size(px(side), px(side)) };
        picture(part, shown, count > 1, message, context, counter, cx)
    }))
}

fn picture(part: &Part, shown: Size<Pixels>, crop: bool, message: &ChatMessage, context: &RowContext, counter: &mut Counter, cx: &App) -> Stateful<Div> {
    counter.pictures += 1;
    let ix = PICTURES + counter.pictures;
    let id = message.id;
    let covered = part.spoiler && !context.revealed.contains(&(id, ix));
    let reveal = covered.then(|| {
        let view = context.view.clone();
        move |cx: &mut App| {
            view.update(cx, |view, cx| view.reveal(id, ix, cx)).ok();
        }
    });
    let opens = Picture {
        url: part.media.proxy_url.clone().unwrap_or_else(|| part.media.url.clone()).into(),
        original: part.media.url.clone().into(),
        width: part.media.width,
        height: part.media.height,
    };
    let url = scaled(&part.media.url, part.media.proxy_url.as_deref(), shown);
    picture_box(ElementId::from(SharedString::from(format!("component-picture-{id}-{ix}"))), url, shown, crop, px(8.), Some(opens), reveal, context, cx)
}

/// Discord's button colors: (normal, hovered).
fn colors(style: ButtonStyle) -> (u32, u32) {
    match style {
        ButtonStyle::Primary | ButtonStyle::Premium => (0x5865f2, 0x4752c4),
        ButtonStyle::Success => (0x248046, 0x1a6334),
        ButtonStyle::Danger => (0xda373c, 0xa12828),
        ButtonStyle::Secondary | ButtonStyle::Link => (0x4e5058, 0x6d6f78),
    }
}

pub(super) fn button_element(button: &Button, id: String, cx: &App) -> Stateful<Div> {
    let _ = cx;
    let (normal, hovered) = colors(button.style);
    let link = button.url.clone().filter(|_| button.style == ButtonStyle::Link);
    div()
        .id(SharedString::from(id))
        .flex_none()
        .h(px(32.))
        .px_4()
        .rounded(px(8.))
        .flex()
        .items_center()
        .gap(px(6.))
        .bg(rgb(normal))
        .text_size(px(14.))
        .font_weight(FontWeight::MEDIUM)
        .text_color(white())
        .when(button.disabled, |this| this.opacity(0.5).cursor_not_allowed())
        .when(!button.disabled, |this| this.hover(move |style| style.bg(rgb(hovered))))
        .when_some(link.clone().filter(|_| !button.disabled), |this, url| {
            this.cursor_pointer().on_click(move |_, window, cx| open_link(&url, window, cx))
        })
        .children(button.emoji.as_ref().map(|emoji| reaction_picture(emoji, px(18.))))
        .children(button.label.clone())
        .when(link.is_some(), |this| this.child(Icon::new(IconName::ExternalLink).size(px(14.))))
}

pub(super) fn select_element(select: &Select, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .w_full()
        .max_w(px(400.))
        .h(px(40.))
        .px_3()
        .rounded(px(8.))
        .bg(c.base)
        .border_1()
        .border_color(c.border)
        .flex()
        .items_center()
        .justify_between()
        .gap_2()
        .text_size(px(14.))
        .when(select.disabled, |this| this.opacity(0.5))
        .child(div().min_w_0().truncate().when(select.placeholder, |this| this.text_color(c.text_muted)).child(select.shown.clone()))
        .child(Icon::new(IconName::ChevronDown).flex_none().size(px(18.)).text_color(c.text_muted))
}
