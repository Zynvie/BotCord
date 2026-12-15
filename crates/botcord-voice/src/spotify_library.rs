//! The connected Spotify account's library: playlists, liked songs, saved
//! albums, and search. Most of it is read over Spotify's own connection (see
//! `spotify_desktop`), the rest from the Web API.
//!
//! What was read is kept in `library.json` in the Spotify folder, readable
//! only by this user, so the player opens with it at once and refreshes it
//! quietly. It holds names of playlists and songs, never the login.

use std::{
    collections::HashMap,
    sync::{LazyLock, Mutex},
    time::Duration,
};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tokio::sync::mpsc::UnboundedSender;

use crate::{spotify_account, TrackInfo};

const API: &str = "https://api.spotify.com/v1";
/// Past this many songs a list stops loading, so a huge one stays quick.
const MOST_SONGS: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Liked,
    Playlist,
    Album,
}

/// A playlist, album or the liked songs.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    pub kind: Kind,
    /// Spotify's id; empty for the liked songs.
    pub id: String,
    pub name: String,
    /// Who made it, or the album's artists.
    pub by: Option<String>,
    pub songs: Option<u32>,
    pub image: Option<String>,
    /// Changes whenever a playlist does, so unchanged ones aren't read again.
    #[serde(default)]
    pub revision: Option<String>,
}

impl Collection {
    /// Whether `other` is the same list, perhaps as it was before a change.
    pub fn same(&self, other: &Collection) -> bool {
        self.kind == other.kind && self.id == other.id
    }

    fn key(&self) -> String {
        self.link().unwrap_or_else(|| "liked".to_owned())
    }

    pub fn link(&self) -> Option<String> {
        match self.kind {
            Kind::Liked => None,
            Kind::Playlist => Some(format!("https://open.spotify.com/playlist/{}", self.id)),
            Kind::Album => Some(format!("https://open.spotify.com/album/{}", self.id)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Song {
    pub link: String,
    pub title: String,
    pub artist: String,
    pub album: Option<String>,
    pub duration: Option<Duration>,
    pub image: Option<String>,
}

impl Song {
    /// What the queue shows until it plays.
    pub fn name(&self) -> String {
        if self.artist.is_empty() { self.title.clone() } else { format!("{} · {}", self.title, self.artist) }
    }
}

async fn token() -> Result<String, String> {
    spotify_account::web_token().await
}

/// What was read last, as kept on disk.
#[derive(Default, Serialize, Deserialize)]
struct Saved {
    library: Vec<Collection>,
    songs: HashMap<String, SavedSongs>,
}

#[derive(Serialize, Deserialize)]
struct SavedSongs {
    revision: Option<String>,
    songs: Vec<Song>,
}

/// Read from disk the first time it's wanted.
static SAVED: LazyLock<Mutex<Option<Saved>>> = LazyLock::new(Mutex::default);

const SAVED_FILE: &str = "library.json";

fn with_saved<T>(f: impl FnOnce(&mut Saved) -> T) -> T {
    let mut slot = SAVED.lock().unwrap();
    let saved = slot.get_or_insert_with(|| {
        spotify_account::folder().and_then(|dir| std::fs::read(dir.join(SAVED_FILE)).ok()).and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    });
    f(saved)
}

fn store() {
    let Some(dir) = spotify_account::folder() else { return };
    if let Some(bytes) = with_saved(|saved| serde_json::to_vec(saved).ok()) {
        spotify_account::write_private(&dir.join(SAVED_FILE), &bytes);
    }
}

/// Forgets what was read, for when the account changes.
pub(crate) fn forget() {
    *SAVED.lock().unwrap() = Some(Saved::default());
    if let Some(dir) = spotify_account::folder() {
        let _ = std::fs::remove_file(dir.join(SAVED_FILE));
    }
}

/// The library as last read, to show while it's read again.
pub fn saved_library() -> Option<Vec<Collection>> {
    if !spotify_account::connected() {
        return None;
    }
    with_saved(|saved| (!saved.library.is_empty()).then(|| saved.library.clone()))
}

/// A list's songs as last read, and whether they're surely still right:
/// a playlist whose revision hasn't changed since.
pub fn saved_songs(collection: &Collection) -> Option<(Vec<Song>, bool)> {
    if !spotify_account::connected() {
        return None;
    }
    with_saved(|saved| {
        let kept = saved.songs.get(&collection.key())?;
        let current = collection.revision.is_some() && kept.revision == collection.revision;
        Some((kept.songs.clone(), current))
    })
}

/// A song from a list read before, so playing it needn't ask Spotify what it is.
pub(crate) fn known(link: &str) -> Option<crate::spotify::Song> {
    let (_, id) = crate::spotify::kind_and_id(link)?;
    let song = with_saved(|saved| saved.songs.values().flat_map(|kept| &kept.songs).find(|song| crate::spotify::kind_and_id(&song.link).is_some_and(|(_, other)| other == id)).cloned())?;
    let first = song.artist.split(", ").next().filter(|artist| !artist.is_empty()).map(str::to_owned);
    Some(crate::spotify::Song {
        info: TrackInfo { title: Some(song.title), artist: (!song.artist.is_empty()).then_some(song.artist), duration: song.duration, thumbnail: song.image },
        artist: first,
    })
}

/// Waits Spotify asks for that are this short are waited out; longer ones fail.
const LONGEST_WAIT: Duration = Duration::from_secs(30);

async fn get(http: &reqwest::Client, token: &str, url: &str) -> Result<Value, String> {
    get_with(http, token, url, true).await
}

/// `patient`: wait out Spotify asking to slow down, rather than giving up.
async fn get_with(http: &reqwest::Client, token: &str, url: &str, patient: bool) -> Result<Value, String> {
    let mut tries = 0;
    let response = loop {
        let response = http.get(url).bearer_auth(token).send().await.map_err(|error| format!("Couldn't reach Spotify: {error}"))?;
        // BotCord shares its Spotify app with every librespot app, so Spotify
        // often asks it to slow down for a few seconds.
        if response.status() == reqwest::StatusCode::TOO_MANY_REQUESTS {
            let wait = response.headers().get(reqwest::header::RETRY_AFTER).and_then(|value| value.to_str().ok()?.trim().parse::<u64>().ok()).map_or(Duration::from_secs(5), Duration::from_secs);
            tries += 1;
            if !patient || tries > 4 || wait > LONGEST_WAIT {
                return Err(format!("Spotify is getting too many requests from apps like BotCord. Try again in {}.", wait_text(wait)));
            }
            tokio::time::sleep(wait + Duration::from_millis(500)).await;
            continue;
        }
        break response;
    };
    let status = response.status();
    if !status.is_success() {
        return Err(format!("Spotify answered {status}."));
    }
    let body = response.text().await.map_err(|error| format!("Couldn't reach Spotify: {error}"))?;
    serde_json::from_str(&body).map_err(|_| "Couldn't read Spotify's answer.".to_owned())
}

fn wait_text(wait: Duration) -> String {
    match wait.as_secs() {
        0..=89 => format!("{} seconds", wait.as_secs().max(1)),
        90..=5399 => format!("{} minutes", wait.as_secs().div_ceil(60)),
        secs => format!("{} hours", secs.div_ceil(3600)),
    }
}

/// Every page of a paged list, from `url` on.
async fn pages(http: &reqwest::Client, token: &str, url: String, most: usize) -> Result<Vec<Value>, String> {
    pages_with(http, token, url, most, true).await
}

async fn pages_with(http: &reqwest::Client, token: &str, url: String, most: usize, patient: bool) -> Result<Vec<Value>, String> {
    let mut items = Vec::new();
    let mut next = Some(url);
    while let Some(url) = next.take() {
        let page = get_with(http, token, &url, patient).await?;
        items.extend(page["items"].as_array().into_iter().flatten().cloned());
        if items.len() < most {
            next = page["next"].as_str().map(str::to_owned);
        }
    }
    items.truncate(most);
    Ok(items)
}

fn image(images: &Value) -> Option<String> {
    // Spotify lists the largest first; a mid-sized one is plenty.
    let images = images.as_array()?;
    images.iter().rev().find(|image| image["width"].as_u64().is_none_or(|width| width >= 120)).or(images.first())?["url"].as_str().map(str::to_owned)
}

fn artists(artists: &Value) -> String {
    artists.as_array().into_iter().flatten().filter_map(|artist| artist["name"].as_str()).collect::<Vec<_>>().join(", ")
}

fn read_song(track: &Value, album: Option<&Value>) -> Option<Song> {
    if track["type"].as_str().is_some_and(|kind| kind != "track") || track["is_local"].as_bool() == Some(true) {
        return None;
    }
    let id = track["id"].as_str()?;
    let album = album.unwrap_or(&track["album"]);
    Some(Song {
        link: format!("https://open.spotify.com/track/{id}"),
        title: track["name"].as_str()?.to_owned(),
        artist: artists(&track["artists"]),
        album: album["name"].as_str().map(str::to_owned),
        duration: track["duration_ms"].as_u64().map(Duration::from_millis),
        image: image(&album["images"]),
    })
}

fn read_playlist(playlist: &Value) -> Option<Collection> {
    Some(Collection {
        kind: Kind::Playlist,
        id: playlist["id"].as_str()?.to_owned(),
        name: playlist["name"].as_str()?.to_owned(),
        by: playlist.pointer("/owner/display_name").and_then(Value::as_str).map(str::to_owned),
        songs: playlist.pointer("/tracks/total").or(playlist.pointer("/items/total")).and_then(Value::as_u64).map(|total| total as u32),
        image: image(&playlist["images"]),
        // The Web API's snapshot ids aren't the revisions read elsewhere.
        revision: None,
    })
}

/// Reads the library from Spotify, and keeps it: the liked songs, the
/// account's playlists, then its saved albums.
pub async fn library() -> Result<Vec<Collection>, String> {
    let found = read_library().await?;
    with_saved(|saved| saved.library = found.clone());
    store();
    Ok(found)
}

async fn read_library() -> Result<Vec<Collection>, String> {
    let session = spotify_account::session().await?;
    let mut found = vec![Collection { kind: Kind::Liked, id: String::new(), name: "Liked Songs".into(), by: None, songs: None, image: None, revision: None }];
    found.extend(crate::spotify_desktop::playlists(&session).await?);
    // Saved albums only come from the Web API; when it's busy they're left out
    // rather than holding up the rest.
    if let Ok(token) = token().await
        && let Ok(albums) = pages_with(&reqwest::Client::new(), &token, format!("{API}/me/albums?limit=50"), 500, false).await
    {
        found.extend(albums.iter().filter_map(|saved| {
            let album = &saved["album"];
            Some(Collection {
                kind: Kind::Album,
                id: album["id"].as_str()?.to_owned(),
                name: album["name"].as_str()?.to_owned(),
                by: Some(artists(&album["artists"])),
                songs: album["total_tracks"].as_u64().map(|total| total as u32),
                image: image(&album["images"]),
                revision: None,
            })
        }));
    }
    Ok(found)
}

/// What reading a list's songs sends as it goes.
pub enum Update {
    /// The next songs, in order.
    More(Vec<Song>),
    /// All of them are in.
    Done,
    Failed(String),
}

/// Reads a list's songs, sending them as they come: the first hundred as soon
/// as they're in, then the rest. Kept once they're all in.
pub async fn songs(collection: Collection, send: UnboundedSender<Update>) {
    let read = async {
        let session = spotify_account::session().await?;
        let (uris, revision) = match crate::spotify_desktop::uris(&session, &collection).await {
            Ok(found) => found,
            // Spotify's own connection said no; the Web API may still answer.
            Err(why) => {
                let songs = web_songs(&collection).await.map_err(|_| why)?;
                let _ = send.send(Update::More(songs.clone()));
                return Ok((songs, None));
            }
        };
        let mut all = Vec::with_capacity(uris.len());
        // A small first step so the first rows show quickly, then bigger ones.
        let mut rest = uris.as_slice();
        let mut step = crate::spotify_desktop::BATCH;
        while !rest.is_empty() {
            let (now, later) = rest.split_at(step.min(rest.len()));
            let songs = crate::spotify_desktop::details(&session, now).await?;
            all.extend(songs.iter().cloned());
            if send.send(Update::More(songs)).is_err() {
                // Nobody's looking any more.
                return Err(String::new());
            }
            rest = later;
            step = crate::spotify_desktop::BATCH * crate::spotify_desktop::AT_ONCE;
        }
        Ok::<_, String>((all, revision))
    };
    match read.await {
        Ok((songs, revision)) => {
            let revision = revision.or(collection.revision.clone());
            with_saved(|saved| saved.songs.insert(collection.key(), SavedSongs { revision, songs }));
            store();
            let _ = send.send(Update::Done);
        }
        Err(why) if why.is_empty() => {}
        Err(why) => {
            let _ = send.send(Update::Failed(why));
        }
    }
}

async fn web_songs(collection: &Collection) -> Result<Vec<Song>, String> {
    let token = token().await?;
    let http = reqwest::Client::new();
    match collection.kind {
        Kind::Liked => {
            let items = pages(&http, &token, format!("{API}/me/tracks?limit=50"), MOST_SONGS).await?;
            Ok(items.iter().filter_map(|item| read_song(&item["track"], None)).collect())
        }
        Kind::Playlist => {
            let items = pages(&http, &token, format!("{API}/playlists/{}/tracks?limit=100", collection.id), MOST_SONGS).await?;
            Ok(items.iter().filter_map(|item| read_song(item.get("track").filter(|track| !track.is_null()).or(item.get("item"))?, None)).collect())
        }
        Kind::Album => {
            let album = get(&http, &token, &format!("{API}/albums/{}", collection.id)).await?;
            let mut items: Vec<Value> = album.pointer("/tracks/items").and_then(Value::as_array).cloned().unwrap_or_default();
            if let Some(next) = album.pointer("/tracks/next").and_then(Value::as_str) {
                items.extend(pages(&http, &token, next.to_owned(), MOST_SONGS).await?);
            }
            Ok(items.iter().filter_map(|track| read_song(track, Some(&album))).collect())
        }
    }
}

/// Songs and playlists matching `query`.
pub async fn search(query: &str) -> Result<(Vec<Song>, Vec<Collection>), String> {
    let token = token().await?;
    let http = reqwest::Client::new();
    let url = reqwest::Url::parse_with_params(&format!("{API}/search"), &[("q", query), ("type", "track,playlist"), ("limit", "20")]).map_err(|_| "Couldn't search for that.".to_owned())?;
    let found = get(&http, &token, url.as_str()).await?;
    let songs = found.pointer("/tracks/items").and_then(Value::as_array).into_iter().flatten().filter_map(|track| read_song(track, None)).collect();
    let playlists = found.pointer("/playlists/items").and_then(Value::as_array).into_iter().flatten().filter(|playlist| !playlist.is_null()).filter_map(read_playlist).collect();
    Ok((songs, playlists))
}

#[cfg(test)]
mod tests {
    use super::{Kind, read_playlist, read_song};

    #[test]
    fn reads_songs_and_playlists() {
        let track: serde_json::Value = serde_json::from_str(r#"{"type":"track","id":"abc","name":"Nightcall","duration_ms":258000,"artists":[{"name":"Kavinsky"}],"album":{"name":"OutRun","images":[{"url":"big","width":640},{"url":"mid","width":300},{"url":"small","width":64}]}}"#).unwrap();
        let song = read_song(&track, None).unwrap();
        assert_eq!(song.link, "https://open.spotify.com/track/abc");
        assert_eq!(song.name(), "Nightcall · Kavinsky");
        assert_eq!(song.image.as_deref(), Some("mid"));
        assert_eq!(song.album.as_deref(), Some("OutRun"));
        let episode: serde_json::Value = serde_json::from_str(r#"{"type":"episode","id":"x","name":"Talk"}"#).unwrap();
        assert!(read_song(&episode, None).is_none());
        let playlist: serde_json::Value = serde_json::from_str(r#"{"id":"p1","name":"Gym","owner":{"display_name":"Zynvie"},"tracks":{"total":12},"images":[]}"#).unwrap();
        let playlist = read_playlist(&playlist).unwrap();
        assert_eq!((playlist.kind, playlist.songs, playlist.by.as_deref()), (Kind::Playlist, Some(12), Some("Zynvie")));
    }
}
