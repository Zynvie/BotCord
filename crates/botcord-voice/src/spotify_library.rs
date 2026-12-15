//! The connected Spotify account's library, read from Spotify's Web API with
//! a token librespot asks for: playlists, liked songs, saved albums, and
//! search.

use std::time::Duration;

use serde_json::Value;

use crate::spotify_account;

const API: &str = "https://api.spotify.com/v1";
const SCOPES: &str = "user-library-read,playlist-read-private,playlist-read-collaborative";
/// Past this many songs a list stops loading, so a huge one stays quick.
const MOST_SONGS: usize = 2000;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Liked,
    Playlist,
    Album,
}

/// A playlist, album or the liked songs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Collection {
    pub kind: Kind,
    /// Spotify's id; empty for the liked songs.
    pub id: String,
    pub name: String,
    /// Who made it, or the album's artists.
    pub by: Option<String>,
    pub songs: Option<u32>,
    pub image: Option<String>,
}

impl Collection {
    pub fn link(&self) -> Option<String> {
        match self.kind {
            Kind::Liked => None,
            Kind::Playlist => Some(format!("https://open.spotify.com/playlist/{}", self.id)),
            Kind::Album => Some(format!("https://open.spotify.com/album/{}", self.id)),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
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
    let session = spotify_account::session().await?;
    let token = session.token_provider().get_token(SCOPES).await.map_err(|error| format!("Spotify didn't let BotCord read your library: {error}"))?;
    Ok(token.access_token)
}

async fn get(http: &reqwest::Client, token: &str, url: &str) -> Result<Value, String> {
    let response = http.get(url).bearer_auth(token).send().await.map_err(|error| format!("Couldn't reach Spotify: {error}"))?;
    let status = response.status();
    if !status.is_success() {
        return Err(format!("Spotify answered {status}."));
    }
    let body = response.text().await.map_err(|error| format!("Couldn't reach Spotify: {error}"))?;
    serde_json::from_str(&body).map_err(|_| "Couldn't read Spotify's answer.".to_owned())
}

/// Every page of a paged list, from `url` on.
async fn pages(http: &reqwest::Client, token: &str, url: String, most: usize) -> Result<Vec<Value>, String> {
    let mut items = Vec::new();
    let mut next = Some(url);
    while let Some(url) = next.take() {
        let page = get(http, token, &url).await?;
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
    })
}

/// The liked songs, the account's playlists, then its saved albums.
pub async fn library() -> Result<Vec<Collection>, String> {
    let token = token().await?;
    let http = reqwest::Client::new();
    let liked = get(&http, &token, &format!("{API}/me/tracks?limit=1")).await?;
    let mut found = vec![Collection { kind: Kind::Liked, id: String::new(), name: "Liked Songs".into(), by: None, songs: liked["total"].as_u64().map(|total| total as u32), image: None }];
    let playlists = pages(&http, &token, format!("{API}/me/playlists?limit=50"), 500).await?;
    found.extend(playlists.iter().filter_map(read_playlist));
    if let Ok(albums) = pages(&http, &token, format!("{API}/me/albums?limit=50"), 500).await {
        found.extend(albums.iter().filter_map(|saved| {
            let album = &saved["album"];
            Some(Collection {
                kind: Kind::Album,
                id: album["id"].as_str()?.to_owned(),
                name: album["name"].as_str()?.to_owned(),
                by: Some(artists(&album["artists"])),
                songs: album["total_tracks"].as_u64().map(|total| total as u32),
                image: image(&album["images"]),
            })
        }));
    }
    Ok(found)
}

/// The songs of a playlist, album or the liked songs, in order.
pub async fn songs(collection: &Collection) -> Result<Vec<Song>, String> {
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
