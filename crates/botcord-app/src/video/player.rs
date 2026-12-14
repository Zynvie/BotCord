//! One mpv instance playing one video or sound. Frames are drawn in
//! software on a thread of their own and handed over one at a time; what
//! mpv reports (time, length, paused…) comes through [`Update`]s.

use std::{
    ffi::{CStr, c_int, c_void},
    ptr,
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU64, Ordering},
        mpsc,
    },
    thread::{self, JoinHandle},
};

use futures::channel::mpsc::UnboundedSender;

use super::mpv::{self, Api, Handle, RenderContext, RenderParam};

/// The biggest a frame is drawn until told otherwise, in pixels.
const DEFAULT_MAX: (u32, u32) = (800, 600);

/// What mpv says about the playback.
#[derive(Debug, Clone, PartialEq)]
pub enum Update {
    /// A new frame is waiting in [`Player::take_frame`].
    Frame,
    Time(f64),
    Duration(f64),
    Paused(bool),
    /// It played to the end and stopped on its last frame.
    Ended(bool),
    /// Waiting for more of it to download.
    Buffering(bool),
    Failed(String),
}

/// A frame in GPUI's order, blue green red alpha.
pub struct Frame {
    pub width: u32,
    pub height: u32,
    pub bgra: Vec<u8>,
}

#[derive(Debug, Clone, Copy)]
pub struct Options {
    pub volume: f64,
    pub muted: bool,
    /// Starts again at the end, for GIFs.
    pub looping: bool,
    /// Only the sound: no frames are drawn.
    pub audio_only: bool,
    /// Lets mpv use yt-dlp for links to pages, like YouTube's.
    pub ytdl: bool,
}

/// What the threads and the player share.
struct Shared {
    api: &'static Api,
    handle: HandlePtr,
    stop: AtomicBool,
    /// The biggest frame wanted, as width << 32 | height.
    max_size: AtomicU64,
    /// The newest frame not yet taken.
    frame: Mutex<Option<Frame>>,
    /// Wakes the render thread.
    wake: Mutex<mpsc::Sender<()>>,
}

#[derive(Clone, Copy)]
struct HandlePtr(*mut Handle);
// SAFETY: libmpv's client API may be called from any thread.
unsafe impl Send for HandlePtr {}
// SAFETY: as above.
unsafe impl Sync for HandlePtr {}

struct RenderPtr(*mut RenderContext);
// SAFETY: the render context is only ever used by the render thread, which
// it's moved to.
unsafe impl Send for RenderPtr {}

struct CallbackPtr(*mut c_void);
// SAFETY: it points at an mpsc::Sender, which may be sent between threads.
unsafe impl Send for CallbackPtr {}

pub struct Player {
    shared: Arc<Shared>,
    threads: Vec<JoinHandle<()>>,
}

impl Player {
    /// Starts playing `url`. Fails if libmpv isn't there or won't start.
    pub fn start(url: &str, options: Options, updates: UnboundedSender<Update>) -> Result<Self, String> {
        let api = mpv::api().ok_or("libmpv isn't installed")?;
        // SAFETY: all calls below follow libmpv's API: options before
        // mpv_initialize, the render context made after it, and the handle
        // only destroyed once both threads using it have finished.
        unsafe {
            let handle = (api.create)();
            if handle.is_null() {
                return Err("libmpv couldn't start".into());
            }
            let option = |name: &str, value: &str| {
                (api.set_option_string)(handle, mpv::c_string(name).as_ptr(), mpv::c_string(value).as_ptr());
            };
            option("vo", "libmpv");
            option("config", "no");
            option("terminal", "no");
            option("input-default-bindings", "no");
            option("osc", "no");
            option("idle", "yes");
            // Stays on the last frame at the end, so it can be played again.
            option("keep-open", "yes");
            option("hwdec", "auto-copy-safe");
            // Plays on silently where there is nothing to play sound on.
            option("audio-fallback-to-null", "yes");
            option("audio-client-name", "BotCord");
            option("volume", &format!("{:.0}", options.volume.clamp(0., 100.)));
            option("mute", if options.muted { "yes" } else { "no" });
            option("loop-file", if options.looping { "inf" } else { "no" });
            option("ytdl", if options.ytdl { "yes" } else { "no" });
            if options.audio_only {
                option("vid", "no");
            }
            let status = (api.initialize)(handle);
            if status < 0 {
                (api.terminate_destroy)(handle);
                return Err(api.error(status));
            }
            for (id, name, format) in [
                (1, "time-pos", mpv::FORMAT_DOUBLE),
                (2, "duration", mpv::FORMAT_DOUBLE),
                (3, "pause", mpv::FORMAT_FLAG),
                (4, "eof-reached", mpv::FORMAT_FLAG),
                (5, "paused-for-cache", mpv::FORMAT_FLAG),
            ] {
                (api.observe_property)(handle, id, mpv::c_string(name).as_ptr(), format);
            }

            let (wake, woken) = mpsc::channel();
            let shared = Arc::new(Shared {
                api,
                handle: HandlePtr(handle),
                stop: AtomicBool::new(false),
                max_size: AtomicU64::new(pack(DEFAULT_MAX.0, DEFAULT_MAX.1)),
                frame: Mutex::new(None),
                wake: Mutex::new(wake.clone()),
            });
            let mut threads = Vec::new();

            if !options.audio_only {
                let api_type = mpv::c_string("sw");
                let mut params = [
                    RenderParam { kind: mpv::RENDER_PARAM_API_TYPE, data: api_type.as_ptr() as *mut c_void },
                    RenderParam { kind: mpv::RENDER_PARAM_INVALID, data: ptr::null_mut() },
                ];
                let mut context: *mut RenderContext = ptr::null_mut();
                let status = (api.render_context_create)(&mut context, handle, params.as_mut_ptr());
                if status < 0 {
                    (api.terminate_destroy)(handle);
                    return Err(api.error(status));
                }
                // Freed by the render thread once the context is gone.
                let callback_data = Box::into_raw(Box::new(wake)) as *mut c_void;
                (api.render_context_set_update_callback)(context, Some(on_update), callback_data);
                let context = RenderPtr(context);
                let shared = shared.clone();
                let updates = updates.clone();
                let callback_data = CallbackPtr(callback_data);
                let render = move || {
                    let (context, callback_data) = (context, callback_data);
                    // The context is this thread's alone, and the callback's
                    // data is freed only once the callback is removed and
                    // the context gone.
                    render_loop(&shared, context.0, &woken, &updates);
                    (shared.api.render_context_set_update_callback)(context.0, None, ptr::null_mut());
                    (shared.api.render_context_free)(context.0);
                    drop(Box::from_raw(callback_data.0 as *mut mpsc::Sender<()>));
                };
                threads.push(thread::Builder::new().name("mpv-render".into()).spawn(render).map_err(|error| error.to_string())?);
            }

            let events = shared.clone();
            threads.push(
                thread::Builder::new()
                    .name("mpv-events".into())
                    .spawn(move || event_loop(&events, &updates))
                    .map_err(|error| error.to_string())?,
            );

            let player = Self { shared, threads };
            player.command(&["loadfile", url]);
            Ok(player)
        }
    }

    /// Sends mpv a command without waiting for it to be done.
    fn command(&self, args: &[&str]) {
        let args: Vec<_> = args.iter().map(|arg| mpv::c_string(arg)).collect();
        let mut pointers: Vec<_> = args.iter().map(|arg| arg.as_ptr()).chain([ptr::null()]).collect();
        // SAFETY: a NUL-terminated array of C strings, which mpv copies
        // before returning.
        unsafe {
            (self.shared.api.command_async)(self.shared.handle.0, 0, pointers.as_mut_ptr());
        }
    }

    pub fn set_paused(&self, paused: bool) {
        self.command(&["set", "pause", if paused { "yes" } else { "no" }]);
    }

    pub fn seek(&self, seconds: f64) {
        self.command(&["seek", &format!("{:.3}", seconds.max(0.)), "absolute"]);
    }

    /// From the start again, after it ended.
    pub fn replay(&self) {
        self.seek(0.);
        self.set_paused(false);
    }

    /// 0 to 100.
    pub fn set_volume(&self, volume: f64) {
        self.command(&["set", "volume", &format!("{:.0}", volume.clamp(0., 100.))]);
    }

    pub fn set_muted(&self, muted: bool) {
        self.command(&["set", "mute", if muted { "yes" } else { "no" }]);
    }

    /// The biggest frame worth drawing: about the size it's shown at.
    pub fn set_max_size(&self, width: u32, height: u32) {
        let packed = pack(width.clamp(16, 3840), height.clamp(16, 2160));
        if self.shared.max_size.swap(packed, Ordering::Relaxed) != packed {
            // Draws the current frame again at the new size.
            self.shared.wake.lock().unwrap().send(()).ok();
        }
    }

    /// The newest frame, if there's one not yet taken.
    pub fn take_frame(&self) -> Option<Frame> {
        self.shared.frame.lock().unwrap().take()
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        let shared = self.shared.clone();
        shared.stop.store(true, Ordering::SeqCst);
        shared.wake.lock().unwrap().send(()).ok();
        // SAFETY: the handle is still alive: it's destroyed below, after the
        // threads using it have finished.
        unsafe { (shared.api.wakeup)(shared.handle.0) };
        // Stopping mpv can take a moment, so it's done off the UI thread.
        let threads = std::mem::take(&mut self.threads);
        thread::spawn(move || {
            for thread in threads {
                thread.join().ok();
            }
            // SAFETY: nothing uses the handle any more.
            unsafe { (shared.api.terminate_destroy)(shared.handle.0) };
        });
    }
}

fn pack(width: u32, height: u32) -> u64 {
    (u64::from(width) << 32) | u64::from(height)
}

/// Called by mpv, on a thread of its own, when there's something to draw.
unsafe extern "C" fn on_update(data: *mut c_void) {
    // SAFETY: `data` is the sender boxed in `Player::start`, freed only after
    // this callback is removed.
    let wake = unsafe { &*(data as *const mpsc::Sender<()>) };
    wake.send(()).ok();
}

/// Draws a frame each time mpv says there's a new one.
///
/// # Safety
/// `context` must be a live render context of `shared.handle`.
unsafe fn render_loop(shared: &Shared, context: *mut RenderContext, woken: &mpsc::Receiver<()>, updates: &UnboundedSender<Update>) {
    let api = shared.api;
    // Reused between frames: u32s, so it's aligned the way mpv needs.
    let mut buffer: Vec<u32> = Vec::new();
    let mut last_size = (0, 0);
    while woken.recv().is_ok() {
        if shared.stop.load(Ordering::SeqCst) {
            break;
        }
        // SAFETY: the context is live, and only this thread uses it.
        let flags = unsafe { (api.render_context_update)(context) };
        let (video_width, video_height) = (property_int(shared, "dwidth"), property_int(shared, "dheight"));
        if video_width <= 0 || video_height <= 0 {
            continue;
        }
        let max = shared.max_size.load(Ordering::Relaxed);
        let (width, height) = fit(video_width as u32, video_height as u32, (max >> 32) as u32, max as u32);
        // A resize draws again even without a new frame from mpv.
        if flags & mpv::RENDER_UPDATE_FRAME == 0 && (width, height) == last_size {
            continue;
        }
        last_size = (width, height);
        buffer.resize(width as usize * height as usize, 0);
        let mut size = [width as c_int, height as c_int];
        let format = mpv::c_string("bgr0");
        let mut stride = width as usize * 4;
        let mut params = [
            RenderParam { kind: mpv::RENDER_PARAM_SW_SIZE, data: size.as_mut_ptr() as *mut c_void },
            RenderParam { kind: mpv::RENDER_PARAM_SW_FORMAT, data: format.as_ptr() as *mut c_void },
            RenderParam { kind: mpv::RENDER_PARAM_SW_STRIDE, data: &mut stride as *mut usize as *mut c_void },
            RenderParam { kind: mpv::RENDER_PARAM_SW_POINTER, data: buffer.as_mut_ptr() as *mut c_void },
            RenderParam { kind: mpv::RENDER_PARAM_INVALID, data: ptr::null_mut() },
        ];
        // SAFETY: the buffer holds `stride * height` bytes, as the params say.
        if unsafe { (api.render_context_render)(context, params.as_mut_ptr()) } < 0 {
            continue;
        }
        // mpv leaves the fourth byte as garbage; GPUI needs it opaque.
        let mut bgra = Vec::with_capacity(buffer.len() * 4);
        for pixel in &buffer {
            let [b, g, r, _] = pixel.to_le_bytes();
            bgra.extend_from_slice(&[b, g, r, 255]);
        }
        let waiting = shared.frame.lock().unwrap().replace(Frame { width, height, bgra }).is_some();
        // Only one notice per frame taken, however fast frames come.
        if !waiting {
            updates.unbounded_send(Update::Frame).ok();
        }
    }
}

/// `width` × `height` shrunk to fit in `max_width` × `max_height`.
fn fit(width: u32, height: u32, max_width: u32, max_height: u32) -> (u32, u32) {
    let scale = (max_width as f64 / width as f64).min(max_height as f64 / height as f64).min(1.);
    (((width as f64 * scale).round() as u32).max(2), ((height as f64 * scale).round() as u32).max(2))
}

fn property_int(shared: &Shared, name: &str) -> i64 {
    let mut value: i64 = 0;
    let name = mpv::c_string(name);
    // SAFETY: an INT64 property is read into an i64.
    let status = unsafe {
        (shared.api.get_property)(shared.handle.0, name.as_ptr(), mpv::FORMAT_INT64, &mut value as *mut i64 as *mut c_void)
    };
    if status < 0 { 0 } else { value }
}

/// Passes on what mpv reports until it's stopped.
fn event_loop(shared: &Shared, updates: &UnboundedSender<Update>) {
    let api = shared.api;
    loop {
        // SAFETY: the handle lives until this thread has finished.
        let event = unsafe { &*(api.wait_event)(shared.handle.0, -1.) };
        if shared.stop.load(Ordering::SeqCst) || event.event_id == mpv::EVENT_SHUTDOWN {
            break;
        }
        let update = match event.event_id {
            mpv::EVENT_PROPERTY_CHANGE => {
                // SAFETY: property change events carry an mpv_event_property,
                // whose data has the format it says.
                unsafe {
                    let property = &*(event.data as *const mpv::EventProperty);
                    let name = CStr::from_ptr(property.name).to_bytes();
                    let double = (property.format == mpv::FORMAT_DOUBLE).then(|| *(property.data as *const f64));
                    let flag = (property.format == mpv::FORMAT_FLAG).then(|| *(property.data as *const c_int) != 0);
                    match name {
                        b"time-pos" => double.map(Update::Time),
                        b"duration" => double.map(Update::Duration),
                        b"pause" => flag.map(Update::Paused),
                        b"eof-reached" => Some(Update::Ended(flag.unwrap_or(false))),
                        b"paused-for-cache" => Some(Update::Buffering(flag.unwrap_or(false))),
                        _ => None,
                    }
                }
            }
            mpv::EVENT_END_FILE => {
                // SAFETY: end-file events carry an mpv_event_end_file.
                let end = unsafe { &*(event.data as *const mpv::EventEndFile) };
                (end.reason == mpv::END_FILE_REASON_ERROR).then(|| Update::Failed(api.error(end.error)))
            }
            _ => None,
        };
        if let Some(update) = update
            && updates.unbounded_send(update).is_err()
        {
            break;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Needs libmpv and a clip: `ffmpeg -f lavfi -i testsrc=size=320x240:rate=30 -t 2 /tmp/botcord-test.mp4`.
    #[test]
    #[ignore]
    fn plays_a_clip() {
        let (updates, mut received) = futures::channel::mpsc::unbounded();
        let options = Options { volume: 50., muted: true, looping: false, audio_only: false, ytdl: false };
        let player = Player::start("/tmp/botcord-test.mp4", options, updates).expect("libmpv starts");
        let (mut frames, mut duration, mut ended) = (0, None, false);
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(10);
        while std::time::Instant::now() < deadline && !ended {
            match received.try_recv() {
                Ok(Update::Frame) => {
                    let frame = player.take_frame().expect("a frame is waiting");
                    assert_eq!((frame.width, frame.height), (320, 240));
                    assert_eq!(frame.bgra[3], 255);
                    frames += 1;
                }
                Ok(Update::Duration(length)) => duration = Some(length),
                Ok(Update::Ended(true)) => ended = true,
                Ok(Update::Failed(error)) => panic!("{error}"),
                _ => std::thread::sleep(std::time::Duration::from_millis(5)),
            }
        }
        assert!(ended, "it played to the end");
        assert!(frames > 20, "only {frames} frames");
        assert!(duration.is_some_and(|length| (length - 2.).abs() < 0.1));
    }

    #[test]
    fn fits_frames_in_the_space_given() {
        assert_eq!(fit(1920, 1080, 800, 600), (800, 450));
        assert_eq!(fit(320, 240, 800, 600), (320, 240));
        assert_eq!(fit(1080, 1920, 800, 600), (338, 600));
    }
}
