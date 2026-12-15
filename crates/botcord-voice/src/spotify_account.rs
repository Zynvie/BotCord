//! A Spotify Premium account, through librespot: logging in with Spotify in
//! the browser, and Spotify's own audio played into the call.
//!
//! The login Spotify hands back is kept in `credentials.json` in the folder
//! given to [`init`], and the token that reads the library in `web.token`,
//! both readable only by this user. Neither is ever logged or shown.

use std::{
    collections::VecDeque,
    io::{self, Read, Seek, SeekFrom},
    path::PathBuf,
    sync::{
        Arc, Condvar, Mutex as StdMutex, OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};

use librespot_core::{Session, SessionConfig, SpotifyId, SpotifyUri, authentication::Credentials, cache::Cache};
use librespot_metadata::{Album, Metadata, Playlist, Track};
use librespot_oauth::{OAuthClient, OAuthClientBuilder};

/// What the login asks for: playing, and reading the library.
const SCOPES: [&str; 4] = ["streaming", "user-library-read", "playlist-read-private", "playlist-read-collaborative"];

/// Where the token that reads the library is kept.
const WEB_TOKEN: &str = "web.token";

/// Asked of logins from before BotCord read libraries.
pub const RECONNECT: &str = "Disconnect and connect Spotify again in Settings → Voice & Audio so BotCord can read your library.";
use librespot_playback::{
    audio_backend::{Sink, SinkResult},
    config::{Bitrate, PlayerConfig},
    convert::Converter,
    decoder::AudioPacket,
    mixer::NoOpVolume,
    player::{Player, PlayerEvent},
};
use symphonia::core::io::MediaSource;
use tokio::sync::Mutex;

use crate::TrackInfo;

/// Spotify's own desktop client, which librespot logs in as, and the
/// address Spotify sends the browser back to.
const CLIENT_ID: &str = "65b708073fc0480ea92a077233ca87bd";
const REDIRECT_PORT: u16 = 8898;
const SAMPLE_RATE: u32 = 44_100;
const CHANNELS: u32 = 2;
/// How much decoded audio waits for the call: two seconds.
const BUFFERED: usize = SAMPLE_RATE as usize * CHANNELS as usize * 2;
/// How many songs' names are read at once for a list.
const AT_ONCE: usize = 16;

pub const NOT_CONNECTED: &str = "Connect your Spotify Premium account in Settings → Voice & Audio to play albums and playlists from Spotify.";

const DONE_PAGE: &str = "<!doctype html><html><head><meta charset=\"utf-8\"><title>BotCord</title></head><body style=\"background:#313338;color:#dbdee1;font-family:sans-serif;display:flex;align-items:center;justify-content:center;height:100vh;margin:0\"><div style=\"text-align:center\"><h2>Spotify is connected</h2><p>You can close this tab and go back to BotCord.</p></div></body></html>";

struct Account {
    dir: PathBuf,
    session: Mutex<Option<Session>>,
    /// The token that reads the library, and when it runs out.
    web: Mutex<Option<(String, Instant)>>,
    /// Whether a login is saved, kept so the UI can ask cheaply.
    saved: AtomicBool,
}

static ACCOUNT: OnceLock<Account> = OnceLock::new();

/// Keeps the Spotify login in `dir`. Call once at startup.
pub fn init(dir: PathBuf) {
    let saved = dir.join("credentials.json").exists();
    let _ = ACCOUNT.set(Account { dir, session: Mutex::new(None), web: Mutex::new(None), saved: AtomicBool::new(saved) });
}

fn account() -> Result<&'static Account, String> {
    ACCOUNT.get().ok_or_else(|| "Spotify isn't set up.".to_owned())
}

/// Whether a Spotify account is connected.
/// What `play` answers when Spotify won't send a song's audio key, which it does
/// for accounts it no longer lets librespot play on (librespot issue #1649).
pub const REFUSED: &str = "Spotify refused to send this song's audio.";

static WAS_REFUSED: AtomicBool = AtomicBool::new(false);

/// Whether Spotify has refused a song since BotCord started, so its songs come from YouTube.
pub fn refused() -> bool {
    WAS_REFUSED.load(Ordering::Relaxed)
}

pub fn connected() -> bool {
    ACCOUNT.get().is_some_and(|account| account.saved.load(Ordering::Relaxed))
}

fn cache(account: &Account) -> Result<Cache, String> {
    let cache = Cache::new(Some(&account.dir), None, None, None).map_err(|error| format!("Couldn't keep the Spotify login: {error}"))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&account.dir, std::fs::Permissions::from_mode(0o700));
    }
    Ok(cache)
}

fn lock_down(account: &Account) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(account.dir.join("credentials.json"), std::fs::Permissions::from_mode(0o600));
    }
    #[cfg(not(unix))]
    let _ = account;
}

fn failed(error: librespot_core::Error) -> String {
    format!("Spotify said no: {error}")
}

/// A login left waiting for the browser holds the port; a request to it
/// lets it go, so connecting again works.
fn release_listener() {
    use std::io::Write;
    if let Ok(mut stream) = std::net::TcpStream::connect_timeout(&([127, 0, 0, 1], REDIRECT_PORT).into(), Duration::from_millis(200)) {
        let _ = stream.write_all(b"GET /login HTTP/1.1\r\n\r\n");
    }
}

/// Logs in with Spotify in the browser, then checks the account is Premium.
/// Answers with the account's username.
pub async fn connect() -> Result<String, String> {
    let account = account()?;
    tokio::task::spawn_blocking(release_listener).await.ok();
    let token = tokio::task::spawn_blocking(|| {
        let client = OAuthClientBuilder::new(CLIENT_ID, &format!("http://127.0.0.1:{REDIRECT_PORT}/login"), SCOPES.to_vec())
            .open_in_browser()
            .with_custom_message(DONE_PAGE)
            .build()
            .map_err(|error| format!("Couldn't start the Spotify login: {error}"))?;
        client.get_access_token().map_err(|error| format!("The Spotify login didn't finish: {error}"))
    })
    .await
    .map_err(|_| "The Spotify login stopped.".to_owned())??;
    let session = Session::new(SessionConfig::default(), Some(cache(account)?));
    let web = (token.access_token.clone(), token.expires_at);
    keep_refresh(account, &token.refresh_token);
    session.connect(Credentials::with_access_token(token.access_token), true).await.map_err(failed)?;
    lock_down(account);
    // The account's kind comes in just after the login.
    let mut kind = None;
    for _ in 0..50 {
        kind = session.get_user_attribute("type");
        if kind.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    if kind.is_some_and(|kind| kind != "premium") {
        session.shutdown();
        forget(account).await;
        return Err("Spotify only lets Premium accounts play songs this way.".into());
    }
    let username = session.username();
    *account.web.lock().await = Some(web);
    account.saved.store(true, Ordering::Relaxed);
    if let Some(old) = account.session.lock().await.replace(session) {
        old.shutdown();
    }
    Ok(username)
}

/// Forgets the Spotify login.
pub async fn disconnect() {
    let Ok(account) = account() else { return };
    if let Some(session) = account.session.lock().await.take() {
        session.shutdown();
    }
    forget(account).await;
    account.saved.store(false, Ordering::Relaxed);
}

async fn forget(account: &Account) {
    crate::spotify_library::forget();
    crate::ready::forget_videos();
    let _ = std::fs::remove_file(account.dir.join("credentials.json"));
    let _ = std::fs::remove_file(account.dir.join(WEB_TOKEN));
    account.web.lock().await.take();
}

/// Saves the token that gets new library tokens, readable only by this user.
fn keep_refresh(account: &Account, refresh: &str) {
    if !refresh.is_empty() {
        write_private(&account.dir.join(WEB_TOKEN), refresh.as_bytes());
    }
}

/// Writes `bytes` to `path` in the Spotify folder, readable only by this user.
pub(crate) fn write_private(path: &std::path::Path, bytes: &[u8]) {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create(true).truncate(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    if let Some(dir) = path.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    if let Ok(mut file) = options.open(path) {
        use std::io::Write;
        let _ = file.write_all(bytes);
    }
}

/// The folder the Spotify login and library are kept in.
pub(crate) fn folder() -> Option<PathBuf> {
    ACCOUNT.get().map(|account| account.dir.clone())
}

/// Connects to Spotify and refreshes the library in the background, so the
/// player opens with it ready. Does nothing without a connected account.
pub async fn warm() {
    if connected() && session().await.is_ok() {
        let _ = crate::spotify_library::library().await;
    }
}

/// A token for Spotify's Web API that reads the library, renewed when it's
/// about to run out.
pub(crate) async fn web_token() -> Result<String, String> {
    let account = account()?;
    let mut slot = account.web.lock().await;
    if let Some((token, until)) = slot.as_ref()
        && *until > Instant::now() + Duration::from_secs(60)
    {
        return Ok(token.clone());
    }
    if !connected() {
        return Err(NOT_CONNECTED.into());
    }
    let refresh = std::fs::read_to_string(account.dir.join(WEB_TOKEN)).map_err(|_| RECONNECT.to_owned())?;
    let client: OAuthClient = OAuthClientBuilder::new(CLIENT_ID, &format!("http://127.0.0.1:{REDIRECT_PORT}/login"), SCOPES.to_vec()).build().map_err(|_| "Couldn't ask Spotify for access.".to_owned())?;
    // The error would carry what was sent, so it isn't passed on.
    let token = client.refresh_token_async(refresh.trim()).await.map_err(|_| RECONNECT.to_owned())?;
    keep_refresh(account, &token.refresh_token);
    *slot = Some((token.access_token.clone(), token.expires_at));
    Ok(token.access_token)
}

/// The logged-in session, logging in again with the saved login if needed.
pub(crate) async fn session() -> Result<Session, String> {
    let account = account()?;
    let mut slot = account.session.lock().await;
    if let Some(session) = &*slot
        && !session.is_invalid()
    {
        return Ok(session.clone());
    }
    let cache = cache(account)?;
    let Some(credentials) = cache.credentials() else {
        account.saved.store(false, Ordering::Relaxed);
        return Err(NOT_CONNECTED.into());
    };
    let session = Session::new(SessionConfig::default(), Some(cache));
    session.connect(credentials, true).await.map_err(failed)?;
    lock_down(account);
    *slot = Some(session.clone());
    Ok(session)
}

/// What a link is for, as librespot names it.
fn uri(url: &str) -> Result<SpotifyUri, String> {
    let (kind, id) = crate::spotify::kind_and_id(url).ok_or("That Spotify link isn't a song, album or playlist.")?;
    let id = SpotifyId::from_base62(&id).map_err(|_| "That Spotify link is broken.".to_owned())?;
    match kind.as_str() {
        "track" => Ok(SpotifyUri::Track { id }),
        "album" => Ok(SpotifyUri::Album { id }),
        "playlist" => Ok(SpotifyUri::Playlist { user: None, id }),
        "episode" => Ok(SpotifyUri::Episode { id }),
        _ => Err("That Spotify link isn't a song, album or playlist.".into()),
    }
}

fn link(uri: &SpotifyUri) -> Option<String> {
    let kind = match uri {
        SpotifyUri::Track { .. } => "track",
        SpotifyUri::Episode { .. } => "episode",
        _ => return None,
    };
    Some(format!("https://open.spotify.com/{kind}/{}", uri.to_id().ok()?))
}

fn info(track: &Track) -> TrackInfo {
    let artists: Vec<&str> = track.artists.iter().map(|artist| artist.name.as_str()).collect();
    TrackInfo {
        title: Some(track.name.clone()),
        artist: (!artists.is_empty()).then(|| artists.join(", ")),
        duration: (track.duration > 0).then(|| Duration::from_millis(track.duration as u64)),
        thumbnail: track.album.covers.iter().max_by_key(|cover| cover.width).map(|cover| format!("https://i.scdn.co/image/{}", cover.id)),
    }
}

/// The songs of an album or playlist: links to them, and their names.
pub async fn list(url: &str) -> Result<Vec<(String, Option<String>)>, String> {
    let url = crate::spotify::follow(url).await?;
    let session = session().await?;
    let uri = uri(&url)?;
    let songs: Vec<SpotifyUri> = match &uri {
        SpotifyUri::Album { .. } => Album::get(&session, &uri).await.map_err(failed)?.tracks().cloned().collect(),
        SpotifyUri::Playlist { .. } => Playlist::get(&session, &uri).await.map_err(failed)?.tracks().cloned().collect(),
        _ => return Err("That Spotify link isn't an album or playlist.".into()),
    };
    let songs: Vec<SpotifyUri> = songs.into_iter().filter(|song| link(song).is_some()).collect();
    if songs.is_empty() {
        return Err("Couldn't find any songs there on Spotify.".into());
    }
    let mut named = Vec::with_capacity(songs.len());
    for chunk in songs.chunks(AT_ONCE) {
        let mut names = tokio::task::JoinSet::new();
        for (at, song) in chunk.iter().enumerate() {
            let (session, song) = (session.clone(), song.clone());
            names.spawn(async move { (at, Track::get(&session, &song).await.ok().map(|track| info(&track))) });
        }
        let mut found = vec![None; chunk.len()];
        while let Some(Ok((at, info))) = names.join_next().await {
            found[at] = info.map(|info| match info.artist {
                Some(artist) => format!("{} · {artist}", info.title.unwrap_or_default()),
                None => info.title.unwrap_or_default(),
            });
        }
        named.extend(chunk.iter().zip(found).filter_map(|(song, name)| Some((link(song)?, name))));
    }
    Ok(named)
}

/// Decoded audio on its way from librespot to the call.
#[derive(Default)]
struct Pcm {
    samples: StdMutex<VecDeque<f32>>,
    changed: Condvar,
    /// The song played to its end, so reading ends once it's all out.
    ended: AtomicBool,
    /// Nobody will read any more.
    closed: AtomicBool,
}

impl Pcm {
    fn finish(&self) {
        self.ended.store(true, Ordering::Relaxed);
        self.changed.notify_all();
    }
}

/// librespot's output: waits while the call has enough to play.
struct PcmSink(Arc<Pcm>);

impl Sink for PcmSink {
    fn write(&mut self, packet: AudioPacket, _: &mut Converter) -> SinkResult<()> {
        let AudioPacket::Samples(samples) = packet else { return Ok(()) };
        let mut buffer = self.0.samples.lock().unwrap();
        while buffer.len() >= BUFFERED && !self.0.closed.load(Ordering::Relaxed) {
            buffer = self.0.changed.wait_timeout(buffer, Duration::from_millis(100)).unwrap().0;
        }
        if !self.0.closed.load(Ordering::Relaxed) {
            buffer.extend(samples.iter().map(|sample| *sample as f32));
            self.0.changed.notify_all();
        }
        Ok(())
    }
}

/// The song as 32-bit float samples, for songbird's raw input.
pub struct SpotifyReader(Arc<Pcm>);

impl Read for SpotifyReader {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        let wanted = out.len() / 4;
        if wanted == 0 {
            return Ok(0);
        }
        let mut buffer = self.0.samples.lock().unwrap();
        while buffer.is_empty() {
            if self.0.ended.load(Ordering::Relaxed) || self.0.closed.load(Ordering::Relaxed) {
                return Ok(0);
            }
            buffer = self.0.changed.wait_timeout(buffer, Duration::from_millis(50)).unwrap().0;
        }
        let count = wanted.min(buffer.len());
        for (chunk, sample) in out.as_chunks_mut::<4>().0.iter_mut().zip(buffer.drain(..count)) {
            chunk.copy_from_slice(&sample.to_le_bytes());
        }
        self.0.changed.notify_all();
        Ok(count * 4)
    }
}

impl Seek for SpotifyReader {
    fn seek(&mut self, _: SeekFrom) -> io::Result<u64> {
        Err(io::Error::new(io::ErrorKind::Unsupported, "seeking goes through Spotify"))
    }
}

impl MediaSource for SpotifyReader {
    fn is_seekable(&self) -> bool {
        false
    }

    fn byte_len(&self) -> Option<u64> {
        None
    }
}

/// A Spotify song playing. Dropping it stops it.
pub struct SpotifyPlay {
    player: Option<Arc<Player>>,
    pcm: Arc<Pcm>,
}

impl SpotifyPlay {
    pub fn reader(&self) -> SpotifyReader {
        SpotifyReader(self.pcm.clone())
    }

    pub const SAMPLE_RATE: u32 = SAMPLE_RATE;
    pub const CHANNELS: u32 = CHANNELS;

    pub fn pause(&self) {
        if let Some(player) = &self.player {
            player.pause();
        }
    }

    pub fn resume(&self) {
        if let Some(player) = &self.player {
            player.play();
        }
    }

    pub fn seek(&self, to: Duration) {
        self.pcm.samples.lock().unwrap().clear();
        self.pcm.changed.notify_all();
        if let Some(player) = &self.player {
            player.seek(to.as_millis().min(u32::MAX as u128) as u32);
        }
    }
}

impl Drop for SpotifyPlay {
    fn drop(&mut self) {
        self.pcm.closed.store(true, Ordering::Relaxed);
        self.pcm.changed.notify_all();
        // Dropping the player waits for its thread, so not here.
        if let Some(player) = self.player.take() {
            std::thread::spawn(move || {
                player.stop();
                drop(player);
            });
        }
    }
}

/// Starts playing the song a Spotify link is for, once it's loaded.
pub async fn play(url: &str) -> Result<(SpotifyPlay, TrackInfo), String> {
    let url = crate::spotify::follow(url).await?;
    let uri = uri(&url)?;
    if !matches!(uri, SpotifyUri::Track { .. }) {
        return Err("That Spotify link isn't a song.".into());
    }
    let session = session().await?;
    let track = Track::get(&session, &uri).await.map_err(failed)?;
    let pcm = Arc::new(Pcm::default());
    let config = PlayerConfig { bitrate: Bitrate::Bitrate320, normalisation: true, ditherer: None, ..PlayerConfig::default() };
    let sink = PcmSink(pcm.clone());
    let player = Player::new(config, session, Box::new(NoOpVolume), move || Box::new(sink));
    let mut events = player.get_player_event_channel();
    player.load(uri, true, 0);
    let play = SpotifyPlay { player: Some(player), pcm: pcm.clone() };
    let started = tokio::time::timeout(Duration::from_secs(30), async {
        while let Some(event) = events.recv().await {
            match event {
                PlayerEvent::Playing { .. } => return Ok(()),
                PlayerEvent::Unavailable { .. } => {
                    WAS_REFUSED.store(true, Ordering::Relaxed);
                    return Err(REFUSED.to_owned());
                }
                PlayerEvent::EndOfTrack { .. } => return Err("Spotify stopped before the song started.".to_owned()),
                _ => {}
            }
        }
        Err("Spotify stopped before the song started.".to_owned())
    });
    started.await.map_err(|_| "Spotify took too long to start the song.".to_owned())??;
    tokio::spawn(async move {
        while let Some(event) = events.recv().await {
            if let PlayerEvent::EndOfTrack { .. } | PlayerEvent::Stopped { .. } | PlayerEvent::Unavailable { .. } = event {
                pcm.finish();
                break;
            }
        }
        pcm.finish();
    });
    Ok((play, info(&track)))
}

#[cfg(test)]
mod tests {
    use super::{link, uri};

    #[test]
    fn reads_links() {
        let song = uri("https://open.spotify.com/intl-tr/track/4cOdK2wGLETKBW3PvgPWqT?si=x").unwrap();
        assert_eq!(link(&song).as_deref(), Some("https://open.spotify.com/track/4cOdK2wGLETKBW3PvgPWqT"));
        assert!(link(&uri("https://open.spotify.com/album/6eUW0wxWtzkFdaEFsTJto6").unwrap()).is_none());
        assert!(uri("https://open.spotify.com/artist/abc").is_err());
    }
}
