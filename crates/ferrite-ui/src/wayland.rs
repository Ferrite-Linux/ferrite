//! Wayland window backend (xdg-shell + wl_shm) on smithay-client-toolkit.

use std::io::{Read, Write};
use std::time::{Duration, Instant};

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    data_device_manager::{
        DataDeviceManagerState, WritePipe,
        data_device::{DataDevice, DataDeviceHandler},
        data_offer::{DataOfferHandler, DragOffer},
        data_source::{CopyPasteSource, DataSourceHandler},
    },
    delegate_registry,
    dispatch2::Dispatch2,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            EventLoop, LoopHandle,
            timer::{TimeoutAction, Timer},
        },
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, Proxy, QueueHandle,
            globals::registry_queue_init,
            protocol::{
                wl_data_device::WlDataDevice, wl_data_device_manager::DndAction,
                wl_data_source::WlDataSource, wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm,
                wl_surface, wl_touch,
            },
        },
        protocols::wp::{
            cursor_shape::v1::client::wp_cursor_shape_device_v1::{Shape, WpCursorShapeDeviceV1},
            text_input::zv3::client::{
                zwp_text_input_manager_v3::ZwpTextInputManagerV3,
                zwp_text_input_v3::{self, ZwpTextInputV3},
            },
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{
            PointerEvent, PointerEventKind, PointerHandler, cursor_shape::CursorShapeManager,
        },
        touch::TouchHandler,
    },
    shell::{
        WaylandSurface,
        xdg::{
            XdgShell,
            window::{Window, WindowConfigure, WindowDecorations, WindowHandler},
        },
    },
    shm::{
        Shm, ShmHandler,
        slot::{Buffer, SlotPool},
    },
};

use crate::canvas::Rect;
use crate::motion::Wheel;
use crate::ui::{Clip, Mods, Pasted};
use crate::{
    App, CursorIcon, Input, Key, TextEngine, Theme, Touch, UiMemory, WindowOptions, draw_frame,
};

const BTN_LEFT: u32 = 0x110;
const BTN_RIGHT: u32 = 0x111;
const BTN_MIDDLE: u32 = 0x112;

const TEXT_MIMES: &[&str] = &[
    "text/plain;charset=utf-8",
    "UTF8_STRING",
    "text/plain",
    "STRING",
    "TEXT",
];
const URI_MIME: &str = "text/uri-list";
const GNOME_FILES: &str = "x-special/gnome-copied-files";

/// What we offer on the clipboard while we own it.
struct Offer {
    source: CopyPasteSource,
    clip: Clip,
}

struct State {
    registry_state: RegistryState,
    seat_state: SeatState,
    output_state: OutputState,
    shm: Shm,
    pool: SlotPool,
    buffer: Option<Buffer>,
    window: Window,
    width: u32,
    height: u32,
    configured: bool,
    exit: bool,
    dirty: bool,
    frame_pending: bool,
    keyboard: Option<wl_keyboard::WlKeyboard>,
    pointer: Option<wl_pointer::WlPointer>,
    touchscreen: Option<wl_touch::WlTouch>,
    touch: Touch,
    /// Names the pointer we want to the compositor, which draws it.
    cursor_shapes: Option<CursorShapeManager>,
    cursor_device: Option<WpCursorShapeDeviceV1>,
    /// Serial of the pointer entering the window, while it's in there.
    entered: Option<u32>,
    /// The pointer asked for since it entered.
    shown_cursor: Option<CursorIcon>,
    modifiers: Modifiers,
    loop_handle: LoopHandle<'static, State>,
    data_devices: DataDeviceManagerState,
    data_device: Option<DataDevice>,
    offer: Option<Offer>,
    /// Serial of the last key or button press (needed to set the clipboard).
    serial: u32,
    /// Last left press: when and where, for double clicks.
    last_press: Option<(Instant, (f32, f32), u8)>,
    fullscreen: bool,
    /// The size the app last asked for (App::window_size).
    wanted_size: Option<(u32, u32)>,
    /// The size the compositor last sent, and whether the app has changed
    /// the window's size since: the compositor then repeats the old one.
    sent_size: Option<(u32, u32)>,
    resized_self: bool,
    /// Maximized or fullscreen: the compositor decides the size.
    size_fixed: bool,
    title: String,

    app: Box<dyn App>,
    input: Input,
    mem: UiMemory,
    text: TextEngine,
    theme: Theme,
    pixels: Vec<u8>,
    /// Buffer scale the compositor asked for (2 on HiDPI screens).
    scale: i32,
    /// Desktop settings, checked now and then for theme changes.
    desktop: ferrite_config::Config,
    desktop_stamp: Option<std::time::SystemTime>,
    desktop_check: Instant,
    /// The focused widget last read out.
    spoken: Option<crate::ui::Id>,
    wheel: Wheel,
    /// Tells the compositor about focused text fields (for its on-screen
    /// keyboard). Typing itself goes through the keyboard.
    text_inputs: Option<ZwpTextInputManagerV3>,
    text_input: Option<ZwpTextInputV3>,
    /// The compositor listens: our window has the keyboard.
    text_entered: bool,
    /// The caret the compositor knows.
    caret_told: Option<Rect>,
}

/// The theme the desktop settings ask for.
pub fn desktop_theme(cfg: &ferrite_config::Config) -> Theme {
    Theme::for_config(cfg)
}

/// Read `text` aloud (screen reader), dropping anything still being read.
pub fn speak(text: &str) {
    let _ = std::process::Command::new("spd-say")
        .args(["--cancel", "-N", "ferrite", "-e"])
        .stdin(std::process::Stdio::piped())
        .spawn()
        .and_then(|mut c| {
            if let Some(mut i) = c.stdin.take() {
                i.write_all(text.as_bytes())?;
            }
            std::thread::spawn(move || c.wait());
            Ok(())
        });
}

/// Windows may be made as small as the app asks for, else 480 × 360.
fn min_size(wanted: Option<(u32, u32)>) -> (u32, u32) {
    let (w, h) = wanted.unwrap_or((480, 360));
    (w.min(480), h.min(360))
}

pub fn run(app: Box<dyn App>, options: WindowOptions) -> Result<(), Box<dyn std::error::Error>> {
    let conn = Connection::connect_to_env()?;
    let (globals, event_queue) = registry_queue_init(&conn)?;
    let qh = event_queue.handle();
    let mut event_loop: EventLoop<State> = EventLoop::try_new()?;
    WaylandSource::new(conn.clone(), event_queue).insert(event_loop.handle())?;

    let compositor = CompositorState::bind(&globals, &qh)?;
    let xdg_shell = XdgShell::bind(&globals, &qh)?;
    let shm = Shm::bind(&globals, &qh)?;
    let data_devices = DataDeviceManagerState::bind(&globals, &qh)?;

    let surface = compositor.create_surface(&qh);
    // Ask for server-side decorations: ferrite-comp draws the titlebar.
    let decorations = if options.fullscreen {
        WindowDecorations::None
    } else {
        WindowDecorations::RequestServer
    };
    let window = xdg_shell.create_window(surface, decorations, &qh);
    window.set_title(options.title.clone());
    window.set_app_id(options.app_id.clone());
    let wanted_size = app.window_size();
    window.set_min_size(Some(min_size(wanted_size)));
    if options.fullscreen {
        window.set_fullscreen(None);
    }
    window.commit();

    let (w, h) = wanted_size.unwrap_or(options.size);
    let pool = SlotPool::new((w * h * 4) as usize, &shm)?;

    // Let the app report background progress.
    event_loop
        .handle()
        .insert_source(
            Timer::from_duration(Duration::from_millis(100)),
            |_, _, state: &mut State| {
                if state.app.poll() || state.mem.animating || state.app.wants_frames() {
                    state.dirty = true;
                }
                TimeoutAction::ToDuration(Duration::from_millis(100))
            },
        )
        .map_err(|e| e.error)?;

    let mut state = State {
        registry_state: RegistryState::new(&globals),
        seat_state: SeatState::new(&globals, &qh),
        output_state: OutputState::new(&globals, &qh),
        shm,
        pool,
        buffer: None,
        window,
        width: w,
        height: h,
        configured: false,
        exit: false,
        dirty: true,
        frame_pending: false,
        keyboard: None,
        pointer: None,
        touchscreen: None,
        touch: Touch::default(),
        cursor_shapes: CursorShapeManager::bind(&globals, &qh).ok(),
        cursor_device: None,
        entered: None,
        shown_cursor: None,
        modifiers: Modifiers::default(),
        loop_handle: event_loop.handle(),
        data_devices,
        data_device: None,
        offer: None,
        serial: 0,
        last_press: None,
        title: options.title.clone(),
        fullscreen: options.fullscreen,
        wanted_size,
        sent_size: None,
        resized_self: false,
        size_fixed: options.fullscreen,
        app,
        input: Input::default(),
        mem: UiMemory::default(),
        text: TextEngine::new(),
        theme: desktop_theme(&ferrite_config::Config::load()),
        pixels: Vec::new(),
        scale: 1,
        desktop: ferrite_config::Config::load(),
        desktop_stamp: ferrite_config::Config::stamp(),
        desktop_check: Instant::now(),
        spoken: None,
        wheel: Wheel::default(),
        text_inputs: globals.bind(&qh, 1..=1, TextInputData).ok(),
        text_input: None,
        text_entered: false,
        caret_told: None,
    };

    while !state.exit {
        event_loop.dispatch(Duration::from_millis(16), &mut state)?;
        if state.app.should_exit() {
            break;
        }
        if state.desktop_check.elapsed() >= Duration::from_secs(1) {
            state.desktop_check = Instant::now();
            let stamp = ferrite_config::Config::stamp();
            if stamp != state.desktop_stamp {
                state.desktop_stamp = stamp;
                state.desktop = ferrite_config::Config::load();
                state.dirty = true;
            }
        }
        if state.touch.tick(&mut state.input, Instant::now()) {
            state.dirty = true;
        }
        if state.configured && state.dirty && !state.frame_pending {
            state.draw(&qh);
        }
    }
    // Destroy the window now and tell the compositor, for programs that
    // keep running after it (the polkit agent opens one per request).
    drop(state);
    drop(event_loop);
    let _ = conn.flush();
    Ok(())
}

/// The pointers Ferrite's apps use, as the protocol names them.
fn shape(icon: CursorIcon) -> Shape {
    match icon {
        CursorIcon::Text => Shape::Text,
        CursorIcon::Pointer => Shape::Pointer,
        CursorIcon::Grab => Shape::Grab,
        CursorIcon::Grabbing => Shape::Grabbing,
        CursorIcon::EwResize => Shape::EwResize,
        CursorIcon::NsResize => Shape::NsResize,
        CursorIcon::Crosshair => Shape::Crosshair,
        CursorIcon::NotAllowed => Shape::NotAllowed,
        CursorIcon::Wait => Shape::Wait,
        CursorIcon::Progress => Shape::Progress,
        _ => Shape::Default,
    }
}

/// User data of the text input objects.
struct TextInputData;

impl Dispatch2<ZwpTextInputManagerV3, State> for TextInputData {
    fn event(
        &self,
        _: &mut State,
        _: &ZwpTextInputManagerV3,
        _: <ZwpTextInputManagerV3 as Proxy>::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
    }
}

impl Dispatch2<ZwpTextInputV3, State> for TextInputData {
    fn event(
        &self,
        state: &mut State,
        _: &ZwpTextInputV3,
        event: zwp_text_input_v3::Event,
        _: &Connection,
        _: &QueueHandle<State>,
    ) {
        match event {
            zwp_text_input_v3::Event::Enter { .. } => {
                state.text_entered = true;
                state.tell_caret();
            }
            zwp_text_input_v3::Event::Leave { .. } => {
                state.text_entered = false;
                state.caret_told = None;
            }
            _ => {}
        }
    }
}

impl State {
    /// Tell the compositor which text field has focus, if that changed.
    fn tell_caret(&mut self) {
        let Some(t) = self.text_input.as_ref().filter(|_| self.text_entered) else {
            return;
        };
        let caret = self.mem.caret;
        let pressed = std::mem::take(&mut self.mem.caret_pressed);
        if caret == self.caret_told && !pressed {
            return;
        }
        match caret {
            Some(r) => {
                // Said again for a tap in a field that has focus: the
                // keyboard may have been put away.
                if self.caret_told.is_none() || pressed {
                    t.enable();
                }
                t.set_cursor_rectangle(r.x as i32, r.y as i32, r.w as i32, r.h as i32);
            }
            None => t.disable(),
        }
        t.commit();
        self.caret_told = caret;
    }

    /// Ask for the pointer the last frame wanted, if it isn't shown yet.
    fn show_cursor(&mut self) {
        if let (Some(device), Some(serial)) = (&self.cursor_device, self.entered)
            && self.shown_cursor != Some(self.mem.cursor)
        {
            device.set_shape(serial, shape(self.mem.cursor));
            self.shown_cursor = Some(self.mem.cursor);
        }
    }

    fn draw(&mut self, qh: &QueueHandle<Self>) {
        let wanted = self.app.window_size();
        if wanted != self.wanted_size && !self.size_fixed {
            self.wanted_size = wanted;
            self.window.set_min_size(Some(min_size(wanted)));
            if let Some((w, h)) = wanted {
                (self.width, self.height) = (w, h);
                self.resized_self = true;
            }
        }
        let k = self.scale.max(1) as u32;
        let (w, h) = (self.width * k, self.height * k);
        let stride = w as i32 * 4;
        self.pixels.resize((w * h * 4) as usize, 0);
        crate::canvas::set_scale(k as f32);
        self.theme = desktop_theme(&self.desktop);
        self.mem.motion.still =
            self.desktop.accessibility.reduce_motion || !self.desktop.windows.animations;
        if self.wheel.busy() {
            self.input.scroll += if self.mem.motion.still {
                std::mem::take(&mut self.wheel).rest()
            } else {
                self.wheel.step()
            };
        }
        // Immediate mode: a frame that handles input may change state (a page,
        // a selection) after drawing it. Lay out once more with the events
        // consumed so what we show matches the new state.
        let had_events = self.input.has_events();
        if let Some(t) = self.app.theme() {
            self.theme = t;
        }
        draw_frame(
            self.app.as_mut(),
            &mut self.pixels,
            w,
            h,
            &mut self.text,
            &self.input,
            &mut self.mem,
            &self.theme,
        );
        self.input.end_frame();
        if had_events {
            if let Some(t) = self.app.theme() {
                self.theme = t;
            }
            draw_frame(
                self.app.as_mut(),
                &mut self.pixels,
                w,
                h,
                &mut self.text,
                &self.input,
                &mut self.mem,
                &self.theme,
            );
        }
        self.dirty =
            self.touch.frame_done(&mut self.input) || self.mem.motion.moving || self.wheel.busy();
        self.show_cursor();
        self.tell_caret();
        if self.desktop.accessibility.screen_reader && self.mem.focus != self.spoken {
            self.spoken = self.mem.focus;
            if let Some(label) = self.mem.focus.and_then(|f| self.mem.labels.get(&f)) {
                speak(label);
            }
        }
        if let Some(t) = self.app.title()
            && t != self.title
        {
            self.window.set_title(t.clone());
            self.title = t;
        }
        if let Some(f) = self.app.fullscreen()
            && f != self.fullscreen
        {
            if f {
                self.window.set_fullscreen(None);
            } else {
                self.window.unset_fullscreen();
            }
            self.fullscreen = f;
        }
        if let Some(clip) = self.mem.clipboard_out.take() {
            self.set_clipboard(clip, qh);
        }
        if std::mem::take(&mut self.mem.paste_request) {
            self.paste();
        }

        let needs_new = self
            .buffer
            .as_ref()
            .is_none_or(|b| b.height() != h as i32 || b.stride() != stride);
        if needs_new {
            self.buffer = None;
        }
        let pool = &mut self.pool;
        let buffer = self.buffer.get_or_insert_with(|| {
            pool.create_buffer(w as i32, h as i32, stride, wl_shm::Format::Argb8888)
                .expect("create buffer")
                .0
        });
        let canvas = match pool.canvas(buffer) {
            Some(c) => c,
            None => {
                // Compositor still holds it: use a second buffer.
                let (b2, c) = pool
                    .create_buffer(w as i32, h as i32, stride, wl_shm::Format::Argb8888)
                    .expect("create buffer");
                *buffer = b2;
                c
            }
        };
        // tiny-skia: premultiplied RGBA. wl_shm Argb8888: premultiplied BGRA in memory.
        for (dst, src) in canvas
            .as_chunks_mut::<4>()
            .0
            .iter_mut()
            .zip(self.pixels.as_chunks::<4>().0)
        {
            *dst = [src[2], src[1], src[0], src[3]];
        }
        let surface = self.window.wl_surface();
        surface.set_buffer_scale(k as i32);
        surface.damage_buffer(0, 0, w as i32, h as i32);
        surface.frame(qh, FrameCallbackData(surface.clone()));
        buffer.attach_to(surface).expect("attach buffer");
        self.window.commit();
        self.frame_pending = true;
    }
}

impl CompositorHandler for State {
    fn scale_factor_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        factor: i32,
    ) {
        if factor != self.scale && factor >= 1 {
            self.scale = factor;
            self.buffer = None;
            self.dirty = true;
        }
    }
    fn transform_changed(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: wl_output::Transform,
    ) {
    }
    fn frame(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_surface::WlSurface, _: u32) {
        self.frame_pending = false;
        if self.app.wants_frames() {
            // Playing video: draw again at the display's pace.
            self.app.poll();
            self.dirty = true;
        }
    }
    fn surface_enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
    fn surface_leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_surface::WlSurface,
        _: &wl_output::WlOutput,
    ) {
    }
}

impl OutputHandler for State {
    fn output_state(&mut self) -> &mut OutputState {
        &mut self.output_state
    }
    fn new_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn update_output(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
    fn output_destroyed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_output::WlOutput) {}
}

impl WindowHandler for State {
    fn request_close(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &Window) {
        if self.app.close_requested() {
            self.exit = true;
        }
        self.dirty = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &Window,
        configure: WindowConfigure,
        _: u32,
    ) {
        self.size_fixed = configure.is_maximized() || configure.is_fullscreen();
        if let (Some(w), Some(h)) = configure.new_size {
            let size = (w.get(), h.get());
            // A repeat of the size from before the app changed it isn't news.
            let repeat = self.resized_self && self.sent_size == Some(size);
            if self.size_fixed || !repeat {
                (self.width, self.height) = size;
                self.resized_self = false;
            }
            self.sent_size = Some(size);
        }
        self.configured = true;
        self.dirty = true;
        // A configure invalidates any pending frame callback ordering.
        self.frame_pending = false;
    }
}

impl SeatHandler for State {
    fn seat_state(&mut self) -> &mut SeatState {
        &mut self.seat_state
    }
    fn new_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
    fn new_capability(
        &mut self,
        _: &Connection,
        qh: &QueueHandle<Self>,
        seat: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if self.data_device.is_none() {
            self.data_device = Some(self.data_devices.get_data_device(qh, &seat));
        }
        if self.text_input.is_none() {
            self.text_input = self
                .text_inputs
                .as_ref()
                .map(|m| m.get_text_input(&seat, qh, TextInputData));
        }
        if capability == Capability::Keyboard && self.keyboard.is_none() {
            let repeat = Box::new(
                |state: &mut State, _: &wl_keyboard::WlKeyboard, event: KeyEvent| {
                    state.key(event);
                },
            );
            self.keyboard = self
                .seat_state
                .get_keyboard_with_repeat(qh, &seat, None, self.loop_handle.clone(), repeat)
                .ok();
        }
        if capability == Capability::Pointer && self.pointer.is_none() {
            self.pointer = self.seat_state.get_pointer(qh, &seat).ok();
            self.cursor_device = self
                .cursor_shapes
                .as_ref()
                .zip(self.pointer.as_ref())
                .map(|(m, p)| m.get_shape_device(p, qh));
        }
        if capability == Capability::Touch && self.touchscreen.is_none() {
            self.touchscreen = self.seat_state.get_touch(qh, &seat).ok();
        }
    }
    fn remove_capability(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: wl_seat::WlSeat,
        capability: Capability,
    ) {
        if capability == Capability::Keyboard
            && let Some(k) = self.keyboard.take()
        {
            k.release();
        }
        if capability == Capability::Pointer
            && let Some(p) = self.pointer.take()
        {
            if let Some(d) = self.cursor_device.take() {
                d.destroy();
            }
            self.entered = None;
            p.release();
        }
        if capability == Capability::Touch
            && let Some(t) = self.touchscreen.take()
        {
            self.touch.cancel(&mut self.input);
            self.dirty = true;
            t.release();
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl State {
    fn key(&mut self, event: KeyEvent) {
        let ctrl = self.modifiers.ctrl;
        let key = match event.keysym {
            Keysym::BackSpace => Some(Key::Backspace),
            Keysym::Delete | Keysym::KP_Delete => Some(Key::Delete),
            Keysym::Return | Keysym::KP_Enter => Some(Key::Enter),
            Keysym::ISO_Left_Tab => Some(Key::ShiftTab),
            Keysym::Tab if self.modifiers.shift => Some(Key::ShiftTab),
            Keysym::Tab => Some(Key::Tab),
            Keysym::Escape => Some(Key::Escape),
            Keysym::Up | Keysym::KP_Up => Some(Key::Up),
            Keysym::Down | Keysym::KP_Down => Some(Key::Down),
            Keysym::Left | Keysym::KP_Left => Some(Key::Left),
            Keysym::Right | Keysym::KP_Right => Some(Key::Right),
            Keysym::Home | Keysym::KP_Home => Some(Key::Home),
            Keysym::End | Keysym::KP_End => Some(Key::End),
            Keysym::Page_Up | Keysym::KP_Page_Up => Some(Key::PageUp),
            Keysym::Page_Down | Keysym::KP_Page_Down => Some(Key::PageDown),
            Keysym::F2 => Some(Key::F2),
            Keysym::F5 => Some(Key::F5),
            Keysym::F11 => Some(Key::F11),
            _ if ctrl => {
                // Ctrl+letter: the unshifted character of the key.
                let c = event
                    .keysym
                    .key_char()
                    .map(|c| c.to_ascii_lowercase())
                    .map(|c| match c {
                        '=' => '+',
                        '_' => '-',
                        c => c,
                    });
                c.map(Key::Ctrl)
            }
            _ => None,
        };
        match key {
            Some(Key::Ctrl('v')) => {
                self.input.keys.push(Key::Ctrl('v'));
                self.paste();
            }
            Some(k) => self.input.keys.push(k),
            None => {
                if !ctrl
                    && !self.modifiers.alt
                    && let Some(t) = event.utf8
                    && !t.chars().any(char::is_control)
                {
                    self.input.text.push_str(&t);
                }
            }
        }
        self.dirty = true;
    }

    fn set_clipboard(&mut self, clip: Clip, qh: &QueueHandle<Self>) {
        let Some(device) = &self.data_device else {
            return;
        };
        let mimes: Vec<&str> = match &clip {
            Clip::Text(_) => TEXT_MIMES.to_vec(),
            Clip::Files { .. } => {
                let mut m = vec![URI_MIME, GNOME_FILES];
                m.extend_from_slice(TEXT_MIMES);
                m
            }
        };
        let source = self.data_devices.create_copy_paste_source(qh, mimes);
        source.set_selection(device, self.serial);
        self.offer = Some(Offer { source, clip });
    }

    /// Fetch the clipboard; it arrives as `Input::paste` on a later frame.
    fn paste(&mut self) {
        // Our own selection: no round trip through the compositor.
        if let Some(o) = &self.offer {
            self.input.paste = Some(match &o.clip {
                Clip::Text(t) => Pasted {
                    text: Some(t.clone()),
                    ..Default::default()
                },
                Clip::Files { paths, cut } => Pasted {
                    text: Some(paths_text(paths)),
                    uris: paths.iter().map(|p| file_uri(p)).collect(),
                    cut: *cut,
                },
            });
            self.dirty = true;
            return;
        }
        let Some(offer) = self
            .data_device
            .as_ref()
            .and_then(|d| d.data().selection_offer())
        else {
            return;
        };
        let mimes = offer.with_mime_types(|m| m.to_vec());
        let text_mime = TEXT_MIMES
            .iter()
            .find(|t| mimes.iter().any(|m| m == *t))
            .map(|t| t.to_string());
        let want: Vec<String> = [
            mimes.iter().find(|m| *m == GNOME_FILES).cloned(),
            mimes.iter().find(|m| *m == URI_MIME).cloned(),
            text_mime,
        ]
        .into_iter()
        .flatten()
        .collect();
        // Read each wanted type on a thread (the source may be slow), then
        // hand the result to the loop.
        let mut pipes = Vec::new();
        for m in want {
            if let Ok(p) = offer.receive(m.clone()) {
                pipes.push((m, p));
            }
        }
        let (tx, rx) = smithay_client_toolkit::reexports::calloop::channel::channel::<Pasted>();
        std::thread::spawn(move || {
            let mut pasted = Pasted::default();
            for (mime, mut pipe) in pipes {
                let mut buf = Vec::new();
                let _ = pipe.read_to_end(&mut buf);
                let text = String::from_utf8_lossy(&buf).to_string();
                if mime == GNOME_FILES {
                    let mut lines = text.lines();
                    pasted.cut = lines.next() == Some("cut");
                    pasted.uris = lines.map(str::to_string).collect();
                } else if mime == URI_MIME {
                    if pasted.uris.is_empty() {
                        pasted.uris = text
                            .lines()
                            .filter(|l| !l.starts_with('#') && !l.trim().is_empty())
                            .map(|l| l.trim().to_string())
                            .collect();
                    }
                } else {
                    pasted.text = Some(text);
                }
            }
            let _ = tx.send(pasted);
        });
        let _ = self
            .loop_handle
            .insert_source(rx, |event, _, state: &mut State| {
                if let smithay_client_toolkit::reexports::calloop::channel::Event::Msg(p) = event {
                    state.input.paste = Some(p);
                    state.dirty = true;
                }
            });
    }
}

fn file_uri(p: &std::path::Path) -> String {
    let mut out = String::from("file://");
    for b in p.to_string_lossy().bytes() {
        if b.is_ascii_alphanumeric() || b"/-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

fn paths_text(paths: &[std::path::PathBuf]) -> String {
    paths
        .iter()
        .map(|p| p.to_string_lossy().to_string())
        .collect::<Vec<_>>()
        .join("\n")
}

impl DataDeviceHandler for State {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataDevice,
        _: f64,
        _: f64,
        _: &wl_surface::WlSurface,
    ) {
    }
    fn leave(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
    fn motion(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice, _: f64, _: f64) {}
    fn selection(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
    fn drop_performed(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataDevice) {}
}

impl DataOfferHandler for State {
    fn source_actions(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }
    fn selected_action(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &mut DragOffer,
        _: DndAction,
    ) {
    }
}

impl DataSourceHandler for State {
    fn accept_mime(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &WlDataSource,
        _: Option<String>,
    ) {
    }
    fn send_request(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        source: &WlDataSource,
        mime: String,
        pipe: WritePipe,
    ) {
        let Some(o) = self.offer.as_ref().filter(|o| o.source.inner() == source) else {
            return;
        };
        let data = match (&o.clip, mime.as_str()) {
            (Clip::Text(t), _) => t.clone(),
            (Clip::Files { paths, cut }, GNOME_FILES) => {
                let mut s = String::from(if *cut { "cut" } else { "copy" });
                for p in paths {
                    s.push('\n');
                    s.push_str(&file_uri(p));
                }
                s
            }
            (Clip::Files { paths, .. }, URI_MIME) => {
                paths.iter().map(|p| file_uri(p) + "\r\n").collect()
            }
            (Clip::Files { paths, .. }, _) => paths_text(paths),
        };
        // Write off the event loop so a slow reader can't stall us.
        let mut f = std::fs::File::from(std::os::fd::OwnedFd::from(pipe));
        std::thread::spawn(move || {
            let _ = f.write_all(data.as_bytes());
        });
    }
    fn cancelled(&mut self, _: &Connection, _: &QueueHandle<Self>, source: &WlDataSource) {
        if self
            .offer
            .as_ref()
            .is_some_and(|o| o.source.inner() == source)
        {
            self.offer = None;
        }
    }
    fn dnd_dropped(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}
    fn dnd_finished(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource) {}
    fn action(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &WlDataSource, _: DndAction) {}
}

impl KeyboardHandler for State {
    fn enter(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
        _: &[u32],
        _: &[Keysym],
    ) {
    }
    fn leave(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: &wl_surface::WlSurface,
        _: u32,
    ) {
    }
    fn press_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        serial: u32,
        event: KeyEvent,
    ) {
        self.serial = serial;
        self.key(event);
    }
    fn repeat_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        event: KeyEvent,
    ) {
        self.key(event);
    }
    fn release_key(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        _: KeyEvent,
    ) {
    }
    fn update_modifiers(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_keyboard::WlKeyboard,
        _: u32,
        modifiers: Modifiers,
        _: RawModifiers,
        _: u32,
    ) {
        self.modifiers = modifiers;
        self.input.mods = Mods {
            ctrl: modifiers.ctrl,
            shift: modifiers.shift,
            alt: modifiers.alt,
        };
    }
}

impl PointerHandler for State {
    fn pointer_frame(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_pointer::WlPointer,
        events: &[PointerEvent],
    ) {
        for event in events {
            if &event.surface != self.window.wl_surface() {
                continue;
            }
            let pos = (event.position.0 as f32, event.position.1 as f32);
            match event.kind {
                PointerEventKind::Enter { serial } => {
                    self.input.pointer = Some(pos);
                    self.entered = Some(serial);
                    self.shown_cursor = None;
                }
                PointerEventKind::Motion { .. } => self.input.pointer = Some(pos),
                PointerEventKind::Leave { .. } => {
                    self.input.pointer = None;
                    self.entered = None;
                }
                PointerEventKind::Press {
                    button: BTN_LEFT,
                    serial,
                    ..
                } => {
                    self.serial = serial;
                    self.input.pointer = Some(pos);
                    self.input.down = true;
                    self.input.pressed = true;
                    let n = match self.last_press {
                        Some((t, p, n))
                            if t.elapsed() < Duration::from_millis(400)
                                && (p.0 - pos.0).abs() < 5.0
                                && (p.1 - pos.1).abs() < 5.0 =>
                        {
                            n.saturating_add(1)
                        }
                        _ => 1,
                    };
                    self.last_press = Some((Instant::now(), pos, n));
                    self.input.clicks = n;
                }
                PointerEventKind::Press {
                    button: BTN_RIGHT,
                    serial,
                    ..
                } => {
                    self.serial = serial;
                    self.input.pointer = Some(pos);
                    self.input.secondary = true;
                }
                PointerEventKind::Press {
                    button: BTN_MIDDLE, ..
                } => {
                    self.input.pointer = Some(pos);
                    self.input.middle = true;
                }
                PointerEventKind::Release {
                    button: BTN_LEFT, ..
                } => {
                    self.input.down = false;
                    self.input.released = true;
                }
                PointerEventKind::Axis {
                    vertical,
                    horizontal,
                    source,
                    ..
                } => {
                    let by = vertical.absolute as f32;
                    // A wheel turns in steps. Zooming (Ctrl) wants them as
                    // they come, like the exact movement of a touchpad.
                    if source == Some(wl_pointer::AxisSource::Wheel) && !self.modifiers.ctrl {
                        self.wheel.turn(by);
                    } else {
                        self.input.scroll += by;
                    }
                    self.input.scroll_x += horizontal.absolute as f32;
                }
                _ => {}
            }
            self.dirty = true;
        }
    }
}

impl TouchHandler for State {
    fn down(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        serial: u32,
        _: u32,
        surface: wl_surface::WlSurface,
        id: i32,
        position: (f64, f64),
    ) {
        if &surface != self.window.wl_surface() {
            return;
        }
        self.serial = serial;
        let p = (position.0 as f32, position.1 as f32);
        self.touch.down(id, p, &mut self.input, Instant::now());
        self.dirty = true;
    }
    fn up(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        _: u32,
        _: u32,
        id: i32,
    ) {
        self.touch.up(id, &mut self.input, Instant::now());
        self.dirty = true;
    }
    fn motion(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        _: u32,
        id: i32,
        position: (f64, f64),
    ) {
        let p = (position.0 as f32, position.1 as f32);
        self.touch
            .motion(id, p, &mut self.input, &self.mem, Instant::now());
        self.dirty = true;
    }
    fn shape(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        _: i32,
        _: f64,
        _: f64,
    ) {
    }
    fn orientation(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &wl_touch::WlTouch,
        _: i32,
        _: f64,
    ) {
    }
    fn cancel(&mut self, _: &Connection, _: &QueueHandle<Self>, _: &wl_touch::WlTouch) {
        self.touch.cancel(&mut self.input);
        self.dirty = true;
    }
}

impl ShmHandler for State {
    fn shm_state(&mut self) -> &mut Shm {
        &mut self.shm
    }
}

delegate_registry!(State);

impl ProvidesRegistryState for State {
    fn registry(&mut self) -> &mut RegistryState {
        &mut self.registry_state
    }
    registry_handlers![OutputState, SeatState];
}

smithay_client_toolkit::delegate_dispatch2!(State);
