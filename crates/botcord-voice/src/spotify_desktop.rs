//! The Spotify library read over Spotify's own connection, the way the
//! desktop app reads it. Spotify's Web API counts requests for every app
//! that logs in like BotCord together, so it's often too busy; this isn't.

use std::{collections::HashMap, time::Duration};

use librespot_core::{Session, SpotifyUri};
use librespot_metadata::{Album, Metadata, Playlist, Track};
use librespot_protocol::{
    extended_metadata::{BatchedEntityRequest, EntityRequest, ExtensionQuery},
    extension_kind::ExtensionKind,
    metadata::Track as TrackMessage,
    playlist4_external::{MetaItem, SelectedListContent},
};
use protobuf::{EnumOrUnknown, Message};
use serde_json::Value;

use crate::spotify_library::{Collection, Kind, Song};

/// Songs asked about in one request, as the desktop app does.
pub(crate) const BATCH: usize = 100;
/// Playlists or batches asked for at the same time.
pub(crate) const AT_ONCE: usize = 6;
/// Past this many songs a list stops loading, so a huge one stays quick.
const MOST_SONGS: usize = 2000;

fn failed(error: librespot_core::Error) -> String {
    format!("Spotify said no: {error}")
}

/// Your playlists, in the order of Spotify's sidebar, folders left out. The
/// list carries each playlist's name, cover and length, so this is one request.
pub(crate) async fn playlists(session: &Session) -> Result<Vec<Collection>, String> {
    let me = session.username();
    let bytes = session.spclient().get_rootlist(0, Some(500)).await.map_err(failed)?;
    let list = SelectedListContent::parse_from_bytes(&bytes).map_err(|_| "Couldn't read your playlists.".to_owned())?;
    let contents = &list.contents;
    let mut found = Vec::new();
    let mut missing = Vec::new();
    for (at, item) in contents.items.iter().enumerate() {
        let Some(uri) = item.uri.as_deref().filter(|uri| uri.starts_with("spotify:playlist:")) else { continue };
        let Some(id) = uri.strip_prefix("spotify:playlist:") else { continue };
        // The details for each item stand at the same place in `meta_items`.
        match contents.meta_items.get(at).and_then(|meta| from_meta(id, meta, &me)) {
            Some(playlist) => found.push(Some(playlist)),
            None => {
                missing.push((found.len(), uri.to_owned()));
                found.push(None);
            }
        }
    }
    // Any the list left bare are asked for one by one.
    for chunk in missing.chunks(AT_ONCE) {
        let mut reads = tokio::task::JoinSet::new();
        for (at, uri) in chunk {
            let (session, uri, me, at) = (session.clone(), uri.clone(), me.clone(), *at);
            reads.spawn(async move {
                let uri = SpotifyUri::from_uri(&uri).ok()?;
                Some((at, collection(&Playlist::get(&session, &uri).await.ok()?, &me)?))
            });
        }
        while let Some(read) = reads.join_next().await {
            if let Ok(Some((at, playlist))) = read {
                found[at] = Some(playlist);
            }
        }
    }
    Ok(found.into_iter().flatten().collect())
}

fn from_meta(id: &str, meta: &MetaItem, me: &str) -> Option<Collection> {
    let attributes = meta.attributes.as_ref()?;
    let name = attributes.name.clone().filter(|name| !name.is_empty())?;
    let image = attributes
        .picture_size
        .iter()
        .find(|size| size.target_name() == "default")
        .or(attributes.picture_size.first())
        .map(|size| size.url().to_owned())
        .or_else(|| attributes.picture.as_deref().filter(|picture| !picture.is_empty()).map(|picture| format!("https://i.scdn.co/image/{}", hex(picture))));
    Some(Collection {
        kind: Kind::Playlist,
        id: id.to_owned(),
        name,
        by: meta.owner_username.as_deref().and_then(|user| owner(user, me)),
        songs: meta.length.map(|length| length.max(0) as u32),
        image,
        revision: meta.revision.as_deref().map(hex),
    })
}

/// `me`: your username, whose own playlists show their length instead.
fn collection(playlist: &Playlist, me: &str) -> Option<Collection> {
    let SpotifyUri::Playlist { user, .. } = &playlist.id else { return None };
    let attributes = &playlist.attributes;
    // Uploaded covers come as sizes with links; others only as a picture id.
    let image = attributes
        .picture_sizes
        .iter()
        .find(|size| size.target_name == "default")
        .or(attributes.picture_sizes.first())
        .map(|size| size.url.clone())
        .or_else(|| (!attributes.picture.is_empty()).then(|| format!("https://i.scdn.co/image/{}", hex(&attributes.picture))));
    Some(Collection {
        kind: Kind::Playlist,
        id: playlist.id.to_id().ok()?,
        name: playlist.name().to_owned(),
        by: user.as_deref().and_then(|user| owner(user, me)),
        songs: Some(playlist.length.max(0) as u32),
        image,
        revision: (!playlist.revision.is_empty()).then(|| hex(&playlist.revision)),
    })
}

/// Who made a playlist, as shown. Only usernames come over this connection.
fn owner(user: &str, me: &str) -> Option<String> {
    match user {
        "" => None,
        user if user == me => None,
        "spotify" => Some("Spotify".into()),
        user => Some(user.to_owned()),
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// The songs of a playlist, album or the liked songs, in order, and the
/// list's revision when it has one.
pub(crate) async fn uris(session: &Session, collection: &Collection) -> Result<(Vec<SpotifyUri>, Option<String>), String> {
    let (uris, revision): (Vec<SpotifyUri>, Option<String>) = match collection.kind {
        Kind::Liked => (liked(session).await?, None),
        Kind::Playlist => {
            let uri = SpotifyUri::from_uri(&format!("spotify:playlist:{}", collection.id)).map_err(failed)?;
            let playlist = Playlist::get(session, &uri).await.map_err(failed)?;
            (playlist.tracks().cloned().collect(), (!playlist.revision.is_empty()).then(|| hex(&playlist.revision)))
        }
        Kind::Album => {
            let uri = SpotifyUri::from_uri(&format!("spotify:album:{}", collection.id)).map_err(failed)?;
            (Album::get(session, &uri).await.map_err(failed)?.tracks().cloned().collect(), None)
        }
    };
    Ok((uris.into_iter().filter(|uri| matches!(uri, SpotifyUri::Track { .. })).take(MOST_SONGS).collect(), revision))
}

/// The liked songs, newest first, as Spotify lists them to play.
async fn liked(session: &Session) -> Result<Vec<SpotifyUri>, String> {
    let context = session.spclient().get_context(&format!("spotify:user:{}:collection", session.username())).await.map_err(failed)?;
    let mut uris = Vec::new();
    let mut next = Vec::new();
    for page in &context.pages {
        uris.extend(page.tracks.iter().filter_map(|track| track.uri.as_deref()).map(str::to_owned));
        // A page with no songs yet is fetched from its own link.
        if page.tracks.is_empty() {
            next.extend(page.page_url.clone());
        }
        next.extend(page.next_page_url.clone());
    }
    while let Some(url) = next.pop() {
        if uris.len() >= MOST_SONGS {
            break;
        }
        let bytes = session.spclient().get_next_page(&url).await.map_err(failed)?;
        let page: Value = serde_json::from_slice(&bytes).map_err(|_| "Couldn't read your liked songs.".to_owned())?;
        uris.extend(page["tracks"].as_array().into_iter().flatten().filter_map(|track| track["uri"].as_str()).map(str::to_owned));
        next.extend(page["next_page_url"].as_str().map(str::to_owned));
    }
    Ok(uris.iter().filter_map(|uri| SpotifyUri::from_uri(uri).ok()).collect())
}

/// Names, artists, lengths and covers of `uris`, a hundred to a request.
pub(crate) async fn details(session: &Session, uris: &[SpotifyUri]) -> Result<Vec<Song>, String> {
    let mut known: HashMap<String, Song> = HashMap::new();
    let batches: Vec<Vec<SpotifyUri>> = uris.chunks(BATCH).map(<[SpotifyUri]>::to_vec).collect();
    for group in batches.chunks(AT_ONCE) {
        let mut reads = tokio::task::JoinSet::new();
        for batch in group {
            let (session, batch) = (session.clone(), batch.clone());
            reads.spawn(async move { batch_details(&session, &batch).await });
        }
        while let Some(read) = reads.join_next().await {
            known.extend(read.map_err(|_| "Couldn't read those songs.".to_owned())??);
        }
    }
    Ok(uris.iter().filter_map(|uri| known.remove(&uri.to_uri().ok()?)).collect())
}

async fn batch_details(session: &Session, uris: &[SpotifyUri]) -> Result<Vec<(String, Song)>, String> {
    let request = BatchedEntityRequest {
        entity_request: uris
            .iter()
            .filter_map(|uri| uri.to_uri().ok())
            .map(|entity_uri| EntityRequest { entity_uri, query: vec![ExtensionQuery { extension_kind: EnumOrUnknown::new(ExtensionKind::TRACK_V4), ..Default::default() }], ..Default::default() })
            .collect(),
        ..Default::default()
    };
    let response = session.spclient().get_extended_metadata(request).await.map_err(failed)?;
    Ok(response
        .extended_metadata
        .iter()
        .flat_map(|array| array.extension_data.iter())
        .filter_map(|data| {
            let uri = SpotifyUri::from_uri(&data.entity_uri).ok()?;
            let message = TrackMessage::parse_from_bytes(&data.extension_data.as_ref()?.value).ok()?;
            let track = Track::parse(&message, &uri).ok()?;
            Some((data.entity_uri.clone(), song(&track)?))
        })
        .collect())
}

fn song(track: &Track) -> Option<Song> {
    let artists: Vec<&str> = track.artists.iter().map(|artist| artist.name.as_str()).collect();
    // A mid-sized cover is plenty.
    let covers = &track.album.covers;
    let cover = covers.iter().filter(|cover| cover.width >= 120).min_by_key(|cover| cover.width).or(covers.iter().max_by_key(|cover| cover.width));
    Some(Song {
        link: format!("https://open.spotify.com/track/{}", track.id.to_id().ok()?),
        title: track.name.clone(),
        artist: artists.join(", "),
        album: (!track.album.name.is_empty()).then(|| track.album.name.clone()),
        duration: (track.duration > 0).then(|| Duration::from_millis(track.duration as u64)),
        image: cover.map(|cover| format!("https://i.scdn.co/image/{}", cover.id)),
    })
}

#[cfg(test)]
mod tests {
    use super::{hex, owner};

    #[test]
    fn writes_picture_ids() {
        assert_eq!(hex(&[0xab, 0x01, 0xff]), "ab01ff");
    }

    #[test]
    fn names_owners() {
        assert_eq!(owner("zynvie", "zynvie"), None);
        assert_eq!(owner("spotify", "zynvie").as_deref(), Some("Spotify"));
        assert_eq!(owner("someone", "zynvie").as_deref(), Some("someone"));
    }
}
