//! Gets links ready to play: asks yt-dlp once what a link is and where its
//! audio is, and for Spotify songs finds the YouTube video first. The next
//! song in the queue is got ready while one plays, so it starts at once, and
//! which video each Spotify song turned out to be is kept, so it's never
//! searched for again.

use std::{
    collections::HashMap,
    sync::{Arc, LazyLock, Mutex},
    time::{Duration, Instant},
};

use songbird::input::{metadata::YoutubeDlOutput, YoutubeDl};
use tokio::sync::OnceCell;

use crate::{spotify, spotify_account, spotify_library, TrackInfo};

/// YouTube's audio addresses last a few hours; a ready link is used within this.
const FRESH: Duration = Duration::from_secs(60 * 60);
/// Which YouTube video each Spotify song plays from, in the Spotify folder.
pub(crate) const VIDEOS: &str = "youtube.json";

/// What a link plays and what it's called.
pub(crate) struct Ready {
    /// The page yt-dlp read, for reading it again.
    pub page: String,
    pub output: YoutubeDlOutput,
    pub info: TrackInfo,
    at: Instant,
}

type Slot = Arc<OnceCell<Result<Arc<Ready>, String>>>;

static READY: LazyLock<Mutex<HashMap<String, Slot>>> = LazyLock::new(Default::default);
/// Spotify song link → YouTube video link; read from disk the first time.
static VIDEOS_FOUND: LazyLock<Mutex<Option<HashMap<String, String>>>> = LazyLock::new(Default::default);

/// Gets `link` ready, or waits for it to be if that's already underway.
/// Failures aren't kept, so asking again tries again.
pub(crate) async fn get(http: &reqwest::Client, link: &str) -> Result<Arc<Ready>, String> {
    let slot = {
        let mut ready = READY.lock().unwrap();
        ready.retain(|_, slot| slot.get().is_none_or(|got| got.as_ref().is_ok_and(|got| got.at.elapsed() < FRESH)));
        ready.entry(link.to_owned()).or_default().clone()
    };
    let got = slot.get_or_init(|| async { read(http, link).await.map(Arc::new) }).await.clone();
    if got.is_err() {
        let mut ready = READY.lock().unwrap();
        if ready.get(link).is_some_and(|kept| Arc::ptr_eq(kept, &slot)) {
            ready.remove(link);
        }
    }
    got
}

async fn read(http: &reqwest::Client, link: &str) -> Result<Ready, String> {
    let (page, song) = if spotify::is_spotify(link) {
        let song = match spotify_library::known(link) {
            Some(song) => song,
            None => spotify::look_up(http, link).await?,
        };
        let video = match found(link) {
            Some(video) => video,
            None => {
                let video = spotify::find_on_youtube(&song).await?;
                keep(link, &video);
                video
            }
        };
        (video, Some(song))
    } else {
        (link.to_owned(), None)
    };
    let mut results = YoutubeDl::new(http.clone(), page.clone()).query(1).await.map_err(|error| {
        let error = error.to_string();
        if error.contains("No such file") || error.contains("could not find executable") { "yt-dlp isn't installed, so links can't play.".to_owned() } else { format!("Couldn't play that link: {error}") }
    })?;
    if results.is_empty() {
        return Err("Couldn't play that link: nothing found there.".into());
    }
    let output = results.swap_remove(0);
    let info = match song {
        // Spotify's names, with the length of what really plays.
        Some(song) => TrackInfo { duration: output.duration.map(Duration::from_secs_f64).or(song.info.duration), ..song.info },
        None => TrackInfo {
            title: output.title.clone().or(output.track.clone()),
            artist: output.artist.clone().or(output.channel.clone()),
            duration: output.duration.map(Duration::from_secs_f64),
            thumbnail: output.thumbnail.clone(),
        },
    };
    Ok(Ready { page, output, info, at: Instant::now() })
}

fn with_videos<T>(f: impl FnOnce(&mut HashMap<String, String>) -> T) -> T {
    let mut videos = VIDEOS_FOUND.lock().unwrap();
    let videos = videos.get_or_insert_with(|| {
        spotify_account::folder().and_then(|dir| std::fs::read(dir.join(VIDEOS)).ok()).and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    });
    f(videos)
}

/// The video a Spotify song played from before. Kept by the song's id, so
/// links to it with `?si=` or a country in them match too.
fn found(link: &str) -> Option<String> {
    let (_, id) = spotify::kind_and_id(link)?;
    with_videos(|videos| videos.get(&id).cloned())
}

fn keep(link: &str, video: &str) {
    let Some((_, id)) = spotify::kind_and_id(link) else { return };
    let bytes = with_videos(|videos| {
        videos.insert(id, video.to_owned());
        serde_json::to_vec(videos).unwrap_or_default()
    });
    if let Some(dir) = spotify_account::folder() {
        spotify_account::write_private(&dir.join(VIDEOS), &bytes);
    }
}

/// Forgets every video found, with the Spotify login.
pub(crate) fn forget_videos() {
    VIDEOS_FOUND.lock().unwrap().replace(HashMap::new());
    if let Some(dir) = spotify_account::folder() {
        let _ = std::fs::remove_file(dir.join(VIDEOS));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs yt-dlp and a link to play: `BOTCORD_TEST_LINK=… cargo test -- --ignored`.
    #[tokio::test]
    #[ignore]
    async fn reads_a_link_once() {
        let link = std::env::var("BOTCORD_TEST_LINK").expect("BOTCORD_TEST_LINK");
        let http = reqwest::Client::new();
        let started = Instant::now();
        let ready = get(&http, &link).await.unwrap();
        let first = started.elapsed();
        let started = Instant::now();
        let again = get(&http, &link).await.unwrap();
        assert!(Arc::ptr_eq(&ready, &again));
        assert!(started.elapsed() < Duration::from_millis(50));
        let stream = YoutubeDl::new(http.clone(), ready.page.clone()).get_stream(&ready.output).await;
        assert!(stream.is_ok());
        println!("first {first:?}, then {:?}, {:?}", started.elapsed(), ready.info);
    }
}
