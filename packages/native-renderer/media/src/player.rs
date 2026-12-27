//! The stable libmpv client/stream/software-render ABI. The library is optional
//! at runtime, so a host without a media surface needs no native link dependency.
use libloading::Library;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::io::{Cursor, Read};
use std::ptr;
use std::sync::{Mutex, OnceLock};

type Handle = *mut c_void;
type OpenStream = unsafe extern "C" fn(Handle, *mut c_char, *mut StreamInfo) -> c_int;

#[repr(C)]
struct StreamInfo {
    cookie: Handle,
    read: unsafe extern "C" fn(Handle, *mut u8, u64) -> i64,
    seek: unsafe extern "C" fn(Handle, i64) -> i64,
    size: unsafe extern "C" fn(Handle) -> i64,
    close: unsafe extern "C" fn(Handle),
    cancel: Option<unsafe extern "C" fn(Handle)>,
}

// These public C structs have an extensible tail; only the documented prefix is read.
#[repr(C)]
struct Event {
    id: c_int,
    error: c_int,
    userdata: u64,
    data: Handle,
}
#[repr(C)]
struct EndFile {
    reason: c_int,
    error: c_int,
}

#[repr(C)]
struct Param {
    kind: c_int,
    data: Handle,
}
impl Param {
    fn end() -> Self {
        Self {
            kind: 0,
            data: ptr::null_mut(),
        }
    }
    fn string(kind: c_int, v: &CStr) -> Self {
        Self {
            kind,
            data: v.as_ptr().cast_mut().cast(),
        }
    }
    fn pointer<T>(kind: c_int, v: &mut T) -> Self {
        Self {
            kind,
            data: ptr::from_mut(v).cast(),
        }
    }
}

type SetWakeup = unsafe extern "C" fn(Handle, Option<unsafe extern "C" fn(Handle)>, Handle);

struct Api {
    client_wakeup: SetWakeup,
    render_wakeup: SetWakeup,
    _lib: Library,
    create: unsafe extern "C" fn() -> Handle,
    destroy: unsafe extern "C" fn(Handle),
    option: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    init: unsafe extern "C" fn(Handle) -> c_int,
    add_stream: unsafe extern "C" fn(Handle, *const c_char, Handle, OpenStream) -> c_int,
    command: unsafe extern "C" fn(Handle, u64, *const *const c_char) -> c_int,
    get: unsafe extern "C" fn(Handle, *const c_char, c_int, Handle) -> c_int,
    set: unsafe extern "C" fn(Handle, *const c_char, c_int, Handle) -> c_int,
    error: unsafe extern "C" fn(c_int) -> *const c_char,
    wait_event: unsafe extern "C" fn(Handle, f64) -> *const Event,
    render_create: unsafe extern "C" fn(*mut Handle, Handle, *mut Param) -> c_int,
    render_free: unsafe extern "C" fn(Handle),
    update: unsafe extern "C" fn(Handle) -> u64,
    render: unsafe extern "C" fn(Handle, *mut Param) -> c_int,
}

impl Api {
    fn load() -> Result<&'static Self, String> {
        static LIB: OnceLock<Result<Api, String>> = OnceLock::new();
        LIB.get_or_init(|| {
            let filename = if cfg!(target_os = "windows") {
                "libmpv-2.dll"
            } else if cfg!(target_os = "macos") {
                "libmpv.2.dylib"
            } else {
                "libmpv.so.2"
            };
            // All symbols below are the exported libmpv ABI declared in mpv/{client,render,stream_cb}.h.
            // Keeping the Library alongside its symbols preserves the function pointers.
            unsafe {
                let lib = Library::new(filename)
                    .map_err(|e| format!("install {filename} for media playback: {e}"))?;
                macro_rules! sym {
                    ($s:literal) => {
                        *lib.get(concat!($s, "\0").as_bytes())
                            .map_err(|e| e.to_string())?
                    };
                }
                Ok(Api {
                    client_wakeup: sym!("mpv_set_wakeup_callback"),
                    render_wakeup: sym!("mpv_render_context_set_update_callback"),
                    create: sym!("mpv_create"),
                    destroy: sym!("mpv_terminate_destroy"),
                    init: sym!("mpv_initialize"),
                    option: sym!("mpv_set_option_string"),
                    add_stream: sym!("mpv_stream_cb_add_ro"),
                    command: sym!("mpv_command_async"),
                    get: sym!("mpv_get_property"),
                    set: sym!("mpv_set_property"),
                    error: sym!("mpv_error_string"),
                    wait_event: sym!("mpv_wait_event"),
                    render_create: sym!("mpv_render_context_create"),
                    render_free: sym!("mpv_render_context_free"),
                    update: sym!("mpv_render_context_update"),
                    render: sym!("mpv_render_context_render"),
                    _lib: lib,
                })
            }
        })
        .as_ref()
        .map_err(Clone::clone)
    }
    fn check(&self, code: c_int) -> Result<(), String> {
        if code >= 0 {
            return Ok(());
        }
        // mpv_error_string returns a process-lifetime string for any error.
        Err(unsafe { CStr::from_ptr((self.error)(code)) }
            .to_string_lossy()
            .into_owned())
    }
}

// Called from libmpv threads. Coalesce notifications and leave all rendering
// and event draining to the host. Source outlives both callback registrations.
unsafe extern "C" fn wakeup(source: Handle) {
    let source = unsafe { &*source.cast::<Source>() };
    if let Some(updates) = &source.updates {
        let _ = updates.try_send(());
    }
}

struct Source {
    updates: Option<async_channel::Sender<()>>,
    url: String,
    request: super::MediaRequest,
    error: Mutex<Option<String>>,
}

// The registration points at Player::source for the entire libmpv lifetime.
// libmpv serializes the operations of an individual stream and closes it once.
unsafe extern "C" fn open_stream(
    source: Handle,
    _uri: *mut c_char,
    info: *mut StreamInfo,
) -> c_int {
    let source = unsafe { &*source.cast::<Source>() };
    match source.request.fetch(&source.url, 128 * 1024 * 1024) {
        Ok(bytes) => {
            let cookie = Box::into_raw(Box::new(Cursor::new(bytes))).cast();
            unsafe {
                info.write(StreamInfo {
                    cookie,
                    read: read_stream,
                    seek: seek_stream,
                    size: size_stream,
                    close: close_stream,
                    cancel: None,
                })
            };
            0
        }
        Err(err) => {
            *source.error.lock().unwrap_or_else(|e| e.into_inner()) = Some(err);
            -13 // MPV_ERROR_LOADING_FAILED
        }
    }
}
unsafe extern "C" fn read_stream(cookie: Handle, buf: *mut u8, len: u64) -> i64 {
    let cursor = unsafe { &mut *cookie.cast::<Cursor<Vec<u8>>>() };
    let count = len.min(
        cursor
            .get_ref()
            .len()
            .saturating_sub(cursor.position() as usize) as u64,
    ) as usize;
    if count == 0 {
        return 0;
    }
    let output = unsafe { std::slice::from_raw_parts_mut(buf, count) };
    cursor.read(output).map_or(-1, |n| n as i64)
}
unsafe extern "C" fn seek_stream(cookie: Handle, pos: i64) -> i64 {
    let cursor = unsafe { &mut *cookie.cast::<Cursor<Vec<u8>>>() };
    if pos < 0 || pos as u64 > cursor.get_ref().len() as u64 {
        return -1;
    }
    cursor.set_position(pos as u64);
    pos
}
unsafe extern "C" fn size_stream(cookie: Handle) -> i64 {
    unsafe { &*cookie.cast::<Cursor<Vec<u8>>>() }
        .get_ref()
        .len() as i64
}
unsafe extern "C" fn close_stream(cookie: Handle) {
    drop(unsafe { Box::from_raw(cookie.cast::<Cursor<Vec<u8>>>()) });
}

pub struct Player {
    api: &'static Api,
    ctx: Handle,
    video: Handle,
    source: Box<Source>,
    playback_ready: std::cell::Cell<bool>,
    last_size: (u32, u32),
    started: bool,
}
// libmpv's client API is thread-safe, its software render context requires
// serialization (provided by &mut self). It has no graphics-context affinity.
unsafe impl Send for Player {}

impl Player {
    /// Start asynchronously loading a media resource and hold its first frame.
    pub fn open(url: &str, video: bool) -> Result<Self, String> {
        Self::open_inner(url, video, None)
    }

    /// Open a player and notify the host when events or decoded frames are ready.
    /// On each wake, drain events with error() and fetch the current frame.
    pub fn open_notifying(
        url: &str,
        video: bool,
    ) -> Result<(Self, async_channel::Receiver<()>), String> {
        let (tx, rx) = async_channel::bounded(1);
        Ok((Self::open_inner(url, video, Some(tx))?, rx))
    }

    fn open_inner(
        url: &str,
        video: bool,
        updates: Option<async_channel::Sender<()>>,
    ) -> Result<Self, String> {
        let api = Api::load()?;
        // One owned mpv instance per player. Drop handles partial initialization.
        let ctx = unsafe { (api.create)() };
        if ctx.is_null() {
            return Err("mpv_create failed".into());
        }
        let mut player = Self {
            api,
            ctx,
            video: ptr::null_mut(),
            source: Box::new(Source {
                url: url.into(),
                request: Default::default(),
                updates,
                error: Default::default(),
            }),
            playback_ready: Default::default(),
            last_size: (0, 0),
            started: false,
        };
        for (key, val) in [
            (c"config", c"no"),
            (c"load-scripts", c"no"),
            (c"ytdl", c"no"),
            (c"autoload-files", c"no"),
            (c"access-references", c"no"),
            (c"sub-auto", c"no"),
            (c"audio-file-auto", c"no"),
            (c"demuxer", c"lavf"),
            (c"demuxer-lavf-o", c"protocol_whitelist=omochi"),
            (c"osc", c"no"),
            (c"osd-level", c"0"),
            (c"keep-open", c"yes"),
            (c"pause", c"yes"),
            (c"vo", c"libmpv"),
            (c"vid", if video { c"auto" } else { c"no" }),
        ] {
            api.check(unsafe { (api.option)(ctx, key.as_ptr(), val.as_ptr()) })
                .map_err(|e| format!("libmpv option {}: {e}", key.to_string_lossy()))?;
        }
        api.check(unsafe { (api.init)(ctx) })?;
        let source = ptr::from_mut(&mut *player.source).cast();
        api.check(unsafe { (api.add_stream)(ctx, c"omochi".as_ptr(), source, open_stream) })?;
        if video {
            let mut params = [Param::string(1, c"sw"), Param::end()];
            api.check(unsafe { (api.render_create)(&mut player.video, ctx, params.as_mut_ptr()) })?;
        }
        if player.source.updates.is_some() {
            unsafe {
                (api.client_wakeup)(ctx, Some(wakeup), source);
                if !player.video.is_null() {
                    (api.render_wakeup)(player.video, Some(wakeup), source);
                }
            }
        }
        // Only our private memory-backed stream is handed to the demuxer.
        let args = [
            c"loadfile".as_ptr(),
            c"omochi://media".as_ptr(),
            ptr::null(),
        ];
        api.check(unsafe { (api.command)(ctx, 0, args.as_ptr()) })?;
        Ok(player)
    }
    pub fn error(&self) -> Option<String> {
        // The event pointer is owned by this client and valid until its next wait.
        // Player is !Sync, so two consumers cannot race an event's lifetime.
        let mut error = self.source.error.lock().unwrap_or_else(|e| e.into_inner());
        loop {
            let e = unsafe { &*(self.api.wait_event)(self.ctx, 0.) };
            if e.id == 0 {
                break;
            }
            if e.id == 21 {
                // MPV_EVENT_PLAYBACK_RESTART: initial decoding has finished.
                self.playback_ready.set(true);
            }
            if e.id == 7 && !e.data.is_null() {
                let end = unsafe { &*e.data.cast::<EndFile>() };
                if end.reason == 4
                    && let Err(message) = self.api.check(end.error)
                {
                    error.get_or_insert(message);
                }
            }
        }
        error.clone()
    }
    fn number(&self, name: &CStr) -> f64 {
        let mut value = 0.0_f64;
        let code =
            unsafe { (self.api.get)(self.ctx, name.as_ptr(), 5, ptr::from_mut(&mut value).cast()) };
        if code >= 0 && value.is_finite() {
            value
        } else {
            0.0
        }
    }
    fn flag(&self, name: &CStr) -> bool {
        let mut value = 0_i32;
        unsafe { (self.api.get)(self.ctx, name.as_ptr(), 3, ptr::from_mut(&mut value).cast()) };
        value != 0
    }
    /// Updated when error() drains the player event queue.
    pub fn playback_ready(&self) -> bool {
        self.playback_ready.get()
    }
    /// A paused decoder may prefetch a frame before the first play or
    /// seek. Keep a supplied poster visible until playback is requested.
    pub fn started(&self) -> bool {
        self.started
    }
    pub fn paused(&self) -> bool {
        self.flag(c"pause")
    }
    pub fn position(&self) -> f64 {
        self.number(c"time-pos")
    }
    pub fn duration(&self) -> f64 {
        self.number(c"duration")
    }
    pub fn dimensions(&self) -> Option<(u32, u32)> {
        let w = self.number(c"dwidth") as u32;
        let h = self.number(c"dheight") as u32;
        (w > 0 && h > 0).then_some((w, h))
    }
    pub fn set_paused(&mut self, paused: bool) -> Result<(), String> {
        if !paused && self.flag(c"eof-reached") {
            self.seek(0.)?;
        }
        let mut value = i32::from(paused);
        self.api.check(unsafe {
            (self.api.set)(
                self.ctx,
                c"pause".as_ptr(),
                3,
                ptr::from_mut(&mut value).cast(),
            )
        })?;
        self.started |= !paused;
        Ok(())
    }
    pub fn seek(&mut self, seconds: f64) -> Result<(), String> {
        if !seconds.is_finite() || seconds < 0. {
            return Err("invalid seek position".into());
        }
        let value = CString::new(seconds.to_string()).map_err(|e| e.to_string())?;
        let args = [
            c"seek".as_ptr(),
            value.as_ptr(),
            c"absolute+exact".as_ptr(),
            ptr::null(),
        ];
        self.api
            .check(unsafe { (self.api.command)(self.ctx, 0, args.as_ptr()) })?;
        self.started |= seconds > 0.;
        Ok(())
    }
    /// Return a new RGBA8 frame when available (or repaint after resizing).
    pub fn frame(&mut self, width: u32, height: u32) -> Option<Vec<u8>> {
        if self.video.is_null() || width == 0 || height == 0 || width > 4096 || height > 4096 {
            return None;
        }
        if unsafe { (self.api.update)(self.video) } & 1 == 0 && self.last_size == (width, height) {
            return None;
        }
        let mut size = [width as i32, height as i32];
        let mut stride = width as usize * 4;
        let mut frame = vec![0u32; width as usize * height as usize];
        let mut block = 0i32;
        let mut params = [
            Param::pointer(17, &mut size),
            Param::string(18, c"rgb0"),
            Param::pointer(19, &mut stride),
            Param {
                kind: 20,
                data: frame.as_mut_ptr().cast(),
            },
            Param::pointer(12, &mut block),
            Param::end(),
        ];
        if unsafe { (self.api.render)(self.video, params.as_mut_ptr()) } < 0 {
            return None;
        }
        self.last_size = (width, height);
        let mut rgba = Vec::with_capacity(frame.len() * 4);
        for pixel in frame {
            let [r, g, b, _] = pixel.to_ne_bytes();
            rgba.extend_from_slice(&[r, g, b, 255]);
        }
        Some(rgba)
    }
}
impl Drop for Player {
    fn drop(&mut self) {
        self.source.request.cancel();
        unsafe {
            if !self.video.is_null() {
                (self.api.render_free)(self.video);
            }
            (self.api.destroy)(self.ctx);
        }
    }
}
