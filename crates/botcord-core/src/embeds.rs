//! Attachments and embeds, as the chat view shows them.

use twilight_model::channel::{
    Attachment as DiscordAttachment,
    message::{Embed as DiscordEmbed, embed::EmbedField as DiscordField},
};

/// What kind of file an attachment is, for how it's shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FileKind {
    Image,
    Video,
    Audio,
    Archive,
    Code,
    Other,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Attachment {
    pub name: String,
    pub url: String,
    /// Discord's resizing proxy, for pictures.
    pub proxy_url: String,
    /// In bytes.
    pub size: u64,
    pub kind: FileKind,
    pub width: Option<u32>,
    pub height: Option<u32>,
    /// Hidden until clicked: Discord marks these by starting the name with
    /// `SPOILER_`.
    pub spoiler: bool,
    /// The alt text.
    pub description: Option<String>,
    /// Set for voice messages, shown with a play button and waveform.
    pub voice: Option<Voice>,
}

/// A voice message's length and loudness over time.
#[derive(Debug, Clone, PartialEq)]
pub struct Voice {
    pub seconds: f64,
    /// Up to 256 samples, 0 to 255.
    pub waveform: Vec<u8>,
}

impl Eq for Voice {}

impl Attachment {
    pub fn from_discord(attachment: &DiscordAttachment) -> Self {
        let kind = file_kind(attachment.content_type.as_deref(), &attachment.filename);
        Self {
            name: attachment.filename.clone(),
            url: attachment.url.clone(),
            proxy_url: attachment.proxy_url.clone(),
            size: attachment.size,
            kind,
            width: attachment.width.map(clamp_u32),
            height: attachment.height.map(clamp_u32),
            spoiler: attachment.filename.starts_with("SPOILER_"),
            description: attachment.description.clone().filter(|text| !text.trim().is_empty()),
            voice: attachment.duration_secs.zip(attachment.waveform.as_deref()).map(|(seconds, waveform)| Voice { seconds, waveform: decode_base64(waveform) }),
        }
    }

    /// Whether it's shown as a picture rather than a file card. Discord
    /// only does that for pictures it could read the size of.
    pub fn is_picture(&self) -> bool {
        self.kind == FileKind::Image && self.width.is_some() && self.height.is_some()
    }
}

/// Standard base64, as Discord sends waveforms. Anything that isn't base64
/// is skipped.
pub fn decode_base64(text: &str) -> Vec<u8> {
    let value = |c: u8| match c {
        b'A'..=b'Z' => Some(c - b'A'),
        b'a'..=b'z' => Some(c - b'a' + 26),
        b'0'..=b'9' => Some(c - b'0' + 52),
        b'+' | b'-' => Some(62),
        b'/' | b'_' => Some(63),
        _ => None,
    };
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let (mut bits, mut held) = (0u32, 0);
    for c in text.bytes().filter_map(value) {
        bits = (bits << 6) | u32::from(c);
        held += 6;
        if held >= 8 {
            held -= 8;
            out.push((bits >> held) as u8);
        }
    }
    out
}

fn clamp_u32(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// The kind of a file, from its MIME type or else its extension.
pub fn file_kind(content_type: Option<&str>, name: &str) -> FileKind {
    if let Some(mime) = content_type {
        let main = mime.split('/').next().unwrap_or_default();
        match main {
            "image" => return FileKind::Image,
            "video" => return FileKind::Video,
            "audio" => return FileKind::Audio,
            _ => {}
        }
    }
    let extension = name.rsplit_once('.').map(|(_, extension)| extension.to_ascii_lowercase()).unwrap_or_default();
    match extension.as_str() {
        "png" | "jpg" | "jpeg" | "gif" | "webp" | "avif" | "bmp" => FileKind::Image,
        "mp4" | "webm" | "mov" | "mkv" | "avi" => FileKind::Video,
        "mp3" | "ogg" | "wav" | "flac" | "m4a" | "opus" => FileKind::Audio,
        "zip" | "rar" | "7z" | "tar" | "gz" | "xz" | "zst" | "jar" => FileKind::Archive,
        "rs" | "py" | "js" | "ts" | "json" | "toml" | "yaml" | "yml" | "c" | "cpp" | "h" | "java" | "kt" | "go" | "sh"
        | "html" | "css" | "lua" | "txt" | "md" | "log" => FileKind::Code,
        _ => FileKind::Other,
    }
}

/// A file size the way Discord writes it, like "12.34 KB".
pub fn format_size(bytes: u64) -> String {
    const UNITS: [&str; 4] = ["KB", "MB", "GB", "TB"];
    if bytes < 1024 {
        return format!("{bytes} bytes");
    }
    let mut size = bytes as f64 / 1024.;
    let mut unit = 0;
    while size >= 1024. && unit < UNITS.len() - 1 {
        size /= 1024.;
        unit += 1;
    }
    format!("{size:.2} {}", UNITS[unit])
}

/// A picture or video in an embed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Media {
    pub url: String,
    pub proxy_url: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
}

impl Media {
    pub(crate) fn new(url: &str, proxy_url: Option<&String>, width: Option<u64>, height: Option<u64>) -> Self {
        Self { url: url.to_owned(), proxy_url: proxy_url.cloned(), width: width.map(clamp_u32), height: height.map(clamp_u32) }
    }
}

/// Where to load a picture from, at about the size it's drawn: Discord's
/// media proxy resizes it so big pictures don't have to be downloaded whole.
pub fn picture_url(url: &str, proxy_url: Option<&str>, width: u32, height: u32) -> String {
    let source = proxy_url.unwrap_or(url);
    if !source.starts_with("https://media.discordapp.net/") {
        return source.to_owned();
    }
    let joiner = if source.contains('?') { '&' } else { '?' };
    format!("{source}{joiner}width={width}&height={height}")
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmbedKind {
    /// Made by a bot or webhook, with any of the parts below.
    Rich,
    /// A link to a picture: shown as just the picture.
    Image,
    /// A link to a GIF (as a video): shown as its still picture.
    Gifv,
    /// A video, like YouTube's.
    Video,
    /// A link preview for a page.
    Link,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbedAuthor {
    pub name: String,
    pub url: Option<String>,
    pub icon_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbedField {
    pub name: String,
    pub value: String,
    pub inline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmbedFooter {
    pub text: String,
    pub icon_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Embed {
    pub kind: EmbedKind,
    pub url: Option<String>,
    /// The bar down its left side, as 0xRRGGBB.
    pub color: Option<u32>,
    /// The site it's from, like "YouTube".
    pub provider: Option<String>,
    pub author: Option<EmbedAuthor>,
    pub title: Option<String>,
    pub description: Option<String>,
    pub fields: Vec<EmbedField>,
    /// More than one when Discord merged embeds with the same link into a
    /// gallery.
    pub images: Vec<Media>,
    pub thumbnail: Option<Media>,
    pub video: Option<Media>,
    pub footer: Option<EmbedFooter>,
    /// Microseconds since the Unix epoch.
    pub timestamp: Option<i64>,
}

impl Embed {
    pub fn from_discord(embed: &DiscordEmbed) -> Self {
        let kind = match embed.kind.as_str() {
            "image" => EmbedKind::Image,
            "gifv" => EmbedKind::Gifv,
            "video" => EmbedKind::Video,
            "rich" => EmbedKind::Rich,
            _ => EmbedKind::Link,
        };
        let text = |text: &Option<String>| text.clone().filter(|text| !text.trim().is_empty());
        Self {
            kind,
            url: text(&embed.url),
            color: embed.color,
            provider: embed.provider.as_ref().and_then(|provider| text(&provider.name)),
            author: embed.author.as_ref().filter(|author| !author.name.trim().is_empty()).map(|author| EmbedAuthor {
                name: author.name.clone(),
                url: text(&author.url),
                icon_url: author.proxy_icon_url.clone().or_else(|| author.icon_url.clone()),
            }),
            title: text(&embed.title),
            description: text(&embed.description),
            fields: embed.fields.iter().map(field).collect(),
            images: embed
                .image
                .iter()
                .map(|image| Media::new(&image.url, image.proxy_url.as_ref(), image.width, image.height))
                .collect(),
            thumbnail: embed.thumbnail.as_ref().map(|thumbnail| {
                Media::new(&thumbnail.url, thumbnail.proxy_url.as_ref(), thumbnail.width, thumbnail.height)
            }),
            video: embed.video.as_ref().and_then(|video| {
                Some(Media::new(video.url.as_deref()?, video.proxy_url.as_ref(), video.width, video.height))
            }),
            footer: embed.footer.as_ref().filter(|footer| !footer.text.trim().is_empty()).map(|footer| EmbedFooter {
                text: footer.text.clone(),
                icon_url: footer.proxy_icon_url.clone().or_else(|| footer.icon_url.clone()),
            }),
            timestamp: embed.timestamp.map(|timestamp| timestamp.as_micros()),
        }
    }

    /// Whether it's shown as just a picture, with no card around it.
    pub fn is_bare_picture(&self) -> bool {
        matches!(self.kind, EmbedKind::Image | EmbedKind::Gifv) && self.thumbnail.is_some()
    }

    /// Whether only its images are set, so it adds to the gallery of the
    /// embed before it.
    fn is_gallery_part(&self) -> bool {
        self.kind == EmbedKind::Rich
            && !self.images.is_empty()
            && self.title.is_none()
            && self.description.is_none()
            && self.fields.is_empty()
            && self.author.is_none()
            && self.footer.is_none()
            && self.thumbnail.is_none()
    }
}

fn field(field: &DiscordField) -> EmbedField {
    EmbedField { name: field.name.clone(), value: field.value.clone(), inline: field.inline }
}

/// A message's embeds, with the image-only ones that share a link with the
/// one before merged into it, as Discord shows up to four pictures in one
/// embed.
pub fn embeds(embeds: &[DiscordEmbed]) -> Vec<Embed> {
    let mut out: Vec<Embed> = Vec::new();
    for embed in embeds.iter().map(Embed::from_discord) {
        if let Some(last) = out.last_mut()
            && embed.url.is_some()
            && embed.url == last.url
            && embed.is_gallery_part()
            && last.images.len() < 4
        {
            last.images.extend(embed.images);
            continue;
        }
        out.push(embed);
    }
    out
}

/// Whether the text is nothing but the link a picture embed shows, which
/// Discord then hides.
pub fn only_picture_link(text: &str, embeds: &[Embed]) -> bool {
    let text = text.trim();
    !text.is_empty()
        && !text.contains(char::is_whitespace)
        && embeds.iter().any(|embed| embed.is_bare_picture() && embed.url.as_deref() == Some(text))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn embed(value: serde_json::Value) -> DiscordEmbed {
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn sorts_files_by_kind() {
        assert_eq!(file_kind(Some("image/png"), "a"), FileKind::Image);
        assert_eq!(file_kind(None, "clip.MP4"), FileKind::Video);
        assert_eq!(file_kind(Some("application/zip"), "mod.jar"), FileKind::Archive);
        assert_eq!(file_kind(None, "README"), FileKind::Other);
    }

    #[test]
    fn writes_sizes_like_discord() {
        assert_eq!(format_size(512), "512 bytes");
        assert_eq!(format_size(12_636), "12.34 KB");
        assert_eq!(format_size(5 * 1024 * 1024), "5.00 MB");
    }

    #[test]
    fn merges_galleries_and_hides_picture_links() {
        let merged = embeds(&[
            embed(serde_json::json!({"type": "rich", "url": "https://a.dev", "title": "Shots", "image": {"url": "https://a.dev/1.png"}})),
            embed(serde_json::json!({"type": "rich", "url": "https://a.dev", "image": {"url": "https://a.dev/2.png"}})),
            embed(serde_json::json!({"type": "rich", "url": "https://b.dev", "image": {"url": "https://b.dev/3.png"}})),
        ]);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].images.len(), 2);

        let picture = embeds(&[embed(serde_json::json!({
            "type": "image", "url": "https://x.dev/cat.png", "thumbnail": {"url": "https://x.dev/cat.png", "width": 10, "height": 10}
        }))]);
        assert!(only_picture_link(" https://x.dev/cat.png ", &picture));
        assert!(!only_picture_link("look https://x.dev/cat.png", &picture));
    }

    #[test]
    fn asks_the_media_proxy_for_smaller_pictures() {
        assert_eq!(
            picture_url("https://cdn.discordapp.com/a.png", Some("https://media.discordapp.net/a.png?ex=1"), 400, 300),
            "https://media.discordapp.net/a.png?ex=1&width=400&height=300"
        );
        assert_eq!(picture_url("https://x.dev/a.png", None, 400, 300), "https://x.dev/a.png");
    }
}
