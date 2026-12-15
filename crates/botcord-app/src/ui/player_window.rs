//! The audio player in a window of its own, popped out of the small player:
//! the Spotify library on the left, a playlist or search in the middle, the
//! queue on the right, and what's playing along the bottom. Everything
//! plays into the call.

use std::time::{Duration, Instant};

use botcord_core::APP_ID;
use botcord_voice::{
    Source,
    spotify_library::{self, Collection, Kind, Song, Update},
};
use gpui_kit::assets::IconName;
use gpui_kit::component::input::{Input, InputEvent, InputState};
use gpui_kit::component::{ActiveTheme as _, Icon, TitleBar, window_border, window_corner_radii};
use gpui_kit::prelude::FluentBuilder as _;
use gpui_kit::*;
use crate::zoom::px;

use super::{slider::Slider, tooltip::{Tooltip, TooltipExt as _}};
use crate::{
    session,
    theme::ActiveColors,
    voice::{AppVoice, VoiceModel},
};

const SPOTIFY_GREEN: u32 = 0x1db954;
const ROW: f32 = 52.;

/// Shown once Spotify has refused a song and its songs come from YouTube instead.
pub const REFUSED_WARNING: &str = "Spotify won't send songs to BotCord for this account, so Spotify songs are found on YouTube and might be the wrong one. Spotify is blocking librespot for newer accounts and there's no fix yet.";

struct Host(Option<WindowHandle<PlayerWindow>>);

impl Global for Host {}

/// Whether the window is open.
pub fn is_open(cx: &App) -> bool {
    cx.try_global::<Host>().and_then(|host| host.0).is_some_and(|handle| cx.windows().iter().any(|open| open.window_id() == handle.window_id()))
}

/// Opens the window, or brings it to the front.
pub fn open(cx: &mut App) {
    if is_open(cx) {
        if let Some(handle) = cx.try_global::<Host>().and_then(|host| host.0) {
            handle.update(cx, |_, window, _| window.activate_window()).ok();
        }
        return;
    }
    let bounds = Bounds::centered(None, size(px(1180.), px(740.)), cx);
    let options = WindowOptions {
        window_bounds: Some(WindowBounds::Windowed(bounds)),
        window_min_size: Some(size(px(860.), px(520.))),
        window_decorations: Some(WindowDecorations::Client),
        app_id: Some(APP_ID.into()),
        ..TitleBar::window_options()
    };
    let opening = cx.open_window(options, |window, cx| {
        window.set_window_title("BotCord Player");
        cx.new(|cx| PlayerWindow::new(window, cx))
    });
    cx.spawn(async move |cx| match opening.await {
        Ok(handle) => cx.update(|cx| cx.set_global(Host(Some(handle)))),
        Err(error) => tracing::warn!(%error, "could not open the player window"),
    })
    .detach();
}

/// Closes the window, as when the call ends.
pub fn close(cx: &mut App) {
    if let Some(handle) = cx.try_global::<Host>().and_then(|host| host.0) {
        handle.update(cx, |_, window, _| window.remove_window()).ok();
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Spotify,
    Links,
}

enum Load<T> {
    Idle,
    Loading,
    Ready(T),
    Failed(SharedString),
}

impl<T> Load<T> {
    fn ready(&self) -> Option<&T> {
        match self {
            Self::Ready(value) => Some(value),
            _ => None,
        }
    }
}

/// What the middle shows.
enum Shown {
    Nothing,
    Collection(Collection, Load<Vec<Song>>),
    Search(SharedString, Load<(Vec<Song>, Vec<Collection>)>),
    YouTube(SharedString, Load<Vec<Song>>),
}

pub struct PlayerWindow {
    tab: Tab,
    search: Entity<InputState>,
    youtube: Entity<InputState>,
    link: Entity<InputState>,
    library: Load<Vec<Collection>>,
    shown: Shown,
    /// Whether Spotify was connected last we looked, to load the library
    /// once it is.
    connected: bool,
    scrub: Option<f32>,
    /// The shown list's songs are still coming in.
    more_songs: bool,
    songs_scroll: UniformListScrollHandle,
    _subscriptions: Vec<Subscription>,
}

impl PlayerWindow {
    fn new(window: &mut Window, cx: &mut Context<Self>) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search Spotify"));
        let youtube = cx.new(|cx| InputState::new(window, cx).placeholder("Search YouTube"));
        let link = cx.new(|cx| InputState::new(window, cx).placeholder("Paste a link: YouTube, SoundCloud, a playlist…"));
        let mut subscriptions = vec![
            cx.subscribe_in(&search, window, |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { .. } => this.search(cx),
                InputEvent::Change if this.search.read(cx).value().trim().is_empty() && matches!(this.shown, Shown::Search(..)) => {
                    this.shown = Shown::Nothing;
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(&youtube, window, |this, _, event: &InputEvent, _, cx| match event {
                InputEvent::PressEnter { .. } => this.search_youtube(cx),
                InputEvent::Change if this.youtube.read(cx).value().trim().is_empty() && matches!(this.shown, Shown::YouTube(..)) => {
                    this.shown = Shown::Nothing;
                    cx.notify();
                }
                _ => {}
            }),
            cx.subscribe_in(&link, window, |this, _, event: &InputEvent, window, cx| match event {
                InputEvent::PressEnter { .. } => this.add_link(window, cx),
                InputEvent::Change => cx.notify(),
                _ => {}
            }),
        ];
        if let Some(voice) = cx.try_global::<AppVoice>().map(|voice| voice.0.clone()) {
            subscriptions.push(cx.observe(&voice, |this, _, cx| {
                this.check_connected(cx);
                cx.notify();
            }));
        }
        // Back to the small player once this closes.
        subscriptions.push(cx.on_release(|_, cx| {
            cx.set_global(Host(None));
            super::voice_player::show(cx);
        }));
        let mut this = Self {
            tab: Tab::Spotify,
            search,
            youtube,
            link,
            library: Load::Idle,
            shown: Shown::Nothing,
            connected: false,
            scrub: None,
            more_songs: false,
            songs_scroll: UniformListScrollHandle::new(),
            _subscriptions: subscriptions,
        };
        this.check_connected(cx);
        this
    }

    fn voice(cx: &App) -> Option<Entity<VoiceModel>> {
        cx.try_global::<AppVoice>().map(|voice| voice.0.clone())
    }

    fn check_connected(&mut self, cx: &mut Context<Self>) {
        let connected = botcord_voice::spotify_account::connected();
        if connected == self.connected {
            return;
        }
        self.connected = connected;
        if connected {
            self.load_library(cx);
        } else {
            self.library = Load::Idle;
            self.shown = Shown::Nothing;
        }
    }

    fn load_library(&mut self, cx: &mut Context<Self>) {
        // The library as last read shows at once while it's read again.
        if !matches!(self.library, Load::Ready(_)) {
            self.library = spotify_library::saved_library().map_or(Load::Loading, Load::Ready);
        }
        let task = botcord_core::session::runtime().spawn(spotify_library::library());
        cx.spawn(async move |this, cx| {
            let found = task.await.unwrap_or_else(|_| Err("Couldn't read your library.".into()));
            let _ = this.update(cx, |this, cx| {
                match found {
                    Ok(found) => this.library = Load::Ready(found),
                    // What's shown stays when reading it again fails.
                    Err(_) if matches!(this.library, Load::Ready(_)) => {}
                    Err(why) => this.library = Load::Failed(why.into()),
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn open_collection(&mut self, collection: Collection, cx: &mut Context<Self>) {
        if matches!(&self.shown, Shown::Collection(shown, _) if shown.same(&collection)) {
            return;
        }
        self.songs_scroll.scroll_to_item(0, ScrollStrategy::Top);
        let saved = spotify_library::saved_songs(&collection);
        // Songs read before, from an unchanged playlist: nothing to ask.
        if let Some((songs, true)) = saved {
            self.shown = Shown::Collection(collection, Load::Ready(songs));
            self.more_songs = false;
            cx.notify();
            return;
        }
        // Without an earlier copy songs show as they come; with one, it shows
        // until the new list is all in.
        let streaming = saved.is_none();
        self.shown = Shown::Collection(collection.clone(), saved.map_or(Load::Loading, |(songs, _)| Load::Ready(songs)));
        self.more_songs = streaming;
        let (send, mut updates) = tokio::sync::mpsc::unbounded_channel();
        botcord_core::session::runtime().spawn(spotify_library::songs(collection.clone(), send));
        cx.spawn(async move |this, cx| {
            let mut fresh = Vec::new();
            while let Some(update) = updates.recv().await {
                let finished = !matches!(update, Update::More(_));
                let gone = this
                    .update(cx, |this, cx| {
                        let Shown::Collection(shown, load) = &mut this.shown else { return true };
                        if !shown.same(&collection) {
                            return true;
                        }
                        match update {
                            Update::More(songs) if streaming => match load {
                                Load::Ready(shown) => shown.extend(songs),
                                _ => *load = Load::Ready(songs),
                            },
                            Update::More(songs) => fresh.extend(songs),
                            Update::Done => {
                                if !streaming {
                                    *load = Load::Ready(std::mem::take(&mut fresh));
                                }
                                this.more_songs = false;
                            }
                            Update::Failed(why) => {
                                // Songs already shown stay.
                                if !matches!(load, Load::Ready(_)) {
                                    *load = Load::Failed(why.into());
                                }
                                this.more_songs = false;
                            }
                        }
                        cx.notify();
                        false
                    })
                    .unwrap_or(true);
                if gone || finished {
                    break;
                }
            }
        })
        .detach();
        cx.notify();
    }

    fn search(&mut self, cx: &mut Context<Self>) {
        let query = self.search.read(cx).value().trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.shown = Shown::Search(query.clone().into(), Load::Loading);
        let task = botcord_core::session::runtime().spawn({
            let query = query.clone();
            async move { spotify_library::search(&query).await }
        });
        cx.spawn(async move |this, cx| {
            let found = task.await.unwrap_or_else(|_| Err("Couldn't search Spotify.".into()));
            let _ = this.update(cx, |this, cx| {
                let Shown::Search(shown, load) = &mut this.shown else { return };
                if **shown == *query {
                    *load = match found {
                        Ok(found) => Load::Ready(found),
                        Err(why) => Load::Failed(why.into()),
                    };
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn search_youtube(&mut self, cx: &mut Context<Self>) {
        let query = self.youtube.read(cx).value().trim().to_owned();
        if query.is_empty() {
            return;
        }
        self.shown = Shown::YouTube(query.clone().into(), Load::Loading);
        self.songs_scroll.scroll_to_item(0, ScrollStrategy::Top);
        let task = botcord_core::session::runtime().spawn({
            let query = query.clone();
            async move { botcord_voice::youtube::search(&query).await }
        });
        cx.spawn(async move |this, cx| {
            let found = task.await.unwrap_or_else(|_| Err("Couldn't search YouTube.".into()));
            let _ = this.update(cx, |this, cx| {
                let Shown::YouTube(shown, load) = &mut this.shown else { return };
                // A newer search replaced this one.
                if **shown == *query {
                    *load = match found {
                        Ok(found) => Load::Ready(found),
                        Err(why) => Load::Failed(why.into()),
                    };
                }
                cx.notify();
            });
        })
        .detach();
        cx.notify();
    }

    fn add_link(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let url = self.link.read(cx).value().trim().to_owned();
        if url.is_empty() {
            return;
        }
        let Some(voice) = Self::voice(cx) else { return };
        voice.update(cx, |voice, cx| voice.add(Source::Link(url), cx));
        self.link.update(cx, |link, cx| link.set_value("", window, cx));
    }

    fn pick_files(&mut self, cx: &mut Context<Self>) {
        let picked = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Play".into()) });
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(paths))) = picked.await else { return };
            cx.update(|cx| {
                if let Some(voice) = Self::voice(cx) {
                    voice.update(cx, |voice, cx| voice.add_files(paths, cx));
                }
            });
        })
        .detach();
    }
}

fn entries(songs: &[Song]) -> Vec<(Source, Option<String>)> {
    songs.iter().map(|song| (Source::Link(song.link.clone()), Some(song.name()))).collect()
}

/// Plays `songs` from `from` on, in place of what's lined up.
fn play_from(songs: &[Song], from: usize, cx: &mut App) {
    if let Some(voice) = PlayerWindow::voice(cx) {
        let songs = entries(&songs[from.min(songs.len())..]);
        voice.update(cx, |voice, cx| voice.play_all(songs, cx));
    }
}

/// Plays one song from a search now, keeping what's up next.
fn play_one(song: &Song, cx: &mut App) {
    if let Some(voice) = PlayerWindow::voice(cx) {
        let (source, name) = (Source::Link(song.link.clone()), Some(song.name()));
        voice.update(cx, |voice, cx| voice.play_now(source, name, cx));
    }
}

fn queue_song(song: &Song, cx: &mut App) {
    if let Some(voice) = PlayerWindow::voice(cx) {
        let (source, name) = (Source::Link(song.link.clone()), Some(song.name()));
        voice.update(cx, |voice, cx| voice.queue_named(source, name, cx));
    }
}

/// A different order each time, without pulling in a random number crate.
fn shuffled(songs: &[Song]) -> Vec<Song> {
    let mut songs = songs.to_vec();
    let mut seed = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |time| time.as_nanos() as u64) | 1;
    for i in (1..songs.len()).rev() {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        songs.swap(i, (seed % (i as u64 + 1)) as usize);
    }
    songs
}

fn clock(time: Duration) -> String {
    let seconds = time.as_secs();
    if seconds >= 3600 { format!("{}:{:02}:{:02}", seconds / 3600, seconds / 60 % 60, seconds % 60) } else { format!("{}:{:02}", seconds / 60, seconds % 60) }
}

fn lucide(name: &str) -> Icon {
    Icon::empty().path(SharedString::from(format!("icons/{name}.svg")))
}

/// A square picture, or a tinted tile when there's none.
fn cover(url: Option<&str>, size: f32, seed: &str, radius: f32, cx: &App) -> AnyElement {
    let c = cx.colors();
    let hue = seed.bytes().fold(7u32, |hash, byte| hash.wrapping_mul(31).wrapping_add(byte as u32)) % 360;
    let tile = move || {
        div()
            .size(px(size))
            .flex_none()
            .rounded(px(radius))
            .bg(hsla(hue as f32 / 360., 0.45, 0.35, 1.))
            .flex()
            .items_center()
            .justify_center()
            .child(Icon::new(IconName::Play).size(px(size * 0.35)).text_color(c.text.opacity(0.7)))
            .into_any_element()
    };
    match url {
        // The colored tile stands in while it loads, and if it can't.
        Some(url) => img(SharedString::from(url.to_owned())).size(px(size)).flex_none().rounded(px(radius)).object_fit(ObjectFit::Cover).with_loading(tile).with_fallback(tile).into_any_element(),
        None => tile(),
    }
}

fn pill(id: impl Into<ElementId>, label: &'static str, icon: Icon, cx: &App, on_click: impl Fn(&mut App) + 'static) -> Stateful<Div> {
    let c = cx.colors();
    div()
        .id(id)
        .h(px(36.))
        .px(px(14.))
        .flex()
        .items_center()
        .gap(px(6.))
        .rounded_full()
        .bg(c.selected)
        .cursor_pointer()
        .hover(move |style| style.bg(c.hover))
        .text_size(px(13.))
        .font_weight(FontWeight::SEMIBOLD)
        .on_click(move |_, _, cx| on_click(cx))
        .child(icon.size(px(14.)))
        .child(label)
}

impl PlayerWindow {
    fn sidebar(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let tab_button = |tab: Tab, label: &'static str, cx: &mut Context<Self>| {
            let selected = self.tab == tab;
            div()
                .id(SharedString::from(format!("player-tab-{label}")))
                .flex_1()
                .h(px(30.))
                .flex()
                .items_center()
                .justify_center()
                .gap(px(6.))
                .rounded(px(4.))
                .cursor_pointer()
                .text_size(px(13.))
                .font_weight(FontWeight::SEMIBOLD)
                .when(selected, |this| this.bg(c.selected).text_color(c.text))
                .when(!selected, |this| this.text_color(c.text_muted).hover(|style| style.text_color(c.text)))
                .when(tab == Tab::Spotify, |this| this.child(div().size(px(8.)).rounded_full().bg(if self.connected { rgb(SPOTIFY_GREEN).into() } else { c.text_muted })))
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = tab;
                    cx.notify();
                }))
                .child(label)
        };
        let tabs = div().flex().p(px(3.)).gap(px(3.)).rounded(px(6.)).bg(c.base).child(tab_button(Tab::Spotify, "Spotify", cx)).child(tab_button(Tab::Links, "Links & files", cx));

        let body = match self.tab {
            Tab::Spotify if !self.connected => self.connect_card(cx).into_any_element(),
            Tab::Spotify => self.library_list(cx).into_any_element(),
            Tab::Links => self.links_tab(cx).into_any_element(),
        };

        div()
            .w(px(248.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .bg(c.sidebar)
            .overflow_hidden()
            .child(div().p(px(12.)).flex().flex_col().gap(px(10.)).child(tabs)
                .when(self.tab == Tab::Spotify && self.connected, |this| this.child(Input::new(&self.search).prefix(Icon::new(IconName::Search).size(px(14.))).cleanable(true)))
                .when(self.tab == Tab::Links, |this| this.child(Input::new(&self.youtube).prefix(Icon::new(IconName::Search).size(px(14.))).cleanable(true))))
            .child(div().flex_1().min_h_0().flex().flex_col().child(body))
    }

    fn connect_card(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let voice = Self::voice(cx);
        let (connecting, error) = voice.as_ref().map(|voice| (voice.read(cx).spotify_connecting, voice.read(cx).spotify_error.clone())).unwrap_or_default();
        div()
            .m(px(12.))
            .p(px(14.))
            .rounded(px(8.))
            .bg(c.card)
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Connect Spotify"))
            .child(div().text_size(px(13.)).text_color(c.text_muted).child("Log in with Spotify Premium to see your playlists and liked songs here, and play them in the call."))
            .child(
                div()
                    .id("player-connect-spotify")
                    .h(px(36.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded_full()
                    .bg(rgb(SPOTIFY_GREEN))
                    .text_color(rgb(0x0b0b0c))
                    .text_size(px(14.))
                    .font_weight(FontWeight::BOLD)
                    .when(connecting, |this| this.opacity(0.6))
                    .when(!connecting, |this| this.cursor_pointer().hover(|style| style.opacity(0.85)))
                    .on_click(move |_, _, cx| {
                        if let Some(voice) = &voice
                            && !connecting
                        {
                            voice.update(cx, |voice, cx| voice.connect_spotify(cx));
                        }
                    })
                    .child(if connecting { "Waiting for the browser…" } else { "Connect" }),
            )
            .when_some(error, |this, error| this.child(div().text_size(px(12.)).text_color(c.danger).child(error)))
    }

    fn library_list(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let selected = match &self.shown {
            Shown::Collection(collection, _) => Some(collection.clone()),
            _ => None,
        };
        let rows: Vec<AnyElement> = match &self.library {
            Load::Idle | Load::Loading => vec![div().px(px(16.)).text_size(px(13.)).text_color(c.text_muted).child("Loading your library…").into_any_element()],
            Load::Failed(why) => vec![
                div()
                    .px(px(16.))
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .text_size(px(13.))
                    .child(div().text_color(c.danger).child(why.clone()))
                    .child(div().id("player-library-retry").text_color(c.link).cursor_pointer().hover(|style| style.underline()).on_click(cx.listener(|this, _, _, cx| this.load_library(cx))).child("Try again"))
                    .into_any_element(),
            ],
            Load::Ready(collections) => collections
                .iter()
                .enumerate()
                .map(|(ix, collection)| {
                    let current = selected.as_ref().is_some_and(|selected| selected.same(collection));
                    let kind = match collection.kind {
                        Kind::Liked => "Playlist",
                        Kind::Playlist => "Playlist",
                        Kind::Album => "Album",
                    };
                    let mut about = kind.to_owned();
                    match (&collection.by, collection.songs) {
                        (Some(by), _) if !by.is_empty() => about.push_str(&format!(" · {by}")),
                        (_, Some(songs)) => about.push_str(&format!(" · {songs} songs")),
                        _ => {}
                    }
                    let picture = if collection.kind == Kind::Liked {
                        div().size(px(40.)).flex_none().rounded(px(4.)).bg(rgb(0x4b3fd6)).flex().items_center().justify_center().child(Icon::new(IconName::Heart).size(px(18.)).text_color(white())).into_any_element()
                    } else {
                        cover(collection.image.as_deref(), 40., &collection.name, 4., cx)
                    };
                    let open = collection.clone();
                    div()
                        .id(("player-collection", ix))
                        .flex()
                        .items_center()
                        .gap(px(10.))
                        .px(px(8.))
                        .py(px(6.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .when(current, |this| this.bg(c.selected))
                        .when(!current, |this| this.hover(|style| style.bg(c.hover)))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_collection(open.clone(), cx)))
                        .child(picture)
                        .child(
                            div()
                                .min_w_0()
                                .flex_1()
                                .child(div().text_size(px(14.)).font_weight(FontWeight::MEDIUM).truncate().text_color(if current { rgb(SPOTIFY_GREEN).into() } else { c.text }).child(collection.name.clone()))
                                .child(div().text_size(px(12.)).truncate().text_color(c.text_muted).child(about)),
                        )
                        .into_any_element()
                })
                .collect(),
        };
        div()
            .size_full()
            .flex()
            .flex_col()
            .child(div().px(px(16.)).pt(px(4.)).pb(px(8.)).text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text_muted).child("YOUR LIBRARY"))
            .child(div().id("player-library").flex_1().min_h_0().overflow_y_scroll().px(px(8.)).flex().flex_col().gap(px(2.)).children(rows))
            .child(
                div()
                    .px(px(16.))
                    .py(px(12.))
                    .border_t_1()
                    .border_color(c.border)
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .text_size(px(12.))
                    .text_color(c.text_muted)
                    .child(div().size(px(8.)).rounded_full().bg(rgb(SPOTIFY_GREEN)))
                    .child("Spotify Premium connected"),
            )
    }

    fn links_tab(&self, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let link_empty = self.link.read(cx).value().trim().is_empty();
        let guessing = !self.connected && botcord_voice::spotify::is_spotify(self.link.read(cx).value().trim());
        div()
            .px(px(12.))
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(
                div().flex().gap(px(8.)).items_center().child(div().flex_1().min_w_0().child(Input::new(&self.link).cleanable(true))).child(
                    div()
                        .id("player-window-add-link")
                        .px(px(12.))
                        .h(px(32.))
                        .flex()
                        .items_center()
                        .rounded(px(6.))
                        .bg(c.accent)
                        .text_color(white())
                        .text_size(px(13.))
                        .font_weight(FontWeight::MEDIUM)
                        .when(link_empty, |this| this.opacity(0.5))
                        .when(!link_empty, |this| this.cursor_pointer().hover(|style| style.opacity(0.85)))
                        .on_click(cx.listener(|this, _, window, cx| this.add_link(window, cx)))
                        .child("Add"),
                ),
            )
            .child(
                div()
                    .id("player-window-files")
                    .h(px(34.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .gap(px(8.))
                    .rounded(px(6.))
                    .bg(c.selected)
                    .cursor_pointer()
                    .hover(|style| style.bg(c.hover))
                    .text_size(px(13.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .on_click(cx.listener(|this, _, _, cx| this.pick_files(cx)))
                    .child(Icon::new(IconName::Upload).size(px(14.)))
                    .child("Choose Files"),
            )
            .when(guessing, |this| {
                this.child(
                    div()
                        .p(px(8.))
                        .rounded(px(6.))
                        .bg(c.warning.opacity(0.12))
                        .text_size(px(12.))
                        .text_color(c.warning)
                        .child("Without Spotify connected, this song is found on YouTube and might be the wrong one. Connect Spotify in the Spotify tab for the real song."),
                )
            })
            .child(div().text_size(px(12.)).text_color(c.text_muted).child("Plays YouTube, SoundCloud and other links, playlists too, and files from this computer."))
    }

    /// `whole_list`: clicking a song plays the rest of the list after it, as
    /// for a playlist; otherwise only that song plays, as for search results.
    fn song_rows(&self, id: &'static str, songs: Vec<Song>, whole_list: bool, playing: Option<String>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        // YouTube results have no albums; the column is left out for them.
        let albums = songs.iter().any(|song| song.album.is_some());
        let header = div()
            .mx(px(8.))
            .px(px(16.))
            .h(px(32.))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(12.))
            .border_b_1()
            .border_color(c.border)
            .text_size(px(12.))
            .text_color(c.text_muted)
            .child(div().w(px(28.)).text_right().child("#"))
            .child(div().flex_1().child("Title"))
            .when(albums, |this| this.child(div().w(px(200.)).child("Album")))
            .child(div().w(px(110.)).text_right().child("Time"));
        let songs = std::sync::Arc::new(songs);
        let list = uniform_list(id, songs.len(), move |range, _, cx| {
            let c = cx.colors();
            range
                .map(|ix| {
                    let song = &songs[ix];
                    let current = playing.as_deref() == Some(song.link.as_str());
                    let group = SharedString::from(format!("{id}-{ix}"));
                    let (play, queue) = (songs.clone(), songs.clone());
                    div()
                        .id((id, ix))
                        .group(group.clone())
                        .w_full()
                        .h(px(ROW))
                        .px(px(16.))
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .rounded(px(6.))
                        .cursor_pointer()
                        .text_size(px(13.))
                        .text_color(c.text_muted)
                        .when(current, |this| this.bg(c.selected))
                        .when(!current, |this| this.hover(|style| style.bg(c.hover)))
                        .on_click(move |_, _, cx| if whole_list { play_from(&play, ix, cx) } else { play_one(&play[ix], cx) })
                        .child(
                            div()
                                .relative()
                                .w(px(28.))
                                .flex()
                                .justify_end()
                                .when(current, |this| this.child(Icon::empty().path("icons/audio-lines.svg").size(px(14.)).text_color(rgb(SPOTIFY_GREEN))))
                                .when(!current, |this| {
                                    this.child(div().group_hover(group.clone(), |style| style.invisible()).child((ix + 1).to_string()))
                                        .child(div().absolute().right_0().invisible().group_hover(group.clone(), |style| style.visible()).child(Icon::new(IconName::Play).size(px(14.)).text_color(c.text)))
                                }),
                        )
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .overflow_hidden()
                                .flex()
                                .items_center()
                                .gap(px(10.))
                                .child(cover(song.image.as_deref(), 36., &song.title, 3., cx))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .overflow_hidden()
                                        .child(div().text_size(px(14.)).truncate().text_color(if current { rgb(SPOTIFY_GREEN).into() } else { c.text }).child(song.title.clone()))
                                        .child(div().truncate().child(song.artist.clone())),
                                ),
                        )
                        .when(albums, |this| this.child(div().w(px(200.)).flex_none().truncate().child(song.album.clone().unwrap_or_default())))
                        .child(
                            div()
                                .w(px(110.))
                                .flex_none()
                                .flex()
                                .justify_end()
                                .items_center()
                                .gap(px(10.))
                                .child(
                                    div()
                                        .id((SharedString::from(format!("{id}-queue")), ix))
                                        .invisible()
                                        .group_hover(group, |style| style.visible())
                                        .px(px(7.))
                                        .py(px(3.))
                                        .rounded(px(4.))
                                        .bg(c.selected)
                                        .text_size(px(11.))
                                        .font_weight(FontWeight::SEMIBOLD)
                                        .text_color(c.text)
                                        .hover(|style| style.opacity(0.85))
                                        .on_click(move |_, _, cx| {
                                            cx.stop_propagation();
                                            queue_song(&queue[ix], cx);
                                        })
                                        .child("+ Queue"),
                                )
                                .child(song.duration.map(clock).unwrap_or_default()),
                        )
                })
                .collect()
        })
        .flex_1()
        .px(px(8.))
        .pt(px(8.))
        .track_scroll(&self.songs_scroll);
        div().flex_1().min_h_0().flex().flex_col().child(header).child(list)
    }

    fn middle(&self, playing: Option<String>, cx: &mut Context<Self>) -> AnyElement {
        let c = cx.colors();
        let note = |text: SharedString, color: Hsla| div().size_full().flex().items_center().justify_center().p(px(24.)).text_size(px(14.)).text_color(color).child(text).into_any_element();
        match &self.shown {
            Shown::Nothing if self.tab == Tab::Links => note("Search YouTube, paste a link or choose files on the left.".into(), c.text_muted),
            Shown::Nothing if !self.connected => note("Search YouTube or paste a link in Links & files, or connect Spotify to play your playlists.".into(), c.text_muted),
            Shown::Nothing => note("Pick a playlist or album from your library, or search Spotify.".into(), c.text_muted),
            Shown::Collection(collection, load) => {
                let songs = load.ready().cloned().unwrap_or_default();
                let total: Duration = songs.iter().filter_map(|song| song.duration).sum();
                let count = collection.songs.map_or(songs.len(), |count| count as usize).max(songs.len());
                let mut about = String::new();
                if let Some(by) = collection.by.as_ref().filter(|by| !by.is_empty()) {
                    about.push_str(by);
                    about.push_str(" · ");
                }
                about.push_str(&format!("{count} songs"));
                if !total.is_zero() {
                    let minutes = total.as_secs() / 60;
                    about.push_str(&if minutes >= 60 { format!(", {} hr {} min", minutes / 60, minutes % 60) } else { format!(", {minutes} min") });
                }
                let kind = match collection.kind {
                    Kind::Album => "ALBUM",
                    _ => "PLAYLIST",
                };
                let picture = if collection.kind == Kind::Liked {
                    div().size(px(148.)).flex_none().rounded(px(6.)).bg(rgb(0x4b3fd6)).flex().items_center().justify_center().child(Icon::new(IconName::Heart).size(px(56.)).text_color(white())).into_any_element()
                } else {
                    cover(collection.image.as_deref(), 148., &collection.name, 6., cx)
                };
                let channel = call_channel(cx);
                let (play_all, shuffle, queue_all) = (songs.clone(), songs.clone(), songs.clone());
                let ready = !songs.is_empty();
                let header = div()
                    .p(px(24.))
                    .flex()
                    .gap(px(20.))
                    .items_end()
                    .child(picture)
                    .child(
                        div()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(6.))
                            .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(c.text_muted).child(kind))
                            .child(div().text_size(px(36.)).font_weight(FontWeight::BOLD).truncate().child(collection.name.clone()))
                            .child(div().text_size(px(13.)).text_color(c.text_muted).child(about)),
                    );
                let actions = div()
                    .px(px(24.))
                    .pb(px(16.))
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .when(!ready, |this| this.opacity(0.5))
                    .child(
                        div()
                            .id("player-play-all")
                            .h(px(44.))
                            .pl(px(16.))
                            .pr(px(20.))
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .rounded_full()
                            .bg(rgb(SPOTIFY_GREEN))
                            .text_color(rgb(0x0b0b0c))
                            .text_size(px(14.))
                            .font_weight(FontWeight::BOLD)
                            .when(ready, |this| this.cursor_pointer().hover(|style| style.opacity(0.9)).on_click(move |_, _, cx| play_from(&play_all, 0, cx)))
                            .child(Icon::new(IconName::Play).size(px(16.)))
                            .child(format!("Play in {channel}")),
                    )
                    .child(pill("player-shuffle", "Shuffle", lucide("shuffle"), cx, move |cx| play_from(&shuffled(&shuffle), 0, cx)))
                    .child(pill("player-queue-all", "Add all to queue", lucide("list-plus"), cx, move |cx| {
                        if let Some(voice) = PlayerWindow::voice(cx) {
                            let songs = entries(&queue_all);
                            voice.update(cx, |voice, cx| {
                                for (source, name) in songs {
                                    voice.queue_named(source, name, cx);
                                }
                            });
                        }
                    }));
                let body = match load {
                    Load::Ready(songs) => div()
                        .flex_1()
                        .min_h_0()
                        .flex()
                        .flex_col()
                        .child(self.song_rows("player-songs", songs.clone(), true, playing, cx))
                        .when(self.more_songs, |this| this.child(div().px(px(24.)).py(px(8.)).text_size(px(12.)).text_color(c.text_muted).child("Loading more songs…")))
                        .into_any_element(),
                    Load::Failed(why) => note(why.clone(), c.danger),
                    _ => note("Loading songs…".into(), c.text_muted),
                };
                div().size_full().flex().flex_col().child(header).child(actions).child(body).into_any_element()
            }
            Shown::YouTube(query, load) => match load {
                Load::Ready(songs) if songs.is_empty() => note(format!("Nothing on YouTube for “{query}”.").into(), c.text_muted),
                Load::Ready(songs) => div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(div().px(px(24.)).pt(px(20.)).pb(px(8.)).text_size(px(20.)).font_weight(FontWeight::BOLD).truncate().child(format!("YouTube results for “{query}”")))
                    .child(self.song_rows("player-youtube-songs", songs.clone(), false, playing, cx))
                    .into_any_element(),
                Load::Failed(why) => note(why.clone(), c.danger),
                _ => note("Searching YouTube…".into(), c.text_muted),
            },
            Shown::Search(query, load) => {
                let (songs, playlists) = match load {
                    Load::Ready((songs, playlists)) => (songs.clone(), playlists.clone()),
                    Load::Failed(why) => return note(why.clone(), c.danger),
                    _ => return note("Searching…".into(), c.text_muted),
                };
                if songs.is_empty() && playlists.is_empty() {
                    return note(format!("Nothing on Spotify for “{query}”.").into(), c.text_muted);
                }
                let playlist_cards = playlists.into_iter().take(8).enumerate().map(|(ix, playlist)| {
                    let open = playlist.clone();
                    div()
                        .id(("player-found-playlist", ix))
                        .w(px(132.))
                        .flex_none()
                        .p(px(8.))
                        .rounded(px(8.))
                        .cursor_pointer()
                        .hover(|style| style.bg(c.hover))
                        .on_click(cx.listener(move |this, _, _, cx| this.open_collection(open.clone(), cx)))
                        .child(cover(playlist.image.as_deref(), 116., &playlist.name, 6., cx))
                        .child(div().mt(px(8.)).text_size(px(13.)).font_weight(FontWeight::MEDIUM).truncate().child(playlist.name.clone()))
                        .child(div().text_size(px(12.)).text_color(c.text_muted).truncate().child(playlist.by.clone().unwrap_or_default()))
                        .into_any_element()
                }).collect::<Vec<_>>();
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .child(div().px(px(24.)).pt(px(20.)).pb(px(8.)).text_size(px(20.)).font_weight(FontWeight::BOLD).child("Songs"))
                    .child(self.song_rows("player-found-songs", songs, false, playing, cx))
                    .child(div().px(px(24.)).pt(px(8.)).text_size(px(20.)).font_weight(FontWeight::BOLD).child("Playlists"))
                    .child(div().id("player-found-playlists").px(px(16.)).py(px(8.)).flex().gap(px(4.)).overflow_x_scroll().children(playlist_cards))
                    .into_any_element()
            }
        }
    }

    fn queue_panel(&self, voice: &Entity<VoiceModel>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let model = voice.read(cx);
        let upcoming: Vec<AnyElement> = model
            .queue
            .upcoming
            .iter()
            .map(|track| {
                let (id, remove) = (track.id, voice.clone());
                let group = SharedString::from(format!("upnext-{id}"));
                div()
                    .id(("upnext", id as usize))
                    .group(group.clone())
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .px(px(8.))
                    .py(px(6.))
                    .rounded(px(6.))
                    .hover(|style| style.bg(c.hover))
                    .child(div().flex_1().min_w_0().text_size(px(13.)).truncate().child(track.title()))
                    .child(
                        div()
                            .id(("upnext-remove", id as usize))
                            .invisible()
                            .group_hover(group, |style| style.visible())
                            .cursor_pointer()
                            .text_color(c.text_muted)
                            .hover(|style| style.text_color(c.text))
                            .on_click(move |_, _, cx| remove.update(cx, |voice, cx| voice.remove(id, cx)))
                            .child(Icon::new(IconName::X).size(px(14.)))
                            .with_tooltip(("upnext-remove-tip", id as usize), Tooltip::text("Remove")),
                    )
                    .into_any_element()
            })
            .collect();
        let count = upcoming.len();
        let clear = voice.clone();
        div()
            .w(px(264.))
            .flex_none()
            .h_full()
            .flex()
            .flex_col()
            .rounded(px(8.))
            .bg(c.sidebar)
            .overflow_hidden()
            .child(
                div()
                    .px(px(16.))
                    .pt(px(14.))
                    .pb(px(8.))
                    .flex()
                    .justify_between()
                    .text_size(px(12.))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(c.text_muted)
                    .child(format!("UP NEXT — {count}"))
                    .when(count > 0, |this| {
                        this.child(
                            div()
                                .id("upnext-clear")
                                .cursor_pointer()
                                .hover(|style| style.text_color(c.text))
                                .on_click(move |_, _, cx| {
                                    clear.update(cx, |voice, cx| {
                                        let ids: Vec<u64> = voice.queue.upcoming.iter().map(|track| track.id).collect();
                                        for id in ids {
                                            voice.remove(id, cx);
                                        }
                                    })
                                })
                                .child("Clear"),
                        )
                    }),
            )
            .child(
                div()
                    .id("upnext-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .px(px(8.))
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .when(count == 0, |this| this.child(div().px(px(8.)).text_size(px(13.)).text_color(c.text_muted).child("Nothing lined up. Hover a song and press + Queue.")))
                    .children(upcoming),
            )
            .when(model.opening_lists > 0, |this| this.child(div().px(px(16.)).py(px(8.)).text_size(px(12.)).text_color(c.text_muted).child("Reading the playlist…")))
            .when_some(model.error.clone(), |this, error| this.child(div().px(px(16.)).py(px(8.)).text_size(px(12.)).text_color(c.danger).child(error)))
            .when(self.connected && botcord_voice::spotify_account::refused(), |this| {
                this.child(div().mx(px(12.)).mb(px(8.)).p(px(8.)).rounded(px(6.)).bg(c.warning.opacity(0.12)).text_size(px(12.)).text_color(c.warning).child(REFUSED_WARNING))
            })
    }

    fn now_bar(&self, voice: &Entity<VoiceModel>, cx: &mut Context<Self>) -> impl IntoElement + use<> {
        let c = cx.colors();
        let model = voice.read(cx);
        let queue = &model.queue;
        let has_current = queue.current.is_some();
        let info = queue.current.as_ref().and_then(|track| track.info.clone()).unwrap_or_default();
        let loading = has_current && queue.current.as_ref().is_some_and(|track| track.info.is_none());
        let title = queue.current.as_ref().map(|track| track.title()).unwrap_or_else(|| "Nothing playing".into());
        let subtitle = if loading { "Loading…".to_owned() } else { info.artist.clone().unwrap_or_default() };
        let duration = info.duration.filter(|duration| !duration.is_zero());
        let position = match (self.scrub, duration) {
            (Some(at), Some(duration)) => duration.mul_f32(at),
            _ => queue.position(Instant::now()),
        };
        let progress = duration.map_or(0., |duration| (position.as_secs_f32() / duration.as_secs_f32()).clamp(0., 1.));
        let paused = queue.paused;
        let (pause, skip, stop) = (voice.clone(), voice.clone(), voice.clone());
        let control = |id: &'static str, icon: Icon, tip: &'static str, big: bool, on_click: Box<dyn Fn(&mut App)>| {
            div()
                .id(id)
                .size(px(if big { 36. } else { 32. }))
                .flex()
                .items_center()
                .justify_center()
                .rounded_full()
                .when(big, |this| this.bg(c.text).text_color(c.base))
                .when(!big, |this| this.text_color(c.text_muted).hover(|style| style.text_color(c.text)))
                .when(!has_current, |this| this.opacity(0.4))
                .when(has_current, |this| this.cursor_pointer().on_click(move |_, _, cx| on_click(cx)))
                .child(icon.size(px(if big { 16. } else { 18. })))
                .with_tooltip(SharedString::from(format!("{id}-tip")), Tooltip::text(tip))
        };
        let seek_bar = match duration.filter(|_| !loading) {
            Some(duration) => {
                let (scrub, seek, voice) = (cx.entity(), cx.entity(), voice.clone());
                Slider::new("player-window-seek", progress, move |at, _, cx| {
                    scrub.update(cx, |this, cx| {
                        this.scrub = Some(at);
                        cx.notify();
                    });
                })
                .on_release(move |at, _, cx| {
                    seek.update(cx, |this, cx| {
                        this.scrub = None;
                        cx.notify();
                    });
                    voice.update(cx, |voice, cx| voice.seek(duration.mul_f32(at), cx));
                })
                .into_any_element()
            }
            None => div().flex_1().h(px(4.)).rounded_full().bg(c.selected).into_any_element(),
        };
        let volume = model.volume;
        let channel = call_channel(cx);
        div()
            .h(px(84.))
            .flex_none()
            .px(px(16.))
            .flex()
            .items_center()
            .gap(px(16.))
            .child(
                div()
                    .w(px(280.))
                    .min_w_0()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .when(has_current, |this| this.child(cover(info.thumbnail.as_deref(), 52., &title, 4., cx)))
                    .child(
                        div()
                            .min_w_0()
                            .child(div().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).truncate().text_color(if has_current { c.text } else { c.text_muted }).child(title))
                            .child(div().text_size(px(12.)).truncate().text_color(c.text_muted).child(subtitle)),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .items_center()
                    .gap(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(16.))
                            .child(control("player-window-pause", Icon::new(if paused || !has_current { IconName::Play } else { IconName::Pause }), if paused { "Resume" } else { "Pause" }, true, Box::new(move |cx| pause.update(cx, |voice, cx| voice.toggle_pause(cx)))))
                            .child(control("player-window-skip", Icon::new(IconName::SkipForward), "Skip", false, Box::new(move |cx| skip.update(cx, |voice, cx| voice.skip(cx)))))
                            .child(control("player-window-stop", Icon::new(IconName::Square), "Stop and Clear Queue", false, Box::new(move |cx| stop.update(cx, |voice, cx| voice.stop(cx))))),
                    )
                    .child(
                        div()
                            .w_full()
                            .max_w(px(520.))
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .text_size(px(11.))
                            .text_color(c.text_muted)
                            .child(div().w(px(36.)).text_right().child(if has_current { clock(position) } else { "--:--".into() }))
                            .child(div().flex_1().h(px(20.)).flex().items_center().child(seek_bar))
                            .child(div().w(px(36.)).child(duration.map_or_else(|| "--:--".to_owned(), clock))),
                    ),
            )
            .child(
                div()
                    .w(px(280.))
                    .flex()
                    .items_center()
                    .justify_end()
                    .gap(px(12.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .px(px(9.))
                            .py(px(5.))
                            .rounded_full()
                            .bg(c.success.opacity(0.12))
                            .text_color(c.success)
                            .text_size(px(12.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(Icon::new(IconName::Volume2).size(px(13.)))
                            .child(format!("In {channel}")),
                    )
                    .child(Icon::new(if volume == 0. { IconName::VolumeX } else { IconName::Volume2 }).size(px(16.)).text_color(c.text_muted))
                    .child(div().w(px(96.)).child({
                        let voice = voice.clone();
                        Slider::new("player-window-volume", volume / 2., move |value, _, cx| {
                            let volume = if (value - 0.5).abs() < 0.02 { 1. } else { value * 2. };
                            voice.update(cx, |voice, cx| voice.set_volume(volume, cx));
                        })
                    }))
                    .child(div().w(px(40.)).text_size(px(12.)).text_color(c.text_muted).text_right().child(format!("{}%", (volume * 100.).round()))),
            )
    }
}

/// The call's channel name, for "Play in Lounge".
fn call_channel(cx: &App) -> String {
    let Some(session) = cx.try_global::<session::AppSession>() else { return "the call".into() };
    let model = session.0.read(cx);
    let name = model.call.as_ref().and_then(|call| model.cache()?.channel(call.channel)?.name.clone());
    name.unwrap_or_else(|| "the call".into())
}

impl Render for PlayerWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let c = cx.colors();
        let radii = window_corner_radii(window, cx);
        window.set_rem_size(cx.theme().font_size);
        let Some(voice) = Self::voice(cx) else { return div().into_any_element() };
        let playing = match voice.read(cx).queue.current.as_ref().map(|track| &track.source) {
            Some(Source::Link(url)) => Some(url.clone()),
            _ => None,
        };
        let middle = self.middle(playing, cx);
        let title = format!("Play Audio — {}", call_channel(cx));
        let sidebar = self.sidebar(cx);
        let queue = self.queue_panel(&voice, cx);
        let bar = self.now_bar(&voice, cx);
        window_border()
            .shadow_size(px(0.))
            .child(
                div()
                    .size_full()
                    .flex()
                    .flex_col()
                    .bg(c.base)
                    .rounded_tl(radii.top_left)
                    .rounded_tr(radii.top_right)
                    .rounded_bl(radii.bottom_left)
                    .rounded_br(radii.bottom_right)
                    .font_family(crate::assets::UI_FONT)
                    .font_features(crate::assets::ui_font_features())
                    .text_color(c.text)
                    .text_size(px(14.))
                    .child(super::title_bar::TitleBar::new(title))
                    .child(
                        div()
                            .flex_1()
                            .min_h_0()
                            .flex()
                            .gap(px(8.))
                            .px(px(8.))
                            .child(sidebar)
                            .child(div().flex_1().min_w_0().h_full().rounded(px(8.)).bg(c.chat).overflow_hidden().child(middle))
                            .child(queue),
                    )
                    .child(bar),
            )
            .into_any_element()
    }
}
