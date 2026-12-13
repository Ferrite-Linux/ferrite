//! Wayland window backend (xdg-shell + wl_shm) on smithay-client-toolkit.

use std::time::Duration;

use smithay_client_toolkit::{
    compositor::{CompositorHandler, CompositorState, FrameCallbackData},
    delegate_registry,
    output::{OutputHandler, OutputState},
    reexports::{
        calloop::{
            EventLoop, LoopHandle,
            timer::{TimeoutAction, Timer},
        },
        calloop_wayland_source::WaylandSource,
        client::{
            Connection, QueueHandle,
            globals::registry_queue_init,
            protocol::{wl_keyboard, wl_output, wl_pointer, wl_seat, wl_shm, wl_surface},
        },
    },
    registry::{ProvidesRegistryState, RegistryState},
    registry_handlers,
    seat::{
        Capability, SeatHandler, SeatState,
        keyboard::{KeyEvent, KeyboardHandler, Keysym, Modifiers, RawModifiers},
        pointer::{PointerEvent, PointerEventKind, PointerHandler},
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

use crate::{App, Input, Key, TextEngine, Theme, UiMemory, WindowOptions, draw_frame};

const BTN_LEFT: u32 = 0x110;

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
    modifiers: Modifiers,
    loop_handle: LoopHandle<'static, State>,

    app: Box<dyn App>,
    input: Input,
    mem: UiMemory,
    text: TextEngine,
    theme: Theme,
    pixels: Vec<u8>,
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
    window.set_min_size(Some((480, 360)));
    if options.fullscreen {
        window.set_fullscreen(None);
    }
    window.commit();

    let (w, h) = options.size;
    let pool = SlotPool::new((w * h * 4) as usize, &shm)?;

    // Let the app report background progress.
    event_loop
        .handle()
        .insert_source(
            Timer::from_duration(Duration::from_millis(100)),
            |_, _, state: &mut State| {
                if state.app.poll() || state.mem.animating {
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
        modifiers: Modifiers::default(),
        loop_handle: event_loop.handle(),
        app,
        input: Input::default(),
        mem: UiMemory::default(),
        text: TextEngine::new(),
        theme: Theme::default(),
        pixels: Vec::new(),
    };

    while !state.exit {
        event_loop.dispatch(Duration::from_millis(16), &mut state)?;
        if state.app.should_exit() {
            break;
        }
        if state.configured && state.dirty && !state.frame_pending {
            state.draw(&qh);
        }
    }
    Ok(())
}

impl State {
    fn draw(&mut self, qh: &QueueHandle<Self>) {
        let (w, h) = (self.width, self.height);
        let stride = w as i32 * 4;
        self.pixels.resize((w * h * 4) as usize, 0);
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
        self.dirty = false;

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
        _: i32,
    ) {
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
        self.exit = true;
    }

    fn configure(
        &mut self,
        _: &Connection,
        _: &QueueHandle<Self>,
        _: &Window,
        configure: WindowConfigure,
        _: u32,
    ) {
        if let (Some(w), Some(h)) = configure.new_size {
            self.width = w.get();
            self.height = h.get();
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
            p.release();
        }
    }
    fn remove_seat(&mut self, _: &Connection, _: &QueueHandle<Self>, _: wl_seat::WlSeat) {}
}

impl State {
    fn key(&mut self, event: KeyEvent) {
        let key = match event.keysym {
            Keysym::BackSpace => Some(Key::Backspace),
            Keysym::Delete => Some(Key::Delete),
            Keysym::Return | Keysym::KP_Enter => Some(Key::Enter),
            Keysym::ISO_Left_Tab => Some(Key::ShiftTab),
            Keysym::Tab if self.modifiers.shift => Some(Key::ShiftTab),
            Keysym::Tab => Some(Key::Tab),
            Keysym::Escape => Some(Key::Escape),
            Keysym::Up => Some(Key::Up),
            Keysym::Down => Some(Key::Down),
            _ => None,
        };
        match key {
            Some(k) => self.input.keys.push(k),
            None => {
                if !self.modifiers.ctrl
                    && !self.modifiers.alt
                    && let Some(t) = event.utf8
                {
                    self.input.text.push_str(&t);
                }
            }
        }
        self.dirty = true;
    }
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
        _: u32,
        event: KeyEvent,
    ) {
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
                PointerEventKind::Enter { .. } | PointerEventKind::Motion { .. } => {
                    self.input.pointer = Some(pos)
                }
                PointerEventKind::Leave { .. } => self.input.pointer = None,
                PointerEventKind::Press {
                    button: BTN_LEFT, ..
                } => {
                    self.input.pointer = Some(pos);
                    self.input.down = true;
                    self.input.pressed = true;
                }
                PointerEventKind::Release {
                    button: BTN_LEFT, ..
                } => {
                    self.input.down = false;
                    self.input.released = true;
                }
                PointerEventKind::Axis { vertical, .. } => {
                    self.input.scroll += vertical.absolute as f32
                }
                _ => {}
            }
            self.dirty = true;
        }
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
