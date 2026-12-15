//! Spotify links. Spotify's audio is locked (DRM), so nothing outside its
//! own apps can play it; like music bots, BotCord reads the song's name from
//! its page and plays the same song from YouTube.

use crate::TrackInfo;

/// A song from a Spotify page.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Song {
    pub info: TrackInfo,
}

impl Song {
    /// What to search YouTube for.
    pub fn search(&self) -> String {
        let title = self.info.title.as_deref().unwrap_or_default();
        match &self.info.artist {
            Some(artist) => format!("{artist} - {title} audio"),
            None => format!("{title} audio"),
        }
    }
}

/// Spotify sends its pages' song details only to browsers.
pub const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64)";

/// The songs an album or playlist page links to, in order. Spotify's page
/// lists up to the first 30 or so.
pub fn song_links(page: &str) -> Vec<String> {
    let mut links: Vec<String> = Vec::new();
    for piece in page.split("<meta").skip(1) {
        let element = &piece[..piece.find('>').unwrap_or(piece.len())];
        if !element.contains("name=\"music:song\"") {
            continue;
        }
        if let Some(link) = element.split("content=\"").nth(1).and_then(|rest| rest.split('"').next()).map(unescape)
            && !links.contains(&link)
        {
            links.push(link);
        }
    }
    links
}

pub fn is_spotify(url: &str) -> bool {
    let rest = url.trim().trim_start_matches("https://").trim_start_matches("http://");
    rest.starts_with("open.spotify.com/") || rest.starts_with("spotify.link/") || rest.starts_with("spotify.app.link/")
}

/// Reads the song a Spotify link is for.
pub async fn look_up(http: &reqwest::Client, url: &str) -> Result<Song, String> {
    let page = async { http.get(url.trim()).header("User-Agent", USER_AGENT).send().await?.error_for_status()?.text().await };
    let page = page.await.map_err(|error| format!("Couldn't reach Spotify: {error}"))?;
    read_page(&page)
}

fn read_page(page: &str) -> Result<Song, String> {
    match meta(page, "og:type").as_deref() {
        Some("music.song") => {}
        Some("music.album" | "music.playlist") => return Err("Only Spotify songs can play, not albums or playlists.".into()),
        _ => return Err("That Spotify link isn't a song.".into()),
    }
    let title = meta(page, "og:title").ok_or("Couldn't find that song's name on Spotify.")?;
    // "Artist · Album · Song · Year"
    let artist = meta(page, "og:description").and_then(|description| description.split(" · ").next().map(str::to_owned)).filter(|artist| !artist.is_empty());
    Ok(Song { info: TrackInfo { title: Some(title), artist, duration: None, thumbnail: meta(page, "og:image") } })
}

/// A `<meta property=… content=…>` value.
fn meta(page: &str, property: &str) -> Option<String> {
    let tag = format!("property=\"{property}\"");
    let at = page.find(&tag)?;
    let start = page[..at].rfind('<')?;
    let end = at + page[at..].find('>')?;
    let element = &page[start..end];
    let content = element.split("content=\"").nth(1)?;
    Some(unescape(&content[..content.find('"')?]))
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';').filter(|end| *end <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let entity = &rest[1..end];
        let ch = match entity {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => entity.strip_prefix("#x").or_else(|| entity.strip_prefix("#X")).map_or_else(|| entity.strip_prefix('#').and_then(|n| n.parse().ok()), |hex| u32::from_str_radix(hex, 16).ok()).and_then(char::from_u32),
        };
        match ch {
            Some(ch) => {
                out.push(ch);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_songs() {
        let page = r#"<meta property="og:title" content="Don&#x27;t Stop Me Now"/><meta property="og:description" content="Queen · Jazz · Song · 1978"/><meta property="og:type" content="music.song"/><meta property="og:image" content="https://i.scdn.co/image/a"/>"#;
        let song = read_page(page).unwrap();
        assert_eq!(song.info.title.as_deref(), Some("Don't Stop Me Now"));
        assert_eq!(song.info.artist.as_deref(), Some("Queen"));
        assert_eq!(song.search(), "Queen - Don't Stop Me Now audio");
        assert!(read_page(r#"<meta property="og:type" content="music.album"/>"#).unwrap_err().contains("albums"));
        assert!(is_spotify("https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT?si=x"));
        assert!(!is_spotify("https://youtube.com/watch?v=x"));
        let album = r#"<meta name="music:song" content="https://open.spotify.com/track/a"/><meta name="music:song:track" content="1"/><meta name="music:song" content="https://open.spotify.com/track/b"/>"#;
        assert_eq!(song_links(album), ["https://open.spotify.com/track/a", "https://open.spotify.com/track/b"]);
    }
}
