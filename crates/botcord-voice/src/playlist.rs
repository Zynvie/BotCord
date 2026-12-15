//! Links to many songs: YouTube and SoundCloud playlists through yt-dlp,
//! Spotify albums and playlists through their pages.

use crate::{Source, spotify};

/// One song of a list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub source: Source,
    pub name: Option<String>,
}

/// Whether `url` may be a list, worth looking at before it's queued.
pub fn is_list(url: &str) -> bool {
    let url = url.trim();
    if spotify::is_spotify(url) {
        return url.contains("/album/") || url.contains("/playlist/");
    }
    // YouTube's mixes (`list=RD…`) go on without end, so they play as one video.
    let youtube_list = url.split(['?', '&']).any(|part| part.strip_prefix("list=").is_some_and(|list| !list.starts_with("RD")));
    youtube_list || url.contains("soundcloud.com/") && url.contains("/sets/")
}

/// The songs in a list, in order.
pub async fn expand(url: &str) -> Result<Vec<Entry>, String> {
    let url = url.trim();
    if spotify::is_spotify(url) {
        return spotify_list(url).await;
    }
    let output = tokio::process::Command::new("yt-dlp")
        .args(["--flat-playlist", "-J", "--no-warnings", url])
        .output()
        .await
        .map_err(|error| if error.kind() == std::io::ErrorKind::NotFound { "yt-dlp isn't installed, so links can't play.".to_owned() } else { format!("Couldn't open that playlist: {error}") })?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(format!("Couldn't open that playlist: {}", error.trim().trim_start_matches("ERROR: ")));
    }
    read_ytdlp(&String::from_utf8_lossy(&output.stdout), url)
}

fn read_ytdlp(json: &str, url: &str) -> Result<Vec<Entry>, String> {
    let value: serde_json::Value = serde_json::from_str(json).map_err(|_| "Couldn't read that playlist.".to_owned())?;
    let Some(entries) = value.get("entries").and_then(|entries| entries.as_array()) else {
        // Not a list after all.
        return Ok(vec![Entry { source: Source::Link(url.to_owned()), name: None }]);
    };
    let songs: Vec<Entry> = entries
        .iter()
        .filter_map(|entry| {
            let link = entry.get("url").and_then(|url| url.as_str()).map(str::to_owned).or_else(|| {
                let id = entry.get("id")?.as_str()?;
                (entry.get("ie_key")?.as_str()? == "Youtube").then(|| format!("https://www.youtube.com/watch?v={id}"))
            })?;
            let name = entry.get("title").and_then(|title| title.as_str()).filter(|title| !title.starts_with('[')).map(str::to_owned);
            Some(Entry { source: Source::Link(link), name })
        })
        .collect();
    if songs.is_empty() { Err("That playlist is empty.".into()) } else { Ok(songs) }
}

async fn spotify_list(url: &str) -> Result<Vec<Entry>, String> {
    let songs = spotify::list(&reqwest::Client::new(), url).await?;
    Ok(songs.into_iter().map(|(link, name)| Entry { source: Source::Link(link), name: Some(name) }).collect())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn spots_lists() {
        assert!(is_list("https://www.youtube.com/playlist?list=PL123"));
        assert!(is_list("https://youtube.com/watch?v=abc&list=PL123"));
        assert!(!is_list("https://youtube.com/watch?v=abc&list=RDabc"));
        assert!(!is_list("https://youtube.com/watch?v=abc"));
        assert!(is_list("https://open.spotify.com/album/6eUW0wxWtzkFdaEFsTJto6"));
        assert!(is_list("https://open.spotify.com/playlist/37i9dQZF1DXcBWIGoYBM5M?si=x"));
        assert!(!is_list("https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT"));
        assert!(is_list("https://soundcloud.com/someone/sets/mix"));
    }

    #[test]
    fn reads_ytdlp() {
        let json = r#"{"_type":"playlist","entries":[{"_type":"url","ie_key":"Youtube","id":"a1","url":"https://www.youtube.com/watch?v=a1","title":"First"},{"_type":"url","ie_key":"Youtube","id":"b2","title":"[Private video]"}]}"#;
        let songs = read_ytdlp(json, "x").unwrap();
        assert_eq!(songs, vec![
            Entry { source: Source::Link("https://www.youtube.com/watch?v=a1".into()), name: Some("First".into()) },
            Entry { source: Source::Link("https://www.youtube.com/watch?v=b2".into()), name: None },
        ]);
        assert_eq!(read_ytdlp(r#"{"title":"one video"}"#, "x").unwrap().len(), 1);
    }
}
