//! rlottie, which draws Lottie animations like Discord's own stickers.
//! Loaded when first needed rather than linked, like libmpv, so BotCord
//! still starts without it and shows those stickers by name instead.

use std::{
    ffi::{CString, c_char, c_double, c_void},
    sync::{
        OnceLock,
        mpsc::{self, Receiver, TrySendError},
    },
    thread,
    time::{Duration, Instant},
};

use libloading::Library;

type Animation = c_void;

/// rlottie's functions, looked up once.
struct Api {
    from_data: unsafe extern "C" fn(*const c_char, *const c_char, *const c_char) -> *mut Animation,
    destroy: unsafe extern "C" fn(*mut Animation),
    get_size: unsafe extern "C" fn(*const Animation, *mut usize, *mut usize),
    get_totalframe: unsafe extern "C" fn(*const Animation) -> usize,
    get_framerate: unsafe extern "C" fn(*const Animation) -> c_double,
    render: unsafe extern "C" fn(*mut Animation, usize, *mut u32, usize, usize, usize),
    /// Kept loaded for as long as the functions above are used: forever.
    _library: Library,
}

#[cfg(target_os = "windows")]
const NAMES: &[&str] = &["rlottie.dll", "librlottie.dll"];
#[cfg(target_os = "macos")]
const NAMES: &[&str] = &["librlottie.dylib", "/opt/homebrew/lib/librlottie.dylib", "/usr/local/lib/librlottie.dylib"];
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const NAMES: &[&str] = &["librlottie.so.0-1", "librlottie.so.0", "librlottie.so"];

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let api = NAMES.iter().find_map(|name| load(name));
        match &api {
            Some(_) => tracing::info!("loaded rlottie: animated stickers play"),
            None => tracing::info!("rlottie isn't installed: Lottie stickers show their name"),
        }
        api
    })
    .as_ref()
}

/// Whether Lottie stickers can be drawn.
pub fn available() -> bool {
    api().is_some()
}

fn load(name: &str) -> Option<Api> {
    // SAFETY: loading rlottie runs only its own initializers, and each symbol
    // is given the signature it has in rlottie_capi.h.
    unsafe {
        let library = Library::new(name).ok()?;
        macro_rules! symbol {
            ($name:literal) => {
                *library.get(concat!($name, "\0").as_bytes()).ok()?
            };
        }
        Some(Api {
            from_data: symbol!("lottie_animation_from_data"),
            destroy: symbol!("lottie_animation_destroy"),
            get_size: symbol!("lottie_animation_get_size"),
            get_totalframe: symbol!("lottie_animation_get_totalframe"),
            get_framerate: symbol!("lottie_animation_get_framerate"),
            render: symbol!("lottie_animation_render"),
            _library: library,
        })
    }
}

/// One frame, `size` pixels square, as premultiplied BGRA.
pub struct Frame {
    pub size: u32,
    pub bgra: Vec<u8>,
}

/// The fastest a sticker is drawn, in frames a second.
const MAX_FPS: f64 = 60.;

/// Plays a Lottie animation on a thread of its own, over and over, sending
/// each frame drawn `size` pixels square. It stops once the receiver is
/// dropped. None if rlottie isn't there or the animation can't be read.
pub fn play(json: &[u8], size: u32) -> Option<Receiver<Frame>> {
    let api = api()?;
    let json = CString::new(json).ok()?;
    let (frames, receiver) = mpsc::sync_channel(1);
    let (ready, started) = mpsc::channel();
    thread::Builder::new()
        .name("lottie".into())
        .spawn(move || {
            // SAFETY: the animation is made, drawn and destroyed only on this
            // thread, with buffers as big as rlottie is told they are.
            unsafe {
                let animation = (api.from_data)(json.as_ptr(), c"".as_ptr(), c"".as_ptr());
                let _ = ready.send(!animation.is_null());
                if animation.is_null() {
                    return;
                }
                let total = (api.get_totalframe)(animation).max(1);
                let fps = (api.get_framerate)(animation);
                let fps = if fps.is_finite() && fps > 0. { fps } else { 30. };
                let (mut width, mut height) = (0, 0);
                (api.get_size)(animation, &mut width, &mut height);
                // Drawn at most MAX_FPS times a second, skipping frames
                // when the animation has more.
                let step = (fps / MAX_FPS).max(1.);
                let interval = Duration::from_secs_f64(step / fps);
                let side = size as usize;
                let mut buffer = vec![0u32; side * side];
                let mut position = 0.;
                let mut next = Instant::now();
                loop {
                    let frame = (position as usize).min(total - 1);
                    (api.render)(animation, frame, buffer.as_mut_ptr(), side, side, side * 4);
                    // rlottie writes ARGB words, which are BGRA bytes on the
                    // little-endian machines BotCord runs on.
                    let bgra = buffer.iter().flat_map(|pixel| pixel.to_le_bytes()).collect();
                    match frames.try_send(Frame { size, bgra }) {
                        Ok(()) | Err(TrySendError::Full(_)) => {}
                        Err(TrySendError::Disconnected(_)) => break,
                    }
                    position += step;
                    if position >= total as f64 {
                        position = 0.;
                    }
                    next += interval;
                    let now = Instant::now();
                    match next.checked_duration_since(now) {
                        Some(wait) => thread::sleep(wait),
                        // Fell behind: carry on from now.
                        None => next = now,
                    }
                }
                (api.destroy)(animation);
            }
        })
        .ok()?;
    started.recv().ok()?.then_some(receiver)
}
