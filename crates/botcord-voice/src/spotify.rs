//! Spotify links. With a Spotify Premium account connected, songs play from
//! Spotify itself (see [`crate::spotify_account`]). Without one, BotCord
//! reads the song from Spotify's embed page and plays the same song from
//! YouTube, picking the video whose length matches, which can be wrong.

use std::time::Duration;

use serde_json::Value;

use crate::TrackInfo;

/// Spotify sends its pages' details only to browsers.
pub const USER_AGENT: &str = "Mozilla/5.0 (X11; Linux x86_64)";

/// How many YouTube results are weighed for each song.
const CANDIDATES: usize = 10;

/// A song from Spotify.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Song {
    pub info: TrackInfo,
    /// The first artist, for searching.
    pub artist: Option<String>,
}

impl Song {
    /// What to search YouTube for. Spotify's " - 2009 Remaster" and the
    /// like only get in the way.
    pub fn search(&self) -> String {
        let title = self.info.title.as_deref().unwrap_or_default();
        let title = title.split(" - ").next().unwrap_or(title);
        match &self.artist {
            Some(artist) => format!("{artist} - {title}"),
            None => title.to_owned(),
        }
    }
}

pub fn is_spotify(url: &str) -> bool {
    let rest = url.trim().trim_start_matches("https://").trim_start_matches("http://");
    rest.starts_with("open.spotify.com/") || rest.starts_with("spotify.link/") || rest.starts_with("spotify.app.link/")
}

/// What a link is of, and its id: `("track", "4cOd…")`.
pub(crate) fn kind_and_id(url: &str) -> Option<(String, String)> {
    let path = url.split("open.spotify.com/").nth(1)?;
    let path = path.split(['?', '#']).next()?;
    let mut parts = path.split('/').filter(|part| !part.is_empty() && !part.starts_with("intl-") && *part != "embed");
    Some((parts.next()?.to_owned(), parts.next()?.to_owned()))
}

/// Where a short link (spotify.link) goes; other links as they are.
pub(crate) async fn follow(url: &str) -> Result<String, String> {
    follow_with(&reqwest::Client::new(), url).await
}

async fn follow_with(http: &reqwest::Client, url: &str) -> Result<String, String> {
    let url = url.trim();
    if url.contains("open.spotify.com/") {
        return Ok(url.to_owned());
    }
    let response = http.get(url).header("User-Agent", USER_AGENT).send().await.map_err(|error| format!("Couldn't reach Spotify: {error}"))?;
    Ok(response.url().to_string())
}

/// The embed page's data about what a link is of. Short links are followed
/// to the page they stand for first.
async fn entity(http: &reqwest::Client, url: &str) -> Result<(String, Value), String> {
    let unreachable = |error: reqwest::Error| format!("Couldn't reach Spotify: {error}");
    let url = follow_with(http, url).await?;
    let (kind, id) = kind_and_id(&url).ok_or("That Spotify link isn't a song, album or playlist.")?;
    let page = async { http.get(format!("https://open.spotify.com/embed/{kind}/{id}")).header("User-Agent", USER_AGENT).send().await?.error_for_status()?.text().await };
    let page = page.await.map_err(unreachable)?;
    let data = page.split("<script id=\"__NEXT_DATA__\"").nth(1).and_then(|rest| Some(&rest[rest.find('>')? + 1..rest.find("</script>")?])).ok_or("Couldn't read that Spotify page.")?;
    let data: Value = serde_json::from_str(data).map_err(|_| "Couldn't read that Spotify page.".to_owned())?;
    let entity = data.pointer("/props/pageProps/state/data/entity").cloned().ok_or("Couldn't find that on Spotify.")?;
    Ok((kind, entity))
}

/// Reads the song a Spotify link is for.
pub async fn look_up(http: &reqwest::Client, url: &str) -> Result<Song, String> {
    let (kind, entity) = entity(http, url).await?;
    if kind != "track" {
        return Err("That Spotify link isn't a song.".into());
    }
    let artists: Vec<String> = entity["artists"].as_array().into_iter().flatten().filter_map(|artist| artist["name"].as_str().map(str::to_owned)).collect();
    let thumbnail = entity.pointer("/visualIdentity/image/0/url").and_then(Value::as_str).map(str::to_owned);
    Ok(Song {
        info: TrackInfo {
            title: entity["title"].as_str().or(entity["name"].as_str()).map(str::to_owned),
            artist: (!artists.is_empty()).then(|| artists.join(", ")),
            duration: entity["duration"].as_u64().filter(|ms| *ms > 0).map(Duration::from_millis),
            thumbnail,
        },
        artist: artists.into_iter().next(),
    })
}

/// One YouTube search result.
#[derive(Debug, Clone, PartialEq)]
struct Candidate {
    url: String,
    title: String,
    channel: String,
    seconds: Option<f64>,
}

/// Words that mark a different take on a song, unless Spotify's title
/// has them too.
const OTHER_TAKES: [&str; 19] = ["live", "cover", "remix", "sped up", "slowed", "nightcore", "karaoke", "8d", "instrumental", "reverb", "432hz", "acoustic", "mashup", "extended", "clean", "loop", "1 hour", "bass boosted", "reaction"];

/// Letters and digits only, lowercase, so "Official Arctic Monkeys" holds "arcticmonkeys".
fn squashed(text: &str) -> String {
    text.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

/// How far `candidate` is from `song`; lower is closer.
fn distance(song: &Song, candidate: &Candidate) -> f64 {
    let wanted = song.info.duration.map(|duration| duration.as_secs_f64());
    // YouTube rounds lengths and uploads gain a second or two, so those
    // don't count against an official upload.
    let mut score = match (wanted, candidate.seconds) {
        (Some(wanted), Some(seconds)) => ((seconds - wanted).abs() - 2.).max(0.),
        _ => 30.,
    };
    let title = candidate.title.to_lowercase();
    let spotify_title = song.info.title.as_deref().unwrap_or_default().to_lowercase();
    for word in OTHER_TAKES {
        // A different take, or not the take asked for.
        if title.contains(word) != spotify_title.contains(word) {
            score += 120.;
        }
    }
    // YouTube's own copies of releases, and the artist's own channel, have
    // the record as released rather than someone's reupload.
    let channel = squashed(&candidate.channel);
    let artist = song.artist.as_deref().map(squashed).unwrap_or_default();
    if candidate.channel.ends_with(" - Topic") || (!artist.is_empty() && channel.contains(&artist)) || channel.ends_with("vevo") {
        score -= 6.;
    }
    // Uploads called audio are the record without a video's intro.
    if title.contains("audio") {
        score -= 3.;
    }
    score
}

fn pick(song: &Song, candidates: &[Candidate]) -> Option<String> {
    candidates.iter().min_by(|a, b| distance(song, a).total_cmp(&distance(song, b))).map(|candidate| candidate.url.clone())
}

fn read_results(json: &str) -> Vec<Candidate> {
    let Ok(value) = serde_json::from_str::<Value>(json) else { return Vec::new() };
    value["entries"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|entry| {
            let id = entry["id"].as_str()?;
            Some(Candidate {
                url: format!("https://www.youtube.com/watch?v={id}"),
                title: entry["title"].as_str().unwrap_or_default().to_owned(),
                channel: entry["channel"].as_str().or(entry["uploader"].as_str()).unwrap_or_default().to_owned(),
                seconds: entry["duration"].as_f64(),
            })
        })
        .collect()
}

/// Finds `song` on YouTube: the closest of a few results, by length.
pub async fn find_on_youtube(song: &Song) -> Result<String, String> {
    let output = tokio::process::Command::new("yt-dlp")
        .args(["--flat-playlist", "-J", "--no-warnings", &format!("ytsearch{CANDIDATES}:{}", song.search())])
        .output()
        .await
        .map_err(|error| if error.kind() == std::io::ErrorKind::NotFound { "yt-dlp isn't installed, so links can't play.".to_owned() } else { format!("Couldn't search YouTube: {error}") })?;
    pick(song, &read_results(&String::from_utf8_lossy(&output.stdout))).ok_or_else(|| format!("Couldn't find {} on YouTube.", song.search()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn song(title: &str, seconds: u64) -> Song {
        Song { info: TrackInfo { title: Some(title.into()), artist: Some("Madonna".into()), duration: Some(Duration::from_secs(seconds)), thumbnail: None }, artist: Some("Madonna".into()) }
    }

    fn candidate(id: &str, title: &str, seconds: f64) -> Candidate {
        Candidate { url: id.into(), title: title.into(), channel: String::new(), seconds: Some(seconds) }
    }

    #[test]
    fn picks_by_length() {
        let results = [candidate("lyrics", "Madonna - Like A Prayer (Lyrics)", 244.), candidate("audio", "Madonna - Like A Prayer (Audio)", 339.), candidate("live", "Madonna - Like A Prayer (Live)", 341.)];
        assert_eq!(pick(&song("Like a Prayer", 341), &results).as_deref(), Some("audio"));
        // A live take wins when that's what was asked for.
        assert_eq!(pick(&song("Like a Prayer - Live", 341), &results).as_deref(), Some("live"));
        assert_eq!(song("Rio - 2009 Remaster", 337).search(), "Madonna - Rio");
    }

    #[test]
    fn prefers_the_artist() {
        let mut song = song("HUMBLE.", 177);
        song.artist = Some("Kendrick Lamar".into());
        let mut official = candidate("official", "Kendrick Lamar - HUMBLE.", 178.);
        official.channel = "Kendrick Lamar".into();
        let results = [candidate("lyrics", "Kendrick Lamar - HUMBLE. [Lyrics]", 178.), candidate("clean", "HUMBLE. - Kendrick Lamar | Lyrics Video (Clean Version)", 177.), official];
        assert_eq!(pick(&song, &results).as_deref(), Some("official"));
    }

    #[test]
    fn reads_links() {
        assert!(is_spotify("https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT?si=x"));
        assert!(!is_spotify("https://youtube.com/watch?v=x"));
        assert_eq!(kind_and_id("https://open.spotify.com/intl-tr/track/abc?si=x"), Some(("track".into(), "abc".into())));
        assert_eq!(kind_and_id("https://open.spotify.com/playlist/37i9"), Some(("playlist".into(), "37i9".into())));
    }

    #[test]
    fn reads_results() {
        let json = r#"{"entries":[{"id":"a1","title":"Song","channel":"Artist - Topic","duration":200.0},{"id":"b2","title":"Song (Official Video)","duration":230.0}]}"#;
        let results = read_results(json);
        assert_eq!(results.len(), 2);
        assert_eq!(results[0].url, "https://www.youtube.com/watch?v=a1");
        assert_eq!(results[0].channel, "Artist - Topic");
    }
}
