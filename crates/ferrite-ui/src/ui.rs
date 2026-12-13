//! Immediate-mode UI: the app describes its whole screen every frame, and
//! widgets return what happened to them (clicked, changed).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Instant;

use tiny_skia::PixmapMut;

use crate::canvas::{self, FontWeight, Rect, TextEngine};
use crate::theme::{Color, Theme};

pub type Id = u64;

pub fn id(s: &str) -> Id {
    let mut h = DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    Backspace,
    Delete,
    Enter,
    Tab,
    ShiftTab,
    Escape,
    Up,
    Down,
}

/// Input gathered since the last frame.
#[derive(Clone, Debug, Default)]
pub struct Input {
    /// Pointer position in window coordinates, if it is over the window.
    pub pointer: Option<(f32, f32)>,
    /// Primary button is held.
    pub down: bool,
    /// Primary button went down this frame.
    pub pressed: bool,
    /// Primary button went up this frame.
    pub released: bool,
    /// Text typed this frame.
    pub text: String,
    pub keys: Vec<Key>,
    /// Vertical scroll in pixels (positive = down).
    pub scroll: f32,
}

impl Input {
    /// Something happened this frame that the app may have reacted to.
    pub fn has_events(&self) -> bool {
        self.pressed
            || self.released
            || !self.text.is_empty()
            || !self.keys.is_empty()
            || self.scroll != 0.0
    }

    /// Forget per-frame events, keep pointer position and button state.
    pub fn end_frame(&mut self) {
        self.pressed = false;
        self.released = false;
        self.text.clear();
        self.keys.clear();
        self.scroll = 0.0;
    }
}

/// State the UI keeps between frames.
#[derive(Default)]
pub struct UiMemory {
    /// Widget the pointer went down on.
    active: Option<Id>,
    /// Widget with keyboard focus.
    pub focus: Option<Id>,
    /// Focusable widgets in this frame's order, for Tab.
    focus_order: Vec<Id>,
    prev_focus_order: Vec<Id>,
    /// Set by widgets that animate (caret, spinner).
    pub animating: bool,
    start: Option<Instant>,
}

impl UiMemory {
    fn seconds(&mut self) -> f32 {
        self.start
            .get_or_insert_with(Instant::now)
            .elapsed()
            .as_secs_f32()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    Primary,
    Secondary,
    Danger,
}

pub struct Ui<'a, 'p> {
    pub pix: &'a mut PixmapMut<'p>,
    pub text: &'a mut TextEngine,
    pub input: &'a Input,
    pub mem: &'a mut UiMemory,
    pub theme: &'a Theme,
    /// Area widgets are laid out in, top to bottom.
    pub area: Rect,
    /// Next free y position inside `area`.
    pub cursor: f32,
}

impl<'a, 'p> Ui<'a, 'p> {
    pub fn new(
        pix: &'a mut PixmapMut<'p>,
        text: &'a mut TextEngine,
        input: &'a Input,
        mem: &'a mut UiMemory,
        theme: &'a Theme,
    ) -> Self {
        let area = Rect::new(0.0, 0.0, pix.width() as f32, pix.height() as f32);
        mem.prev_focus_order = std::mem::take(&mut mem.focus_order);
        mem.animating = false;
        // Tab / Shift-Tab move focus using last frame's order.
        let mut ui = Self {
            pix,
            text,
            input,
            mem,
            theme,
            area,
            cursor: area.y,
        };
        for key in &ui.input.keys {
            match key {
                Key::Tab => ui.move_focus(1),
                Key::ShiftTab => ui.move_focus(-1),
                _ => {}
            }
        }
        if ui.input.pressed {
            // Clicking anywhere drops focus; a text field clicked this frame takes it back.
            ui.mem.focus = None;
        }
        ui
    }

    fn move_focus(&mut self, dir: i32) {
        let order = &self.mem.prev_focus_order;
        if order.is_empty() {
            return;
        }
        let next = match self
            .mem
            .focus
            .and_then(|f| order.iter().position(|&o| o == f))
        {
            Some(i) => (i as i32 + dir).rem_euclid(order.len() as i32) as usize,
            None if dir > 0 => 0,
            None => order.len() - 1,
        };
        self.mem.focus = Some(order[next]);
    }

    pub fn width(&self) -> f32 {
        self.area.w
    }

    /// Lay out `f` inside `rect`, then restore the current layout.
    pub fn scope<R>(&mut self, rect: Rect, f: impl FnOnce(&mut Ui<'a, 'p>) -> R) -> R {
        let (area, cursor) = (self.area, self.cursor);
        self.area = rect;
        self.cursor = rect.y;
        let r = f(self);
        self.area = area;
        self.cursor = cursor;
        r
    }

    /// Take the next `h` pixels of the layout.
    pub fn allocate(&mut self, h: f32) -> Rect {
        let r = Rect::new(self.area.x, self.cursor, self.area.w, h);
        self.cursor += h;
        r
    }

    pub fn space(&mut self, h: f32) {
        self.cursor += h;
    }

    fn hovered(&self, r: Rect) -> bool {
        self.input.pointer.is_some_and(|p| r.contains(p))
    }

    /// Generic click behaviour: press inside, release inside.
    fn interact(&mut self, wid: Id, r: Rect) -> (bool, bool) {
        let hovered = self.hovered(r);
        if self.input.pressed && hovered {
            self.mem.active = Some(wid);
        }
        let mut clicked = false;
        if self.input.released && self.mem.active == Some(wid) {
            clicked = hovered;
            self.mem.active = None;
        }
        (hovered, clicked)
    }

    // ---------- painting helpers ----------

    pub fn fill(&mut self, r: Rect, radius: f32, color: Color) {
        canvas::fill_rect(self.pix, r, radius, color);
    }

    pub fn stroke(&mut self, r: Rect, radius: f32, width: f32, color: Color) {
        canvas::stroke_rect(self.pix, r, radius, width, color);
    }

    pub fn draw_text(
        &mut self,
        text: &str,
        x: f32,
        y: f32,
        size: f32,
        weight: FontWeight,
        color: Color,
    ) {
        self.text
            .draw(self.pix, text, x, y, size, weight, color, None);
    }

    pub fn measure(&mut self, text: &str, size: f32, weight: FontWeight) -> (f32, f32) {
        self.text.measure(text, size, weight, None)
    }

    pub fn image(&mut self, img: &crate::icons::Image, r: Rect) {
        canvas::draw_image(self.pix, img, r);
    }

    /// Stand-in icon: a coloured rounded square with the name's first letter.
    pub fn letter_tile(&mut self, name: &str, r: Rect) {
        const COLORS: [u32; 6] = [0xd9631e, 0x5f8fbf, 0x5fae6a, 0xb0679f, 0xc9a23e, 0x4fa3a0];
        let c = Color::hex(COLORS[(id(name) % COLORS.len() as u64) as usize]);
        self.fill(r, r.w * 0.22, c);
        let letter: String = name
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_else(|| "?".into());
        let size = r.h * 0.52;
        let (tw, th) = self.measure(&letter, size, FontWeight::Bold);
        let fg = self.theme.on_accent;
        self.draw_text(
            &letter,
            r.x + (r.w - tw) / 2.0,
            r.y + (r.h - th) / 2.0,
            size,
            FontWeight::Bold,
            fg,
        );
    }

    pub fn logo(&mut self, cx: f32, cy: f32, size: f32) {
        let t = self.theme;
        canvas::draw_logo(self.pix, cx, cy, size, t.accent, t.bg);
    }

    // ---------- text ----------

    fn text_block(&mut self, text: &str, size: f32, weight: FontWeight, color: Color) {
        let w = self.area.w;
        let (_, h) = self.text.measure(text, size, weight, Some(w));
        let r = self.allocate(h);
        self.text
            .draw(self.pix, text, r.x, r.y, size, weight, color, Some(w));
    }

    pub fn title(&mut self, text: &str) {
        let (s, c) = (self.theme.title, self.theme.text);
        self.text_block(text, s, FontWeight::Bold, c);
    }

    pub fn heading(&mut self, text: &str) {
        let (s, c) = (self.theme.heading, self.theme.text);
        self.text_block(text, s, FontWeight::Bold, c);
    }

    pub fn label(&mut self, text: &str) {
        let (s, c) = (self.theme.body, self.theme.text);
        self.text_block(text, s, FontWeight::Regular, c);
    }

    pub fn dim(&mut self, text: &str) {
        let (s, c) = (self.theme.body, self.theme.text_dim);
        self.text_block(text, s, FontWeight::Regular, c);
    }

    pub fn small(&mut self, text: &str, color: Color) {
        let s = self.theme.small;
        self.text_block(text, s, FontWeight::Regular, color);
    }

    // ---------- widgets ----------

    /// A button at an explicit position. Returns true when clicked (or
    /// activated with Enter while focused).
    pub fn button_at(&mut self, label: &str, r: Rect, kind: ButtonKind, enabled: bool) -> bool {
        let wid = id(label);
        let (hovered, mut clicked) = self.interact(wid, r);
        let t = self.theme;
        let (base, hover, fg) = match kind {
            ButtonKind::Primary => (t.accent, t.accent_hover, t.on_accent),
            ButtonKind::Danger => (t.danger, t.danger_hover, t.on_accent),
            ButtonKind::Secondary => (t.surface, t.surface_hover, t.text),
        };
        let (bg, fg) = if !enabled {
            (base.mix(t.bg, 0.6), fg.mix(t.bg, 0.5))
        } else if hovered {
            (hover, fg)
        } else {
            (base, fg)
        };
        self.fill(r, t.radius, bg);
        if kind == ButtonKind::Secondary {
            self.stroke(r, t.radius, 1.0, t.border);
        }
        let (tw, th) = self.measure(label, t.body, FontWeight::Medium);
        self.draw_text(
            label,
            r.x + (r.w - tw) / 2.0,
            r.y + (r.h - th) / 2.0,
            t.body,
            FontWeight::Medium,
            fg,
        );
        if !enabled {
            clicked = false;
        }
        clicked
    }

    /// Natural width of a button with this label.
    pub fn button_width(&mut self, label: &str) -> f32 {
        let s = self.theme.body;
        (self.measure(label, s, FontWeight::Medium).0 + 48.0).max(120.0)
    }

    /// A labelled single-line text field. Returns true if the value changed.
    pub fn text_field(
        &mut self,
        label: &str,
        value: &mut String,
        placeholder: &str,
        secret: bool,
    ) -> bool {
        let t = self.theme;
        let wid = id(label);
        self.mem.focus_order.push(wid);
        let (_, lh) = self.measure(label, t.small, FontWeight::Medium);
        let lr = self.allocate(lh + 6.0);
        self.draw_text(label, lr.x, lr.y, t.small, FontWeight::Medium, t.text_dim);
        let r = self.allocate(44.0);
        let hovered = self.hovered(r);
        if self.input.pressed && hovered {
            self.mem.focus = Some(wid);
        }
        let focused = self.mem.focus == Some(wid);
        let mut changed = false;
        if focused {
            for ch in self.input.text.chars() {
                if !ch.is_control() {
                    value.push(ch);
                    changed = true;
                }
            }
            for key in &self.input.keys {
                if *key == Key::Backspace && value.pop().is_some() {
                    changed = true;
                }
            }
        }
        self.fill(
            r,
            t.radius,
            if hovered || focused {
                t.surface_hover
            } else {
                t.surface
            },
        );
        self.stroke(
            r,
            t.radius,
            if focused { 2.0 } else { 1.0 },
            if focused { t.accent } else { t.border },
        );
        let shown: String = if secret {
            "•".repeat(value.chars().count())
        } else {
            value.clone()
        };
        let (text, color) = if shown.is_empty() {
            (placeholder.to_string(), t.text_dim.mix(t.bg, 0.3))
        } else {
            (shown, t.text)
        };
        let (tw, th) = self.measure(&text, t.body, FontWeight::Regular);
        let ty = r.y + (r.h - th) / 2.0;
        self.draw_text(&text, r.x + 14.0, ty, t.body, FontWeight::Regular, color);
        if focused {
            self.mem.animating = true;
            let blink = ((self.mem.seconds() * 2.0) as u32).is_multiple_of(2);
            if blink {
                let cx = r.x + 14.0 + if value.is_empty() { 0.0 } else { tw } + 1.0;
                self.fill(Rect::new(cx, r.y + 11.0, 2.0, r.h - 22.0), 1.0, t.accent);
            }
        }
        self.space(t.spacing);
        changed
    }

    /// A selectable row with a title and a detail line. Returns true when clicked.
    pub fn list_row(&mut self, key: &str, title: &str, detail: &str, selected: bool) -> bool {
        let t = self.theme;
        let r = self.allocate(64.0);
        let (hovered, clicked) = self.interact(id(key), r);
        let bg = if selected {
            t.accent.mix(t.surface, 0.82)
        } else if hovered {
            t.surface_hover
        } else {
            t.surface
        };
        self.fill(r, t.radius, bg);
        self.stroke(
            r,
            t.radius,
            if selected { 2.0 } else { 1.0 },
            if selected { t.accent } else { t.border },
        );
        // Radio dot
        let (cx, cy) = (r.x + 26.0, r.y + r.h / 2.0);
        canvas::fill_circle(
            self.pix,
            cx,
            cy,
            9.0,
            if selected { t.accent } else { t.border },
        );
        canvas::fill_circle(
            self.pix,
            cx,
            cy,
            if selected { 4.0 } else { 7.5 },
            if selected { t.on_accent } else { bg },
        );
        self.draw_text(
            title,
            r.x + 50.0,
            r.y + 12.0,
            t.body,
            FontWeight::Medium,
            t.text,
        );
        self.draw_text(
            detail,
            r.x + 50.0,
            r.y + 35.0,
            t.small,
            FontWeight::Regular,
            t.text_dim,
        );
        self.space(8.0);
        clicked
    }

    /// Progress bar. `fraction` None draws an indeterminate sweep.
    pub fn progress(&mut self, fraction: Option<f32>) {
        let t = self.theme;
        let r = self.allocate(10.0);
        self.fill(r, 5.0, t.surface_hover);
        match fraction {
            Some(f) => {
                let w = (r.w * f.clamp(0.0, 1.0)).max(10.0);
                self.fill(Rect::new(r.x, r.y, w, r.h), 5.0, t.accent);
            }
            None => {
                self.mem.animating = true;
                let s = self.mem.seconds();
                let seg = r.w * 0.25;
                let x = r.x + ((s * 0.6).fract() * (r.w + seg)) - seg;
                let x0 = x.max(r.x);
                let x1 = (x + seg).min(r.right());
                if x1 > x0 {
                    self.fill(Rect::new(x0, r.y, x1 - x0, r.h), 5.0, t.accent);
                }
            }
        }
        self.space(t.spacing);
    }

    /// A step marker: done (check), current (filled), or upcoming (ring).
    pub fn step(&mut self, label: &str, state: StepState) {
        let t = self.theme;
        let r = self.allocate(34.0);
        let (cx, cy) = (r.x + 12.0, r.y + 14.0);
        match state {
            StepState::Done => {
                canvas::fill_circle(self.pix, cx, cy, 10.0, t.success);
                canvas::stroke_polyline(
                    self.pix,
                    &[(cx - 4.5, cy), (cx - 1.0, cy + 3.5), (cx + 5.0, cy - 3.5)],
                    2.2,
                    t.bg,
                );
            }
            StepState::Current => {
                canvas::fill_circle(self.pix, cx, cy, 10.0, t.accent);
                canvas::fill_circle(self.pix, cx, cy, 4.0, t.on_accent);
            }
            StepState::Todo => {
                canvas::fill_circle(self.pix, cx, cy, 10.0, t.border);
                canvas::fill_circle(self.pix, cx, cy, 8.0, t.bg);
            }
            StepState::Failed => {
                canvas::fill_circle(self.pix, cx, cy, 10.0, t.danger);
                canvas::stroke_polyline(
                    self.pix,
                    &[(cx - 4.0, cy - 4.0), (cx + 4.0, cy + 4.0)],
                    2.2,
                    t.on_accent,
                );
                canvas::stroke_polyline(
                    self.pix,
                    &[(cx + 4.0, cy - 4.0), (cx - 4.0, cy + 4.0)],
                    2.2,
                    t.on_accent,
                );
            }
        }
        let color = if state == StepState::Todo {
            t.text_dim
        } else {
            t.text
        };
        let weight = if state == StepState::Current {
            FontWeight::Medium
        } else {
            FontWeight::Regular
        };
        self.draw_text(label, r.x + 34.0, r.y + 4.0, t.body, weight, color);
    }

    /// A tinted callout box with text.
    pub fn callout(&mut self, text: &str, color: Color) {
        let t = self.theme;
        let w = self.area.w;
        let (_, h) = self
            .text
            .measure(text, t.body, FontWeight::Regular, Some(w - 36.0));
        let r = self.allocate(h + 28.0);
        self.fill(r, t.radius, color.mix(t.bg, 0.85));
        self.fill(Rect::new(r.x, r.y, 4.0, r.h), 2.0, color);
        self.text.draw(
            self.pix,
            text,
            r.x + 20.0,
            r.y + 14.0,
            t.body,
            FontWeight::Regular,
            t.text,
            Some(w - 36.0),
        );
        self.space(t.spacing);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Done,
    Current,
    Todo,
    Failed,
}
