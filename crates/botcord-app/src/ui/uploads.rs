//! Files waiting in the message box to be sent: reading them, and the row
//! of cards above the text, like Discord's.

use std::{path::PathBuf, rc::Rc, sync::Arc};

use botcord_core::{
    embeds::{self, FileKind},
    session::Upload,
};
use gpui_kit::assets::IconName;
use gpui_kit::component::Icon;
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use super::tooltip::{Tooltip, TooltipExt as _};
use crate::theme::ActiveColors;

/// How big a card is.
const CARD: f32 = 200.;

/// A file in the message box.
pub struct Attached {
    pub id: usize,
    pub upload: Upload,
    /// For pictures, what's shown on the card.
    preview: Option<Arc<Image>>,
}

impl Attached {
    pub fn new(id: usize, name: String, bytes: Arc<[u8]>) -> Self {
        let preview = picture_format(&name).map(|format| Arc::new(Image::from_bytes(format, bytes.to_vec())));
        Self { id, upload: Upload { name, bytes, spoiler: false }, preview }
    }
}

/// The format of a picture GPUI can show, by its name.
pub(crate) fn picture_format(name: &str) -> Option<ImageFormat> {
    let extension = name.rsplit_once('.')?.1.to_ascii_lowercase();
    Some(match extension.as_str() {
        "png" => ImageFormat::Png,
        "jpg" | "jpeg" => ImageFormat::Jpeg,
        "gif" => ImageFormat::Gif,
        "webp" => ImageFormat::Webp,
        "bmp" => ImageFormat::Bmp,
        _ => return None,
    })
}

/// What to call a pasted picture, as Discord does.
pub fn pasted_name(format: ImageFormat) -> String {
    let extension = match format {
        ImageFormat::Jpeg => "jpg",
        ImageFormat::Gif => "gif",
        ImageFormat::Webp => "webp",
        ImageFormat::Bmp => "bmp",
        ImageFormat::Svg => "svg",
        ImageFormat::Tiff => "tiff",
        _ => "png",
    };
    format!("image.{extension}")
}

/// A file read from disk, or why it can't be sent.
pub enum Read {
    File(String, Arc<[u8]>),
    TooBig,
    Failed(String, String),
}

/// Reads the files at `paths`, leaving folders out and not reading any
/// bigger than `limit`. Blocks, so it's run off the main thread.
pub fn read(paths: Vec<PathBuf>, limit: u64) -> Vec<Read> {
    let mut out = Vec::new();
    for path in paths {
        let name = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "file".to_owned());
        match std::fs::metadata(&path) {
            Ok(metadata) if metadata.is_dir() => {}
            Ok(metadata) if metadata.len() > limit => out.push(Read::TooBig),
            Ok(_) => match std::fs::read(&path) {
                Ok(bytes) => out.push(Read::File(name, bytes.into())),
                Err(error) => out.push(Read::Failed(name, error.to_string())),
            },
            Err(error) => out.push(Read::Failed(name, error.to_string())),
        }
    }
    out
}

/// Files copied in a file manager. GPUI's Linux clipboard only reads text
/// and pictures, so this asks the system clipboard for its file list. Blocks
/// until the app holding the clipboard answers, so it's run off the main
/// thread: when BotCord holds it, the main thread is what answers.
#[cfg(any(target_os = "linux", target_os = "freebsd"))]
pub fn copied_files() -> Vec<PathBuf> {
    use std::sync::Mutex;
    // Kept open, since opening one starts a connection and a thread.
    static CLIPBOARD: Mutex<Option<arboard::Clipboard>> = Mutex::new(None);
    let mut clipboard = CLIPBOARD.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    if clipboard.is_none() {
        *clipboard = arboard::Clipboard::new().inspect_err(|error| tracing::debug!("no clipboard for copied files: {error}")).ok();
    }
    let Some(clipboard) = clipboard.as_mut() else { return Vec::new() };
    clipboard.get().file_list().unwrap_or_default()
}

/// Windows and macOS hand copied files to GPUI already.
#[cfg(not(any(target_os = "linux", target_os = "freebsd")))]
pub fn copied_files() -> Vec<PathBuf> {
    Vec::new()
}

/// What's said when a file is over the limit.
pub fn too_big(limit: u64) -> String {
    format!("That file is too big. The most a bot can send here is {} per file.", embeds::format_size(limit))
}

/// Runs with a card's file.
pub type OnFile = Rc<dyn Fn(usize, &mut Window, &mut App)>;

/// The cards for the files in the message box.
pub fn tray(files: &[Attached], spoiler: OnFile, remove: OnFile, cx: &App) -> impl IntoElement {
    let c = cx.colors();
    div()
        .id("upload-tray")
        .flex()
        .gap_3()
        .p_3()
        .overflow_x_scroll()
        .children(files.iter().map(|file| {
            let id = file.id;
            let hidden = file.upload.spoiler;
            let icon = match embeds::file_kind(None, &file.upload.name) {
                FileKind::Image => IconName::Image,
                FileKind::Video => IconName::Film,
                FileKind::Audio => IconName::Music,
                FileKind::Archive => IconName::FileArchive,
                FileKind::Code => IconName::FileCode,
                FileKind::Other => IconName::File,
            };
            let picture = match &file.preview {
                Some(image) => img(ImageSource::Image(image.clone())).size_full().rounded(px(4.)).object_fit(ObjectFit::Cover).into_any_element(),
                None => Icon::new(icon).size(px(48.)).text_color(c.text_muted).into_any_element(),
            };
            let (spoiler, remove) = (spoiler.clone(), remove.clone());
            let button = |name: &'static str, icon: IconName| {
                div()
                    .id(SharedString::from(format!("upload-{name}-{id}")))
                    .size(px(28.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(4.))
                    .cursor_pointer()
                    .hover(|style| style.bg(c.hover))
                    .child(Icon::new(icon).size(px(18.)))
            };
            div()
                .flex_none()
                .relative()
                .w(px(CARD))
                .h(px(CARD))
                .p_2()
                .flex()
                .flex_col()
                .gap_2()
                .rounded(px(4.))
                .bg(c.sidebar)
                .child(
                    div()
                        .relative()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .items_center()
                        .justify_center()
                        .rounded(px(4.))
                        .bg(c.chat)
                        .child(picture)
                        // Discord blurs it; this covers it instead.
                        .when(hidden, |this| {
                            this.child(
                                div()
                                    .absolute()
                                    .inset_0()
                                    .rounded(px(4.))
                                    .bg(hsla(0., 0., 0.08, 0.92))
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .child(
                                        div()
                                            .px_3()
                                            .py_1()
                                            .rounded_full()
                                            .bg(hsla(0., 0., 0., 0.6))
                                            .text_size(px(13.))
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(white())
                                            .child("SPOILER"),
                                    ),
                            )
                        }),
                )
                .child(div().flex_none().truncate().text_size(px(14.)).child(file.upload.name.clone()))
                // The buttons sit in the corner, over the picture.
                .child(
                    div()
                        .absolute()
                        .top(px(4.))
                        .right(px(4.))
                        .flex()
                        .p(px(2.))
                        .rounded(px(6.))
                        .bg(c.card)
                        .border_1()
                        .border_color(c.border)
                        .shadow_md()
                        .text_color(c.text_muted)
                        .child(
                            button("spoiler", if hidden { IconName::EyeOff } else { IconName::Eye })
                                .on_click(move |_, window, cx| spoiler(id, window, cx))
                                .with_tooltip(SharedString::from(format!("upload-spoiler-tip-{id}")), Tooltip::text(if hidden { "Remove Spoiler" } else { "Mark Spoiler" })),
                        )
                        .child(
                            button("remove", IconName::Trash)
                                .text_color(c.danger)
                                .on_click(move |_, window, cx| remove(id, window, cx))
                                .with_tooltip(SharedString::from(format!("upload-remove-tip-{id}")), Tooltip::text("Remove Attachment")),
                        ),
                )
        }))
}
