//! A small binding to libmpv, opened with dlopen so the player starts (and
//! says what's missing) even without it. Video is drawn by mpv's software
//! renderer into our own pixel buffer.

use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

type Handle = *mut c_void;
type RenderCtx = *mut c_void;

#[repr(C)]
struct RenderParam {
    ty: c_int,
    data: *mut c_void,
}

#[repr(C)]
struct Event {
    event_id: c_int,
    error: c_int,
    reply_userdata: u64,
    data: *mut c_void,
}

const FORMAT_FLAG: c_int = 3;
const FORMAT_INT64: c_int = 4;
const FORMAT_DOUBLE: c_int = 5;

const PARAM_INVALID: c_int = 0;
const PARAM_API_TYPE: c_int = 1;
const PARAM_SW_SIZE: c_int = 17;
const PARAM_SW_FORMAT: c_int = 18;
const PARAM_SW_STRIDE: c_int = 19;
const PARAM_SW_POINTER: c_int = 20;

const EVENT_NONE: c_int = 0;
const EVENT_SHUTDOWN: c_int = 1;
const EVENT_END_FILE: c_int = 7;
const EVENT_FILE_LOADED: c_int = 8;

const UPDATE_FRAME: u64 = 1;

struct Api {
    _lib: libloading::Library,
    create: unsafe extern "C" fn() -> Handle,
    initialize: unsafe extern "C" fn(Handle) -> c_int,
    terminate_destroy: unsafe extern "C" fn(Handle),
    set_option_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    set_property_string: unsafe extern "C" fn(Handle, *const c_char, *const c_char) -> c_int,
    get_property: unsafe extern "C" fn(Handle, *const c_char, c_int, *mut c_void) -> c_int,
    get_property_string: unsafe extern "C" fn(Handle, *const c_char) -> *mut c_char,
    command: unsafe extern "C" fn(Handle, *const *const c_char) -> c_int,
    free: unsafe extern "C" fn(*mut c_void),
    wait_event: unsafe extern "C" fn(Handle, f64) -> *mut Event,
    error_string: unsafe extern "C" fn(c_int) -> *const c_char,
    render_create: unsafe extern "C" fn(*mut RenderCtx, Handle, *mut RenderParam) -> c_int,
    render_set_update_callback:
        unsafe extern "C" fn(RenderCtx, Option<unsafe extern "C" fn(*mut c_void)>, *mut c_void),
    render_update: unsafe extern "C" fn(RenderCtx) -> u64,
    render: unsafe extern "C" fn(RenderCtx, *mut RenderParam) -> c_int,
    render_free: unsafe extern "C" fn(RenderCtx),
}

impl Api {
    fn load() -> Result<Api, String> {
        let lib = ["libmpv.so.2", "libmpv.so.1", "libmpv.so"]
            .iter()
            .find_map(|n| unsafe { libloading::Library::new(n).ok() })
            .ok_or("Media needs libmpv (the mpv-libs package), which isn't installed. Osmium can install it.")?;
        unsafe {
            macro_rules! sym {
                ($name:literal) => {
                    *lib.get(concat!($name, "\0").as_bytes())
                        .map_err(|e| format!("libmpv is too old: {e}"))?
                };
            }
            Ok(Api {
                create: sym!("mpv_create"),
                initialize: sym!("mpv_initialize"),
                terminate_destroy: sym!("mpv_terminate_destroy"),
                set_option_string: sym!("mpv_set_option_string"),
                set_property_string: sym!("mpv_set_property_string"),
                get_property: sym!("mpv_get_property"),
                get_property_string: sym!("mpv_get_property_string"),
                command: sym!("mpv_command"),
                free: sym!("mpv_free"),
                wait_event: sym!("mpv_wait_event"),
                error_string: sym!("mpv_error_string"),
                render_create: sym!("mpv_render_context_create"),
                render_set_update_callback: sym!("mpv_render_context_set_update_callback"),
                render_update: sym!("mpv_render_context_update"),
                render: sym!("mpv_render_context_render"),
                render_free: sym!("mpv_render_context_free"),
                _lib: lib,
            })
        }
    }
}

pub enum Happened {
    Loaded,
    Ended { error: Option<String> },
}

pub struct Player {
    api: Api,
    h: Handle,
    ctx: RenderCtx,
    /// Set from mpv's thread when a new frame can be drawn.
    wake: Arc<AtomicBool>,
    _wake_ptr: *const AtomicBool,
}

unsafe extern "C" fn on_update(data: *mut c_void) {
    let flag = unsafe { &*(data as *const AtomicBool) };
    flag.store(true, Ordering::Release);
}

fn c(s: &str) -> CString {
    CString::new(s.replace('\0', "")).unwrap()
}

impl Player {
    pub fn new() -> Result<Player, String> {
        let api = Api::load()?;
        unsafe {
            let h = (api.create)();
            if h.is_null() {
                return Err("mpv couldn't start".into());
            }
            for (k, v) in [
                ("vo", "libmpv"),
                ("idle", "yes"),
                ("keep-open", "yes"),
                ("audio-display", "embedded-first"),
                ("input-default-bindings", "no"),
                ("osc", "no"),
                ("ytdl", "no"),
                ("terminal", "no"),
                ("hwdec", "no"),
            ] {
                (api.set_option_string)(h, c(k).as_ptr(), c(v).as_ptr());
            }
            if (api.initialize)(h) < 0 {
                (api.terminate_destroy)(h);
                return Err("mpv couldn't start".into());
            }
            let sw = c("sw");
            let mut params = [
                RenderParam {
                    ty: PARAM_API_TYPE,
                    data: sw.as_ptr() as *mut c_void,
                },
                RenderParam {
                    ty: PARAM_INVALID,
                    data: std::ptr::null_mut(),
                },
            ];
            let mut ctx: RenderCtx = std::ptr::null_mut();
            let r = (api.render_create)(&mut ctx, h, params.as_mut_ptr());
            if r < 0 {
                let msg = CStr::from_ptr((api.error_string)(r))
                    .to_string_lossy()
                    .to_string();
                (api.terminate_destroy)(h);
                return Err(format!("mpv can't draw video here: {msg}"));
            }
            let wake = Arc::new(AtomicBool::new(true));
            let ptr = Arc::as_ptr(&wake);
            (api.render_set_update_callback)(ctx, Some(on_update), ptr as *mut c_void);
            Ok(Player {
                api,
                h,
                ctx,
                wake,
                _wake_ptr: ptr,
            })
        }
    }

    pub fn command(&self, args: &[&str]) -> bool {
        let owned: Vec<CString> = args.iter().map(|a| c(a)).collect();
        let mut ptrs: Vec<*const c_char> = owned.iter().map(|a| a.as_ptr()).collect();
        ptrs.push(std::ptr::null());
        unsafe { (self.api.command)(self.h, ptrs.as_ptr()) >= 0 }
    }

    pub fn load(&self, path: &str) {
        self.command(&["loadfile", path, "replace"]);
        self.set("pause", "no");
    }

    pub fn set(&self, prop: &str, value: &str) {
        unsafe {
            (self.api.set_property_string)(self.h, c(prop).as_ptr(), c(value).as_ptr());
        }
    }

    pub fn double(&self, prop: &str) -> Option<f64> {
        let mut v = 0f64;
        let r = unsafe {
            (self.api.get_property)(
                self.h,
                c(prop).as_ptr(),
                FORMAT_DOUBLE,
                &mut v as *mut f64 as *mut c_void,
            )
        };
        (r >= 0).then_some(v)
    }

    pub fn int(&self, prop: &str) -> Option<i64> {
        let mut v = 0i64;
        let r = unsafe {
            (self.api.get_property)(
                self.h,
                c(prop).as_ptr(),
                FORMAT_INT64,
                &mut v as *mut i64 as *mut c_void,
            )
        };
        (r >= 0).then_some(v)
    }

    pub fn flag(&self, prop: &str) -> Option<bool> {
        let mut v: c_int = 0;
        let r = unsafe {
            (self.api.get_property)(
                self.h,
                c(prop).as_ptr(),
                FORMAT_FLAG,
                &mut v as *mut c_int as *mut c_void,
            )
        };
        (r >= 0).then_some(v != 0)
    }

    pub fn string(&self, prop: &str) -> Option<String> {
        unsafe {
            let p = (self.api.get_property_string)(self.h, c(prop).as_ptr());
            if p.is_null() {
                return None;
            }
            let s = CStr::from_ptr(p).to_string_lossy().to_string();
            (self.api.free)(p as *mut c_void);
            Some(s)
        }
    }

    /// Things that happened since last time (non-blocking).
    pub fn events(&self) -> Vec<Happened> {
        let mut out = Vec::new();
        loop {
            let ev = unsafe { &*(self.api.wait_event)(self.h, 0.0) };
            match ev.event_id {
                EVENT_NONE | EVENT_SHUTDOWN => break,
                EVENT_FILE_LOADED => out.push(Happened::Loaded),
                EVENT_END_FILE => {
                    // mpv_event_end_file { reason: int, error: int, ... }; reason 4 = error.
                    let (reason, err) = if ev.data.is_null() {
                        (0, 0)
                    } else {
                        unsafe {
                            let p = ev.data as *const c_int;
                            (*p, *p.add(1))
                        }
                    };
                    let error = (reason == 4).then(|| unsafe {
                        CStr::from_ptr((self.api.error_string)(err))
                            .to_string_lossy()
                            .to_string()
                    });
                    out.push(Happened::Ended { error });
                }
                _ => {}
            }
        }
        out
    }

    /// A new frame is ready to draw.
    pub fn frame_ready(&self) -> bool {
        if !self.wake.swap(false, Ordering::AcqRel) {
            return false;
        }
        unsafe { (self.api.render_update)(self.ctx) & UPDATE_FRAME != 0 }
    }

    /// Draw the current frame at `w`×`h` into straight RGBA (opaque).
    pub fn render(&self, w: i32, h: i32, out: &mut Vec<u8>) -> bool {
        if w <= 0 || h <= 0 {
            return false;
        }
        let stride = (w as usize) * 4;
        out.resize(stride * h as usize, 0);
        let mut size = [w as c_int, h as c_int];
        let fmt = c("rgb0");
        let mut stride_v: usize = stride;
        let mut params = [
            RenderParam {
                ty: PARAM_SW_SIZE,
                data: size.as_mut_ptr() as *mut c_void,
            },
            RenderParam {
                ty: PARAM_SW_FORMAT,
                data: fmt.as_ptr() as *mut c_void,
            },
            RenderParam {
                ty: PARAM_SW_STRIDE,
                data: &mut stride_v as *mut usize as *mut c_void,
            },
            RenderParam {
                ty: PARAM_SW_POINTER,
                data: out.as_mut_ptr() as *mut c_void,
            },
            RenderParam {
                ty: PARAM_INVALID,
                data: std::ptr::null_mut(),
            },
        ];
        let r = unsafe { (self.api.render)(self.ctx, params.as_mut_ptr()) };
        if r < 0 {
            return false;
        }
        for px in out.as_chunks_mut::<4>().0 {
            px[3] = 255;
        }
        true
    }
}

impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            (self.api.render_free)(self.ctx);
            (self.api.terminate_destroy)(self.h);
        }
    }
}
