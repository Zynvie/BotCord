//! Searching YouTube, through yt-dlp, for songs to play.

use std::time::Duration;

use serde_json::Value;

use crate::spotify_library::Song;

/// How many results a search shows.
const RESULTS: usize = 20;

/// Videos matching `query`, best first.
pub async fn search(query: &str) -> Result<Vec<Song>, String> {
    let output = tokio::process::Command::new("yt-dlp")
        .args(["--flat-playlist", "-J", "--no-warnings", &format!("ytsearch{RESULTS}:{query}")])
        .output()
        .await
        .map_err(|error| if error.kind() == std::io::ErrorKind::NotFound { "yt-dlp isn't installed, so YouTube can't be searched.".to_owned() } else { format!("Couldn't search YouTube: {error}") })?;
    if !output.status.success() && output.stdout.is_empty() {
        return Err("Couldn't search YouTube.".into());
    }
    Ok(read_results(&String::from_utf8_lossy(&output.stdout)))
}

fn read_results(json: &str) -> Vec<Song> {
    let Ok(value) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    value["entries"].as_array().into_iter().flatten().filter_map(read_video).collect()
}

fn read_video(entry: &Value) -> Option<Song> {
    let id = entry["id"].as_str()?;
    // Channels and playlists can show up in results; only videos play.
    if entry["ie_key"].as_str().is_some_and(|key| key != "Youtube") {
        return None;
    }
    Some(Song {
        link: format!("https://www.youtube.com/watch?v={id}"),
        title: entry["title"].as_str()?.to_owned(),
        artist: entry["channel"].as_str().or(entry["uploader"].as_str()).unwrap_or_default().to_owned(),
        album: None,
        duration: entry["duration"].as_f64().filter(|seconds| *seconds > 0.).map(Duration::from_secs_f64),
        image: thumbnail(&entry["thumbnails"]).or_else(|| Some(format!("https://i.ytimg.com/vi/{id}/mqdefault.jpg"))),
    })
}

/// A small thumbnail: the first at least 240 wide, or the largest.
fn thumbnail(thumbnails: &Value) -> Option<String> {
    let thumbnails = thumbnails.as_array()?;
    thumbnails
        .iter()
        .filter(|thumbnail| thumbnail["width"].as_u64().is_some_and(|width| width >= 240))
        .min_by_key(|thumbnail| thumbnail["width"].as_u64())
        .or(thumbnails.last())?["url"]
        .as_str()
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::read_results;

    #[test]
    fn reads_videos() {
        let json = r#"{"entries":[{"ie_key":"Youtube","id":"dQw4w9WgXcQ","title":"Never Gonna Give You Up","channel":"Rick Astley","duration":213.0,"thumbnails":[{"url":"small","width":168},{"url":"mid","width":336},{"url":"big","width":686}]},{"ie_key":"YoutubeTab","id":"UCx","title":"A channel"},{"ie_key":"Youtube","id":"live","title":"Live now"}]}"#;
        let songs = read_results(json);
        assert_eq!(songs.len(), 2);
        assert_eq!(songs[0].link, "https://www.youtube.com/watch?v=dQw4w9WgXcQ");
        assert_eq!(songs[0].artist, "Rick Astley");
        assert_eq!(songs[0].image.as_deref(), Some("mid"));
        assert_eq!(songs[1].duration, None);
        assert_eq!(songs[1].image.as_deref(), Some("https://i.ytimg.com/vi/live/mqdefault.jpg"));
    }
}
