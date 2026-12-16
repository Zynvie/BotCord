//! Attachments and embeds under a message: pictures, file cards and the
//! boxes bots post, drawn like Discord's.

use std::{collections::HashMap, rc::Rc, time::Duration, time::Instant};

use botcord_core::{
    embeds::{self, Attachment, Embed, EmbedField, EmbedKind, FileKind, Media},
    messages::{self, ChatMessage},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use super::{
    chat::RowContext,
    image_viewer::Picture,
    markdown::markdown,
    rich_text::RichText,
    video_player::{self, MediaKind, VideoPlayer},
};
use super::link_modal::open_link;
use crate::theme::ActiveColors;

/// The biggest a lone picture is drawn.
pub(super) const PICTURE_MAX: (f32, f32) = (400., 300.);
/// The widest an embed gets.
const EMBED_MAX_WIDTH: f32 = 516.;
/// The small picture in an embed's top right corner.
const THUMBNAIL_MAX: f32 = 80.;
/// The color of an embed's bar when it doesn't pick one.
const EMBED_BAR: u32 = 0x4e5058;

/// How long a player scrolled out of sight is kept before it's dropped.
const FORGET_AFTER: Duration = Duration::from_secs(10);

/// The players for videos, GIFs and sounds in chat, by message and place,
/// so that one keeps playing while the list is drawn again.
#[derive(Default)]
pub struct Players(HashMap<String, (Entity<VideoPlayer>, Instant)>);

impl Players {
    /// Drops players that haven't been drawn for a while, unless one is
    /// open full screen.
    pub fn forget_unseen(&mut self, cx: &App) {
        self.0.retain(|_, (player, seen)| seen.elapsed() < FORGET_AFTER || player.read(cx).fullscreen);
    }

    fn get(&mut self, key: &str) -> Option<Entity<VideoPlayer>> {
        self.0.get_mut(key).map(|(player, seen)| {
            *seen = Instant::now();
            player.clone()
        })
    }
}

fn player(context: &RowContext, key: &str) -> Option<Entity<VideoPlayer>> {
    context.players.borrow_mut().get(key)
}

fn attachment_key(message: &ChatMessage, ix: usize) -> String {
    format!("{}-a{ix}", message.id)
}

fn embed_key(message: &ChatMessage, ix: usize) -> String {
    format!("{}-e{ix}", message.id)
}

/// Whether a link is to a video file rather than a page with one on it.
fn is_video_file(url: &str) -> bool {
    let path = url.split(['?', '#']).next().unwrap_or_default();
    let name = path.rsplit('/').next().unwrap_or_default();
    embeds::file_kind(None, name) == FileKind::Video
}

/// Everything in a message that plays, with where it's kept and the size
/// it's drawn at.
fn media_items(message: &ChatMessage) -> Vec<(String, video_player::Media, Size<Pixels>)> {
    let video_size = |width: Option<u32>, height: Option<u32>| match (width, height) {
        (Some(width), Some(height)) if width > 0 && height > 0 => fit(Some(width), Some(height), PICTURE_MAX),
        _ => size(px(400.), px(225.)),
    };
    let mut items = Vec::new();
    for (ix, attachment) in message.attachments.iter().enumerate() {
        // Still being sent: nothing to play yet.
        if attachment.url.is_empty() {
            continue;
        }
        let kind = match attachment.kind {
            FileKind::Video => MediaKind::Video,
            FileKind::Audio => MediaKind::Audio,
            _ => continue,
        };
        // Discord's proxy gives a video's first frame as a picture.
        let poster = (kind == MediaKind::Video && attachment.proxy_url.contains("media.discordapp.net")).then(|| {
            let join = if attachment.proxy_url.contains('?') { '&' } else { '?' };
            format!("{}{join}format=jpeg", attachment.proxy_url)
        });
        let media = video_player::Media {
            kind,
            url: attachment.url.clone(),
            page: attachment.url.clone(),
            poster,
            width: attachment.width,
            height: attachment.height,
            needs_ytdl: false,
            name: attachment.name.clone(),
            size: Some(attachment.size),
            voice: attachment.voice.clone(),
        };
        items.push((attachment_key(message, ix), media, video_size(attachment.width, attachment.height)));
    }
    for (ix, embed) in message.embeds.iter().enumerate() {
        let Some(video) = &embed.video else { continue };
        let direct = is_video_file(&video.url);
        let (kind, url, needs_ytdl) = match embed.kind {
            EmbedKind::Gifv => (MediaKind::Gif, video.url.clone(), false),
            EmbedKind::Video if direct => (MediaKind::Video, video.url.clone(), false),
            // A page like YouTube's: its video is in a frame on the site, so
            // yt-dlp finds it from the page.
            EmbedKind::Video => match &embed.url {
                Some(page) => (MediaKind::Video, page.clone(), true),
                None => continue,
            },
            EmbedKind::Rich | EmbedKind::Link if direct => (MediaKind::Video, video.url.clone(), false),
            _ => continue,
        };
        let shape = embed.thumbnail.as_ref().filter(|thumbnail| thumbnail.width.is_some()).unwrap_or(video);
        let drawn = video_size(shape.width, shape.height);
        let media = video_player::Media {
            kind,
            url,
            page: embed.url.clone().unwrap_or_else(|| video.url.clone()),
            poster: embed.thumbnail.as_ref().map(|thumbnail| scaled(&thumbnail.url, thumbnail.proxy_url.as_deref(), drawn)),
            width: shape.width,
            height: shape.height,
            needs_ytdl,
            name: embed.title.clone().unwrap_or_default(),
            size: None,
            voice: None,
        };
        items.push((embed_key(message, ix), media, drawn));
    }
    items
}

/// Makes the players a message needs before it's drawn, replacing any
/// whose video changed with an edit.
pub fn prepare(message: &ChatMessage, context: &RowContext, cx: &mut App) {
    let items = media_items(message);
    if items.is_empty() {
        return;
    }
    let mut players = context.players.borrow_mut();
    for (key, media, drawn) in items {
        if let Some((player, seen)) = players.0.get_mut(&key)
            && *player.read(cx).media() == media
        {
            *seen = Instant::now();
            continue;
        }
        let viewer = context.viewer.clone();
        let expand: video_player::Expand =
            Rc::new(move |player, window, cx| viewer.update(cx, |viewer, cx| viewer.show_video(player, window, cx)));
        let expand = (media.kind == MediaKind::Video).then_some(expand);
        let player = cx.new(|cx| VideoPlayer::new(media, drawn, expand, cx));
        players.0.insert(key, (player, Instant::now()));
    }
}

/// Pictures first, all together, then a card for each other file.
pub fn attachments(message: &ChatMessage, context: &RowContext, cx: &App) -> Vec<AnyElement> {
    let pictures: Vec<(usize, &Attachment)> =
        message.attachments.iter().enumerate().filter(|(_, attachment)| attachment.is_picture()).collect();
    let mut out = Vec::new();
    if !pictures.is_empty() {
        out.push(picture_grid(message, &pictures, context, cx).into_any_element());
    }
    out.extend(
        message
            .attachments
            .iter()
            .enumerate()
            .filter(|(_, attachment)| !attachment.is_picture())
            .map(|(ix, attachment)| match player(context, &attachment_key(message, ix)) {
                Some(player) => player.into_any_element(),
                None => file_card(message, ix, attachment, cx).into_any_element(),
            }),
    );
    out
}

/// One picture at up to 400×300, or several as squares in rows, the way
/// Discord tiles them.
fn picture_grid(message: &ChatMessage, pictures: &[(usize, &Attachment)], context: &RowContext, cx: &App) -> impl IntoElement {
    let tile = match pictures.len() {
        1 => None,
        2 | 4 => Some(px(200.)),
        _ => Some(px(132.)),
    };
    div().flex().flex_wrap().gap_1().max_w(px(408.)).children(pictures.iter().map(|&(ix, attachment)| {
        let size = match tile {
            Some(side) => size(side, side),
            None => fit(attachment.width, attachment.height, PICTURE_MAX),
        };
        let spoiler = attachment.spoiler && !context.revealed.contains(&(message.id, ix));
        let picture = Picture {
            url: attachment.proxy_url.clone().into(),
            original: attachment.url.clone().into(),
            width: attachment.width,
            height: attachment.height,
        };
        // GIFs aren't resized, so they keep moving.
        let gif = attachment.name.to_ascii_lowercase().ends_with(".gif");
        let shown = if gif { attachment.proxy_url.clone() } else { scaled(&attachment.url, Some(&attachment.proxy_url), size) };
        let id = message.id;
        let reveal = spoiler.then(|| {
            let view = context.view.clone();
            move |cx: &mut App| {
                view.update(cx, |view, cx| view.reveal(id, ix, cx)).ok();
            }
        });
        picture_box(
            ElementId::from(SharedString::from(format!("attachment-{id}-{ix}"))),
            shown,
            size,
            tile.is_some(),
            px(8.),
            Some(picture),
            reveal,
            context,
            cx,
        )
        .into_any_element()
    }))
}

/// A picture that opens big when clicked. A spoiler is covered until the
/// first click, which only uncovers it.
#[allow(clippy::too_many_arguments)]
pub(super) fn picture_box(
    id: ElementId,
    url: String,
    size: Size<Pixels>,
    crop: bool,
    radius: Pixels,
    opens: Option<Picture>,
    reveal: Option<impl Fn(&mut App) + 'static>,
    context: &RowContext,
    cx: &App,
) -> Stateful<Div> {
    let c = cx.colors();
    let viewer = context.viewer.clone();
    let spoiler = reveal.is_some();
    div()
        .id(id)
        .relative()
        .flex_none()
        .w(size.width)
        .h(size.height)
        .rounded(radius)
        .bg(c.sidebar)
        .cursor_pointer()
        // Rounded themselves: the box's corners don't clip what's in it.
        // Given the box's shape: otherwise GPUI gives a picture its own
        // shape, and one shaped unlike the box spills out of it.
        .child(
            img(url)
                .w(size.width)
                .h(size.height)
                .aspect_ratio(f32::from(size.width) / f32::from(size.height))
                .rounded(radius).object_fit(if crop { ObjectFit::Cover } else { ObjectFit::Contain }),
        )
        .when(spoiler, |this| {
            this.child(
                div()
                    .absolute()
                    .inset_0()
                    .rounded(radius)
                    .bg(rgb(0x1e1f22))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(
                        div()
                            .px_3()
                            .py_1()
                            .rounded_full()
                            .bg(hsla(0., 0., 0., 0.6))
                            .text_size(px(14.))
                            .font_weight(FontWeight::BOLD)
                            .text_color(white())
                            .child("SPOILER"),
                    ),
            )
        })
        .on_click(move |_, window, cx| match (&reveal, &opens) {
            (Some(reveal), _) => reveal(cx),
            (None, Some(picture)) => viewer.update(cx, |viewer, cx| viewer.show(picture.clone(), window, cx)),
            (None, None) => {}
        })
}

/// The size a picture is drawn at: as big as it is, shrunk to fit.
pub(super) fn fit(width: Option<u32>, height: Option<u32>, max: (f32, f32)) -> Size<Pixels> {
    match (width, height) {
        (Some(width), Some(height)) if width > 0 && height > 0 => {
            let (width, height) = (width as f32, height as f32);
            let scale = (max.0 / width).min(max.1 / height).min(1.);
            size(px((width * scale).round().max(16.)), px((height * scale).round().max(16.)))
        }
        _ => size(px(max.0), px(max.1)),
    }
}

/// Where to load a picture drawn at `size`, at twice that for sharp
/// screens.
pub(super) fn scaled(url: &str, proxy_url: Option<&str>, size: Size<Pixels>) -> String {
    let (width, height) = (f32::from(size.width) * 2., f32::from(size.height) * 2.);
    embeds::picture_url(url, proxy_url, width as u32, height as u32)
}

/// A file that isn't shown as a picture: its icon, name, size and a
/// download button.
pub(super) fn file_card(message: &ChatMessage, ix: usize, attachment: &Attachment, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    let icon = match attachment.kind {
        FileKind::Image => IconName::Image,
        FileKind::Video => IconName::Film,
        FileKind::Audio => IconName::Music,
        FileKind::Archive => IconName::FileArchive,
        FileKind::Code => IconName::FileCode,
        FileKind::Other => IconName::File,
    };
    let url = attachment.url.clone();
    // A file still being sent has nowhere to link to yet.
    let sending = url.is_empty();
    let name = if sending {
        div().text_color(c.text).child(attachment.name.clone()).into_any_element()
    } else {
        RichText::new(SharedString::from(format!("file-{}-{ix}", message.id))).link(&attachment.name, attachment.url.clone()).into_any_element()
    };
    let size = embeds::format_size(attachment.size);
    // How far the message's files are, for the bar under the name.
    let progress = sending.then(|| botcord_core::upload::progress(message.id.get())).flatten();
    let status = match progress {
        Some((sent, total)) if sent >= total && total > 0 => format!("Processing… {size}"),
        Some((sent, total)) => format!("Uploading… {}%  ·  {size}", sent * 100 / total.max(1)),
        None if sending => format!("Sending… {size}"),
        None => size,
    };
    let bar = progress.map(|(sent, total)| {
        let fraction = if total == 0 { 0. } else { sent as f32 / total as f32 };
        div()
            .mt(px(6.))
            .h(px(4.))
            .w_full()
            .rounded(px(2.))
            .bg(c.border)
            .child(div().h_full().rounded(px(2.)).bg(c.accent).w(relative(fraction.clamp(0., 1.))))
    });
    div()
        .flex()
        .items_center()
        .gap_3()
        .w(px(432.))
        .max_w_full()
        .p_4()
        .rounded(px(8.))
        .border_1()
        .border_color(c.border)
        .bg(c.sidebar)
        .child(Icon::new(icon).size(px(30.)).text_color(c.text_muted))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .child(div().truncate().text_size(px(16.)).child(name))
                .children(bar)
                .child(div().mt(px(2.)).text_size(px(12.)).text_color(c.text_muted).child(status)),
        )
        .when(!sending, |this| this.child(
            div()
                .id(SharedString::from(format!("download-{}-{ix}", message.id)))
                .flex_none()
                .p_1()
                .rounded(px(4.))
                .cursor_pointer()
                .text_color(c.text_muted)
                .hover(|style| style.text_color(c.text))
                .on_click(move |_, window, cx| open_link(&url, window, cx))
                .child(Icon::new(IconName::Download).size(px(24.))),
        ))
}

/// One embed: a bare picture for links to pictures, else a card.
pub fn embed(message: &ChatMessage, ix: usize, embed: &Embed, context: &RowContext, cx: &App) -> AnyElement {
    let key = format!("embed-{}-{ix}", message.id);
    let playing = player(context, &embed_key(message, ix));
    if embed.is_bare_picture() {
        if let Some(player) = playing {
            return player.into_any_element();
        }
        let media = embed.thumbnail.as_ref().expect("bare pictures have one");
        let size = fit(media.width, media.height, PICTURE_MAX);
        let gifv = embed.kind == EmbedKind::Gifv;
        let shown = scaled(&media.url, media.proxy_url.as_deref(), size);
        let picture = (!gifv).then(|| media_picture(media));
        let page = embed.url.clone().unwrap_or_else(|| media.url.clone());
        let mut element = picture_box(key.clone().into(), shown, size, false, px(8.), picture, None::<fn(&mut App)>, context, cx);
        if gifv {
            // GPUI can't play the video Discord sends for these, so the
            // still picture links to it.
            element = element.on_click(move |_, window, cx| open_link(&page, window, cx)).child(gif_badge());
        }
        return element.into_any_element();
    }
    card(&key, message, embed, playing, context, cx).into_any_element()
}

fn media_picture(media: &Media) -> Picture {
    Picture {
        url: media.proxy_url.clone().unwrap_or_else(|| media.url.clone()).into(),
        original: media.url.clone().into(),
        width: media.width,
        height: media.height,
    }
}

fn gif_badge() -> impl IntoElement {
    div()
        .absolute()
        .top(px(6.))
        .left(px(6.))
        .px_1()
        .rounded(px(4.))
        .bg(hsla(0., 0., 0., 0.6))
        .text_size(px(11.))
        .font_weight(FontWeight::BOLD)
        .text_color(white())
        .child("GIF")
}

/// An embed as a card with a colored bar, like Discord's.
fn card(
    key: &str,
    message: &ChatMessage,
    embed: &Embed,
    playing: Option<Entity<VideoPlayer>>,
    context: &RowContext,
    cx: &App,
) -> impl IntoElement {
    let c = cx.colors();
    let bar: Hsla = rgb(embed.color.filter(|color| *color != 0).unwrap_or(EMBED_BAR)).into();
    let small = |text: String| div().text_size(px(12.)).text_color(c.text_muted).child(text);

    // A link preview's picture is big if it's wide, else a thumbnail.
    let big_thumbnail = embed
        .thumbnail
        .as_ref()
        .filter(|thumbnail| embed.kind == EmbedKind::Video || (embed.kind == EmbedKind::Link && thumbnail.width.unwrap_or(0) >= 400));
    // A video that plays here takes the big picture's place.
    let big_thumbnail = big_thumbnail.filter(|_| playing.is_none());
    let side_thumbnail = embed.thumbnail.as_ref().filter(|_| big_thumbnail.is_none() && playing.is_none());

    let author = embed.author.as_ref().map(|author| {
        let name = match &author.url {
            Some(url) => RichText::new(SharedString::from(format!("{key}-author"))).link(&author.name, url.clone()).into_any_element(),
            None => author.name.clone().into_any_element(),
        };
        div()
            .mt_2()
            .flex()
            .items_center()
            .gap_2()
            .text_size(px(14.))
            .font_weight(FontWeight::SEMIBOLD)
            .when_some(author.icon_url.clone(), |this, icon| this.child(img(icon).flex_none().size(px(24.)).rounded_full()))
            .child(div().min_w_0().child(name))
    });
    let title = embed.title.as_ref().map(|title| {
        let text = match &embed.url {
            Some(url) => RichText::new(SharedString::from(format!("{key}-title"))).link(title, url.clone()).into_any_element(),
            None => title.clone().into_any_element(),
        };
        div().mt_2().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child(text)
    });
    let description = embed.description.as_ref().map(|text| {
        div()
            .mt_2()
            .text_size(px(14.))
            .line_height(px(18.))
            .child(markdown(format!("{key}-description").into(), text, &message.mentions, false, context, cx))
    });
    let fields = (!embed.fields.is_empty()).then(|| fields(key, message, &embed.fields, context, cx));

    let top = div()
        .flex()
        .gap_4()
        .child(
            div()
                .flex_1()
                .min_w_0()
                .when_some(embed.provider.clone(), |this, provider| this.child(div().mt_2().child(small(provider))))
                .children(author)
                .children(title)
                .children(description)
                .children(fields),
        )
        .when_some(side_thumbnail, |this, thumbnail| {
            let size = fit(thumbnail.width, thumbnail.height, (THUMBNAIL_MAX, THUMBNAIL_MAX));
            let shown = scaled(&thumbnail.url, thumbnail.proxy_url.as_deref(), size);
            this.child(
                div().mt_2().flex_none().child(
                    picture_box(
                        SharedString::from(format!("{key}-thumbnail")).into(),
                        shown,
                        size,
                        false,
                        px(4.),
                        Some(media_picture(thumbnail)),
                        None::<fn(&mut App)>,
                        context,
                        cx,
                    ),
                ),
            )
        });

    let images = (!embed.images.is_empty()).then(|| {
        let count = embed.images.len();
        let max = if count == 1 { PICTURE_MAX } else { (200., 200.) };
        div().mt_4().flex().flex_wrap().gap_1().children(embed.images.iter().enumerate().map(|(ix, image)| {
            let size = if count == 1 { fit(image.width, image.height, max) } else { size(px(max.0), px(max.1)) };
            let shown = scaled(&image.url, image.proxy_url.as_deref(), size);
            picture_box(
                SharedString::from(format!("{key}-image-{ix}")).into(),
                shown,
                size,
                count > 1,
                px(4.),
                Some(media_picture(image)),
                None::<fn(&mut App)>,
                context,
                cx,
            )
        }))
    });
    let big = big_thumbnail.map(|thumbnail| {
        let size = fit(thumbnail.width, thumbnail.height, PICTURE_MAX);
        let shown = scaled(&thumbnail.url, thumbnail.proxy_url.as_deref(), size);
        let mut picture = picture_box(
            SharedString::from(format!("{key}-preview")).into(),
            shown,
            size,
            false,
            px(4.),
            // A video's picture opens the video instead.
            (embed.kind != EmbedKind::Video).then(|| media_picture(thumbnail)),
            None::<fn(&mut App)>,
            context,
            cx,
        );
        // Videos open where they play.
        if let (EmbedKind::Video, Some(page)) = (embed.kind, embed.url.clone()) {
            picture = picture.on_click(move |_, window, cx| open_link(&page, window, cx)).child(
                div().absolute().inset_0().flex().items_center().justify_center().child(
                    div()
                        .size(px(48.))
                        .rounded_full()
                        .bg(hsla(0., 0., 0., 0.6))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(Icon::new(IconName::Play).size(px(24.)).text_color(white())),
                ),
            );
        }
        div().mt_4().child(picture)
    });
    let big = big.or_else(|| playing.map(|player| div().mt_4().child(player)));
    let footer = (embed.footer.is_some() || embed.timestamp.is_some()).then(|| {
        let mut parts = Vec::new();
        if let Some(footer) = &embed.footer {
            parts.push(footer.text.clone());
        }
        if let Some(timestamp) = embed.timestamp {
            parts.push(messages::format_timestamp(timestamp, context.now, &context.tz));
        }
        div()
            .mt_2()
            .flex()
            .items_center()
            .gap_2()
            .when_some(embed.footer.as_ref().and_then(|footer| footer.icon_url.clone()), |this, icon| {
                this.child(img(icon).flex_none().size(px(20.)).rounded_full())
            })
            .child(small(parts.join(" • ")))
    });

    div()
        .max_w(px(EMBED_MAX_WIDTH))
        .flex()
        .rounded(px(4.))
        .overflow_hidden()
        .bg(c.card)
        .border_1()
        .border_color(c.border)
        .child(div().flex_none().w(px(4.)).rounded_l(px(3.)).bg(bar))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .pt(px(2.))
                .pr_4()
                .pb_4()
                .pl_3()
                .child(top)
                .children(images)
                .children(big)
                .children(footer),
        )
}

/// Fields side by side when inline, up to three a row, else on their own.
fn fields(key: &str, message: &ChatMessage, fields: &[EmbedField], context: &RowContext, cx: &App) -> impl IntoElement {
    let mut rows: Vec<Vec<(usize, &EmbedField)>> = Vec::new();
    for (ix, field) in fields.iter().enumerate() {
        match rows.last_mut() {
            Some(row) if field.inline && row.len() < 3 && row.iter().all(|(_, field)| field.inline) => row.push((ix, field)),
            _ => rows.push(vec![(ix, field)]),
        }
    }
    div().mt_2().flex().flex_col().gap_2().children(rows.into_iter().map(|row| {
        div().flex().gap_4().children(row.into_iter().map(|(ix, field)| {
            div()
                .flex_1()
                .min_w_0()
                .text_size(px(14.))
                .line_height(px(18.))
                .child(div().font_weight(FontWeight::SEMIBOLD).child(field.name.clone()))
                .child(markdown(format!("{key}-field-{ix}").into(), &field.value, &message.mentions, false, context, cx))
        }))
    }))
}
