//! The few parts of libmpv's C API that BotCord uses, loaded when first
//! needed rather than linked, so BotCord still starts without libmpv and
//! opens videos in the browser instead.

use std::{
    ffi::{CStr, CString, c_char, c_int, c_ulong, c_void},
    sync::OnceLock,
};

use libloading::Library;

pub type Handle = c_void;
pub type RenderContext = c_void;

pub const FORMAT_FLAG: c_int = 3;
pub const FORMAT_INT64: c_int = 4;
pub const FORMAT_DOUBLE: c_int = 5;

pub const EVENT_SHUTDOWN: c_int = 1;
pub const EVENT_END_FILE: c_int = 7;
pub const EVENT_PROPERTY_CHANGE: c_int = 22;

/// `mpv_end_file_reason`: playback stopped because of an error.
pub const END_FILE_REASON_ERROR: c_int = 4;

pub const RENDER_PARAM_INVALID: c_int = 0;
pub const RENDER_PARAM_API_TYPE: c_int = 1;
pub const RENDER_PARAM_SW_SIZE: c_int = 17;
pub const RENDER_PARAM_SW_FORMAT: c_int = 18;
pub const RENDER_PARAM_SW_STRIDE: c_int = 19;
pub const RENDER_PARAM_SW_POINTER: c_int = 20;
pub const RENDER_UPDATE_FRAME: u64 = 1;

#[repr(C)]
pub struct Event {
    pub event_id: c_int,
    pub error: c_int,
    pub reply_userdata: u64,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct EventProperty {
    pub name: *const c_char,
    pub format: c_int,
    pub data: *mut c_void,
}

#[repr(C)]
pub struct EventEndFile {
    pub reason: c_int,
    pub error: c_int,
}

#[repr(C)]
pub struct RenderParam {
    pub kind: c_int,
    pub data: *mut c_void,
}

pub type UpdateCallback = unsafe extern "C" fn(*mut c_void);

/// libmpv's functions, looked up once.
pub struct Api {
    pub create: unsafe extern "C" fn() -> *mut Handle,
    pub initialize: unsafe extern "C" fn(*mut Handle) -> c_int,
    pub terminate_destroy: unsafe extern "C" fn(*mut Handle),
    pub set_option_string: unsafe extern "C" fn(*mut Handle, *const c_char, *const c_char) -> c_int,
    pub command_async: unsafe extern "C" fn(*mut Handle, u64, *mut *const c_char) -> c_int,
    pub observe_property: unsafe extern "C" fn(*mut Handle, u64, *const c_char, c_int) -> c_int,
    pub get_property: unsafe extern "C" fn(*mut Handle, *const c_char, c_int, *mut c_void) -> c_int,
    pub wait_event: unsafe extern "C" fn(*mut Handle, f64) -> *mut Event,
    pub wakeup: unsafe extern "C" fn(*mut Handle),
    pub error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    pub render_context_create: unsafe extern "C" fn(*mut *mut RenderContext, *mut Handle, *mut RenderParam) -> c_int,
    pub render_context_set_update_callback: unsafe extern "C" fn(*mut RenderContext, Option<UpdateCallback>, *mut c_void),
    pub render_context_update: unsafe extern "C" fn(*mut RenderContext) -> u64,
    pub render_context_render: unsafe extern "C" fn(*mut RenderContext, *mut RenderParam) -> c_int,
    pub render_context_free: unsafe extern "C" fn(*mut RenderContext),
    /// Kept loaded for as long as the functions above are used: forever.
    _library: Library,
}

/// Where libmpv usually is, newest API first.
#[cfg(target_os = "windows")]
const NAMES: &[&str] = &["libmpv-2.dll", "mpv-2.dll"];
#[cfg(target_os = "macos")]
const NAMES: &[&str] = &["libmpv.2.dylib", "libmpv.dylib", "/opt/homebrew/lib/libmpv.dylib", "/usr/local/lib/libmpv.dylib"];
#[cfg(not(any(target_os = "windows", target_os = "macos")))]
const NAMES: &[&str] = &["libmpv.so.2", "libmpv.so"];

/// libmpv, if it could be loaded and is new enough (API 2.x, mpv 0.35+).
pub fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        let api = NAMES.iter().find_map(|name| load(name));
        match &api {
            Some(_) => tracing::info!("loaded libmpv: videos play in the app"),
            None => tracing::info!("libmpv isn't installed: videos open in the browser"),
        }
        api
    })
    .as_ref()
}

fn load(name: &str) -> Option<Api> {
    // SAFETY: loading libmpv runs only its own initializers, and each symbol
    // is given the signature it has in libmpv's headers (client.h and
    // render.h, API version 2).
    unsafe {
        let library = Library::new(name).ok()?;
        let version: unsafe extern "C" fn() -> c_ulong = *library.get(b"mpv_client_api_version\0").ok()?;
        if version() >> 16 < 2 {
            tracing::warn!(name, "libmpv is too old, it needs API version 2");
            return None;
        }
        macro_rules! symbol {
            ($name:literal) => {
                *library.get(concat!($name, "\0").as_bytes()).ok()?
            };
        }
        Some(Api {
            create: symbol!("mpv_create"),
            initialize: symbol!("mpv_initialize"),
            terminate_destroy: symbol!("mpv_terminate_destroy"),
            set_option_string: symbol!("mpv_set_option_string"),
            command_async: symbol!("mpv_command_async"),
            observe_property: symbol!("mpv_observe_property"),
            get_property: symbol!("mpv_get_property"),
            wait_event: symbol!("mpv_wait_event"),
            wakeup: symbol!("mpv_wakeup"),
            error_string: symbol!("mpv_error_string"),
            render_context_create: symbol!("mpv_render_context_create"),
            render_context_set_update_callback: symbol!("mpv_render_context_set_update_callback"),
            render_context_update: symbol!("mpv_render_context_update"),
            render_context_render: symbol!("mpv_render_context_render"),
            render_context_free: symbol!("mpv_render_context_free"),
            _library: library,
        })
    }
}

impl Api {
    pub fn error(&self, code: c_int) -> String {
        // SAFETY: mpv_error_string returns a static string for any code.
        unsafe { CStr::from_ptr((self.error_string)(code)).to_string_lossy().into_owned() }
    }
}

/// A C string for libmpv. Text with a NUL in it is cut there.
pub fn c_string(text: &str) -> CString {
    let text = text.split('\0').next().unwrap_or_default();
    CString::new(text).unwrap_or_default()
}
