//! Immediate-mode UI: the app describes its whole screen every frame, and
//! widgets return what happened to them (clicked, changed).

use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::time::Instant;

use tiny_skia::PixmapMut;

use crate::canvas::{self, FontWeight, Rect, TextEngine};
use crate::theme::{Color, Theme, elevation, radius, size, space, text};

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
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    F2,
    F5,
    F11,
    /// Ctrl plus a character (lowercase letters; also `+`, `-`, `0`, ...).
    Ctrl(char),
}

/// Modifier keys held right now.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
}

/// What another app (or this one) put on the clipboard, delivered after a
/// paste (Ctrl+V or [`Ui::request_paste`]).
#[derive(Clone, Debug, Default)]
pub struct Pasted {
    pub text: Option<String>,
    /// `file://` URIs (from a file manager's copy).
    pub uris: Vec<String>,
    /// The files were cut, not copied (move them on paste).
    pub cut: bool,
}

/// Something to put on the clipboard.
#[derive(Clone, Debug)]
pub enum Clip {
    Text(String),
    /// Files as absolute paths; `cut` marks a move.
    Files {
        paths: Vec<std::path::PathBuf>,
        cut: bool,
    },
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
    /// Horizontal scroll in pixels (positive = right).
    pub scroll_x: f32,
    /// Two fingers moved apart (more than 1) or together around `pointer`:
    /// zoom by this much.
    pub pinch: Option<f32>,
    pub mods: Mods,
    /// Secondary (right) button went down this frame.
    pub secondary: bool,
    /// Middle button went down this frame.
    pub middle: bool,
    /// With `pressed`: 1 for a single click, 2 for a double click, 3 ...
    pub clicks: u8,
    /// Clipboard contents arrived (after a paste).
    pub paste: Option<Pasted>,
}

impl Input {
    /// Something happened this frame that the app may have reacted to.
    pub fn has_events(&self) -> bool {
        self.pressed
            || self.released
            || !self.text.is_empty()
            || !self.keys.is_empty()
            || self.scroll != 0.0
            || self.scroll_x != 0.0
            || self.pinch.is_some()
            || self.secondary
            || self.middle
            || self.paste.is_some()
    }

    /// Ctrl+`c` was pressed this frame.
    pub fn ctrl(&self, c: char) -> bool {
        self.keys.contains(&Key::Ctrl(c))
    }

    pub fn key(&self, k: Key) -> bool {
        self.keys.contains(&k)
    }

    pub fn double_clicked(&self) -> bool {
        self.pressed && self.clicks >= 2
    }

    /// Forget per-frame events, keep pointer position and button state.
    pub fn end_frame(&mut self) {
        self.pressed = false;
        self.released = false;
        self.text.clear();
        self.keys.clear();
        self.scroll = 0.0;
        self.scroll_x = 0.0;
        self.pinch = None;
        self.secondary = false;
        self.middle = false;
        self.paste = None;
    }
}

/// State the UI keeps between frames.
#[derive(Default)]
pub struct UiMemory {
    /// Widget the pointer went down on.
    active: Option<Id>,
    /// Widget with keyboard focus.
    pub focus: Option<Id>,
    /// Text field whose whole value is selected (Ctrl+A).
    selected_all: Option<Id>,
    /// What focusable widgets are called, for the screen reader.
    pub labels: std::collections::HashMap<Id, String>,
    /// Focusable widgets in this frame's order, for Tab.
    focus_order: Vec<Id>,
    prev_focus_order: Vec<Id>,
    /// Set by widgets that animate (caret, spinner).
    pub animating: bool,
    start: Option<Instant>,
    /// Height each group had last frame, so its background can be drawn
    /// before its rows.
    pub(crate) group_heights: std::collections::HashMap<Id, f32>,
    /// The pointer to show: what it does where it is, as this frame drew it.
    pub cursor: crate::CursorIcon,
    /// Where a finger drags instead of scrolling (see touch.rs).
    pub(crate) touch_drags: Vec<(Rect, crate::Drag)>,
    /// Set by the app: put this on the clipboard (the backend takes it).
    pub clipboard_out: Option<Clip>,
    /// Set by the app: fetch the clipboard (arrives as `Input::paste`).
    pub paste_request: bool,
    /// Scroll offsets of scroll areas, by id.
    pub(crate) scrolls: std::collections::HashMap<Id, f32>,
    /// The open popup menu: its id and where it was opened.
    pub(crate) menu: Option<(Id, (f32, f32))>,
    /// An overlay (menu, dialog) was drawn last frame / is drawn this frame:
    /// the content under it ignores the pointer.
    pub(crate) overlay_prev: bool,
    /// What is on its way somewhere (see motion.rs).
    pub motion: crate::Motion,
    /// The caret of the text field being typed in, as this frame drew it.
    pub caret: Option<Rect>,
    /// That field was just clicked or tapped.
    pub caret_pressed: bool,
    pub(crate) overlay_now: bool,
}

impl UiMemory {
    pub(crate) fn seconds(&mut self) -> f32 {
        self.start
            .get_or_insert_with(Instant::now)
            .elapsed()
            .as_secs_f32()
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ButtonKind {
    /// The one main action of a screen.
    Primary,
    /// Other actions.
    Secondary,
    /// Destructive actions.
    Danger,
    /// Low-emphasis actions: no fill until hovered.
    Ghost,
}

/// The group being laid out: its rows share one rounded container.
#[derive(Clone, Copy)]
struct GroupCtx {
    top: f32,
    rows: usize,
    /// Last frame's height (0 the first time).
    height: f32,
}

/// Where a row went and how the pointer is treating it.
#[derive(Clone, Copy, Debug)]
pub struct Row {
    pub rect: Rect,
    pub hovered: bool,
    pub clicked: bool,
    /// Room on the right for a trailing control.
    pub trailing: Rect,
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
    group: Option<GroupCtx>,
    /// Mixed into widget ids, so the same label can appear in two groups.
    salt: Id,
    /// 0 for the window's content, 1 inside an overlay (menu, dialog).
    pub(crate) layer: u8,
}

impl<'a, 'p> Ui<'a, 'p> {
    pub fn new(
        pix: &'a mut PixmapMut<'p>,
        text: &'a mut TextEngine,
        input: &'a Input,
        mem: &'a mut UiMemory,
        theme: &'a Theme,
    ) -> Self {
        text.size_scale = theme.text_scale;
        let (lw, lh) = crate::canvas::logical_size(pix);
        let area = Rect::new(0.0, 0.0, lw, lh);
        mem.prev_focus_order = std::mem::take(&mut mem.focus_order);
        mem.animating = false;
        mem.cursor = Default::default();
        mem.touch_drags.clear();
        mem.motion.new_frame();
        mem.caret = None;
        mem.overlay_prev = std::mem::take(&mut mem.overlay_now);
        // Tab / Shift-Tab move focus using last frame's order.
        let mut ui = Self {
            pix,
            text,
            input,
            mem,
            theme,
            area,
            cursor: area.y,
            group: None,
            salt: 0,
            layer: 0,
        };
        for key in &ui.input.keys {
            match key {
                Key::Tab => ui.move_focus(1),
                Key::ShiftTab => ui.move_focus(-1),
                _ => {}
            }
        }
        if ui.input.pressed && !ui.mem.overlay_prev {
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
        // A widget outside the tab order (a text editor) keeps Tab for itself.
        if self.mem.focus.is_some_and(|f| !order.contains(&f)) {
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

    /// A widget's id from its key, unique within the current group.
    pub(crate) fn wid(&self, key: &str) -> Id {
        id(key) ^ self.salt.rotate_left(17)
    }

    pub(crate) fn hovered(&self, r: Rect) -> bool {
        if self.blocked() {
            return false;
        }
        self.input.pointer.is_some_and(|p| r.contains(p))
    }

    /// Generic click behaviour: press inside, release inside.
    pub(crate) fn interact(&mut self, wid: Id, r: Rect) -> (bool, bool) {
        // Covered by a dialog: leave the press alone. A button in the
        // dialog with the same label (so the same id, e.g. "Remove" on the
        // page and in "Remove it?") would otherwise lose its click here.
        if self.blocked() {
            return (false, false);
        }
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

    pub fn fill_corners(&mut self, r: Rect, radii: [f32; 4], color: Color) {
        canvas::fill_rect_corners(self.pix, r, radii, color);
    }

    pub fn shadow(&mut self, r: Rect, radius: f32, s: crate::theme::Shadow) {
        // Shadows on light surfaces are softer, or everything looks dirty.
        let s = if self.theme.dark {
            s
        } else {
            crate::theme::Shadow {
                alpha: s.alpha * 0.32,
                ..s
            }
        };
        canvas::shadow(self.pix, r, radius, s);
    }

    /// `text` shortened with an ellipsis to fit `max` pixels.
    pub fn fit(&mut self, text: &str, max: f32, size: f32, weight: FontWeight) -> String {
        if self.measure(text, size, weight).0 <= max {
            return text.to_string();
        }
        let mut chars: Vec<char> = text.chars().collect();
        while !chars.is_empty() {
            chars.pop();
            let s: String = chars.iter().collect::<String>().trim_end().to_string() + "…";
            if self.measure(&s, size, weight).0 <= max {
                return s;
            }
        }
        String::new()
    }

    /// Draw one line of text vertically centred in `r`, left-aligned at r.x
    /// (or right-aligned to r.right() if `right`), cut to fit.
    #[allow(clippy::too_many_arguments)]
    pub fn text_in(
        &mut self,
        text: &str,
        r: Rect,
        size: f32,
        weight: FontWeight,
        color: Color,
        right: bool,
    ) {
        let s = self.fit(text, r.w, size, weight);
        let (tw, th) = self.measure(&s, size, weight);
        let x = if right { r.right() - tw } else { r.x };
        self.draw_text(&s, x, r.y + (r.h - th) / 2.0, size, weight, color);
    }

    /// One line of text centred in `r` both ways, cut to fit.
    pub fn text_center(
        &mut self,
        text: &str,
        r: Rect,
        size: f32,
        weight: FontWeight,
        color: Color,
    ) {
        let s = self.fit(text, r.w, size, weight);
        let (tw, th) = self.measure(&s, size, weight);
        self.draw_text(
            &s,
            r.x + (r.w - tw) / 2.0,
            r.y + (r.h - th) / 2.0,
            size,
            weight,
            color,
        );
    }

    /// A line icon filling the square `r`.
    pub fn glyph(&mut self, g: crate::glyphs::Glyph, r: Rect, color: Color) {
        crate::glyphs::draw(self.pix, g, r, color);
    }

    pub fn image(&mut self, img: &crate::icons::Image, r: Rect) {
        canvas::draw_image(self.pix, img, r);
    }

    /// Draw `img` into `dst` turned `turns` quarter turns clockwise, clipped to `clip`.
    pub fn image_transformed(
        &mut self,
        img: &crate::icons::Image,
        dst: Rect,
        turns: u8,
        clip: Rect,
    ) {
        canvas::draw_image_in(self.pix, img, dst, turns, clip);
    }

    /// Stand-in icon: a coloured rounded square with the name's first letter.
    pub fn letter_tile(&mut self, name: &str, r: Rect) {
        // The name picks one of the mineral hues, drawn as a gradient.
        let (top, bottom) = crate::theme::Hue::for_name(name).gradient();
        let rad = r.w * 0.24;
        canvas::fill_rect_gradient(self.pix, r, rad, top, bottom);
        // Light from above: a faint top sheen.
        self.fill_corners(
            Rect::new(r.x, r.y, r.w, r.h * 0.5),
            [rad, rad, 0.0, 0.0],
            Color::hex(0xffffff).with_alpha(18),
        );
        let letter: String = name
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_else(|| "?".into());
        let size = (r.h * 0.5).round();
        let (tw, th) = self.measure(&letter, size, FontWeight::Semibold);
        self.draw_text(
            &letter,
            r.x + (r.w - tw) / 2.0,
            r.y + (r.h - th) / 2.0,
            size,
            FontWeight::Semibold,
            Color::hex(0xffffff),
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

    /// The page's title. Follow it with content; it leaves room below itself.
    pub fn title(&mut self, text: &str) {
        let c = self.theme.text;
        self.text_block(text, text::TITLE1, FontWeight::Semibold, c);
        self.space(space::XL);
    }

    /// A page title with a line of explanation under it.
    pub fn page_header(&mut self, title: &str, subtitle: &str) {
        let (c, d) = (self.theme.text, self.theme.text_dim);
        self.text_block(title, text::TITLE1, FontWeight::Semibold, c);
        if !subtitle.is_empty() {
            self.space(space::XS);
            self.text_block(subtitle, text::BODY, FontWeight::Regular, d);
        }
        self.space(space::XL);
    }

    /// A larger heading inside a page (use sparingly; prefer `section`).
    pub fn heading(&mut self, text: &str) {
        let c = self.theme.text;
        self.text_block(text, text::TITLE3, FontWeight::Semibold, c);
        self.space(space::S);
    }

    /// The small label above a group.
    pub fn section(&mut self, text: &str) {
        if self.cursor > self.area.y + 1.0 {
            self.space(space::S);
        }
        let c = self.theme.text_dim;
        let r = self.allocate(18.0);
        self.draw_text(
            text,
            r.x + space::XS,
            r.y,
            text::SMALL,
            FontWeight::Semibold,
            c,
        );
        self.space(space::S);
    }

    pub fn label(&mut self, text: &str) {
        let c = self.theme.text;
        self.text_block(text, text::BODY, FontWeight::Regular, c);
    }

    pub fn dim(&mut self, text: &str) {
        let c = self.theme.text_dim;
        self.text_block(text, text::BODY, FontWeight::Regular, c);
    }

    pub fn small(&mut self, text: &str, color: Color) {
        self.text_block(text, text::SMALL, FontWeight::Regular, color);
    }

    /// Explanation under a group or control.
    pub fn hint(&mut self, text: &str) {
        let c = self.theme.text_dim;
        let w = self.area.w - 2.0 * space::XS;
        let (_, h) = self
            .text
            .measure(text, text::SMALL, FontWeight::Regular, Some(w));
        let r = self.allocate(h);
        self.text.draw(
            self.pix,
            text,
            r.x + space::XS,
            r.y,
            text::SMALL,
            FontWeight::Regular,
            c,
            Some(w),
        );
        self.space(space::L);
    }

    // ---------- groups and rows ----------

    /// Rows drawn in `f` share one rounded container with hairlines between
    /// them. `key` must be unique on the screen.
    pub fn group<R>(&mut self, key: &str, f: impl FnOnce(&mut Ui<'a, 'p>) -> R) -> R {
        let gid = id(key);
        let t = self.theme;
        let top = self.cursor;
        let cached = self.mem.group_heights.get(&gid).copied().unwrap_or(0.0);
        let (x, w) = (self.area.x, self.area.w);
        if cached > 0.0 {
            self.fill(Rect::new(x, top, w, cached), radius::L, t.surface);
        }
        let prev = self.group.replace(GroupCtx {
            top,
            rows: 0,
            height: cached,
        });
        let prev_salt = std::mem::replace(&mut self.salt, gid);
        let out = f(self);
        self.salt = prev_salt;
        self.group = prev;
        let h = self.cursor - top;
        if (h - cached).abs() > 0.5 {
            self.mem.group_heights.insert(gid, h);
            self.mem.animating = true;
        }
        if h > 0.0 {
            self.stroke(Rect::new(x, top, w, h), radius::L, 1.0, t.border);
        }
        self.space(space::L);
        out
    }

    /// Take a row of height `h`: in a group this draws the hairline above it
    /// and works out which corners are rounded.
    fn row_geom(&mut self, h: f32) -> (Rect, [f32; 4]) {
        let r = self.allocate(h);
        let radii = match self.group.as_mut() {
            Some(g) => {
                let first = g.rows == 0;
                g.rows += 1;
                let last = g.height > 0.0 && (r.bottom() - (g.top + g.height)).abs() < 1.0;
                let (a, b) = (
                    if first { radius::L } else { 0.0 },
                    if last { radius::L } else { 0.0 },
                );
                [a, a, b, b]
            }
            None => [radius::M; 4],
        };
        (r, radii)
    }

    fn row_separator(&mut self, r: Rect) {
        if let Some(g) = self.group
            && g.rows > 1
        {
            let c = self.theme.separator;
            self.fill(
                Rect::new(r.x + space::L, r.y, r.w - 2.0 * space::L, 1.0),
                0.0,
                c,
            );
        }
    }

    /// Title and optional detail on the left of a row.
    fn row_text(&mut self, r: Rect, title: &str, detail: &str, color: Color, room: f32) {
        let t = self.theme;
        let x = r.x + space::L;
        if detail.is_empty() {
            self.text_in(
                title,
                Rect::new(x, r.y, room, r.h),
                text::BODY,
                FontWeight::Regular,
                color,
                false,
            );
        } else {
            let top = r.y + (r.h - 40.0) / 2.0;
            let tt = self.fit(title, room, text::BODY, FontWeight::Regular);
            self.draw_text(&tt, x, top, text::BODY, FontWeight::Regular, color);
            let dd = self.fit(detail, room, text::SMALL, FontWeight::Regular);
            self.draw_text(
                &dd,
                x,
                top + 21.0,
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
            );
        }
    }

    /// A clickable row with a title, an optional detail line, and room on the
    /// right (`Row::trailing`) for a control the caller draws.
    pub fn row(&mut self, key: &str, title: &str, detail: &str, trailing_w: f32) -> Row {
        let h = if detail.is_empty() {
            size::ROW
        } else {
            size::ROW_TALL
        };
        let (r, radii) = self.row_geom(h);
        let (hovered, clicked) = self.interact(self.wid(key), r);
        if hovered {
            let c = self.theme.surface_hover;
            self.fill_corners(r, radii, c);
        }
        self.row_separator(r);
        let room = r.w
            - 2.0 * space::L
            - if trailing_w > 0.0 {
                trailing_w + space::M
            } else {
                0.0
            };
        let c = self.theme.text;
        self.row_text(r, title, detail, c, room);
        let trailing = Rect::new(r.right() - space::L - trailing_w, r.y, trailing_w, r.h);
        Row {
            rect: r,
            hovered,
            clicked,
            trailing,
        }
    }

    /// Click behaviour for a custom-drawn control at `r`: (hovered, clicked).
    /// An overlay covers the content being drawn: it must ignore the pointer.
    pub fn blocked(&self) -> bool {
        self.layer == 0 && self.mem.overlay_prev
    }

    /// The pointer is over `r` (and nothing covers it).
    pub fn is_hovered(&self, r: Rect) -> bool {
        self.hovered(r)
    }

    pub fn interact_at(&mut self, key: &str, r: Rect) -> (bool, bool) {
        self.interact(self.wid(key), r)
    }

    /// A row with an on/off switch. Returns true when toggled.
    pub fn switch_row(&mut self, label: &str, detail: &str, value: &mut bool) -> bool {
        let row = self.row(label, label, detail, 40.0);
        if row.clicked {
            *value = !*value;
        }
        let p = self.glide(&format!("{label}#switch"), if *value { 1.0 } else { 0.0 });
        self.switch_part(row.trailing.center(40.0, 24.0), p, row.hovered);
        row.clicked
    }

    /// Just the switch graphic.
    pub fn switch(&mut self, sw: Rect, on: bool, hovered: bool) {
        self.switch_part(sw, if on { 1.0 } else { 0.0 }, hovered);
    }

    /// A switch `p` of the way from off to on.
    fn switch_part(&mut self, sw: Rect, p: f32, hovered: bool) {
        let t = self.theme;
        let track = if hovered { t.track_hover } else { t.track };
        if p < 1.0 {
            self.fill(sw, sw.h / 2.0, track);
        }
        if p > 0.0 {
            let (a, b) = if hovered {
                (t.accent_hover, t.accent_2.mix(Color::hex(0xffffff), 0.1))
            } else {
                (t.accent, t.accent_2)
            };
            let alpha = (p * 255.0) as u8;
            let (a, b) = (a.with_alpha(alpha), b.with_alpha(alpha));
            canvas::fill_rect_gradient_h(self.pix, sw, sw.h / 2.0, a, b);
        }
        let k = sw.h - 6.0;
        let kx = sw.x + 3.0 + p * (sw.w - 6.0 - k);
        let knob = Rect::new(kx, sw.y + 3.0, k, k);
        self.shadow(knob, k / 2.0, elevation::LOW);
        self.fill(knob, k / 2.0, Color::hex(0xffffff));
    }

    /// A row with a slider from `min` to `max` on the right. Returns true while it changes.
    pub fn slider_row(&mut self, label: &str, value: &mut f32, min: f32, max: f32) -> bool {
        let (r, _) = self.row_geom(size::ROW);
        self.row_separator(r);
        let c = self.theme.text;
        let tw = (r.w * 0.45).min(300.0);
        self.row_text(r, label, "", c, r.w - tw - 3.0 * space::L);
        let track = Rect::new(r.right() - space::L - tw, r.y + r.h / 2.0 - 2.0, tw, 4.0);
        self.slider(label, track, value, min, max)
    }

    /// A slider on the track `track`. Returns true while it changes.
    pub fn slider(&mut self, key: &str, track: Rect, value: &mut f32, min: f32, max: f32) -> bool {
        let t = self.theme;
        let hit = Rect::new(track.x - 10.0, track.y - 14.0, track.w + 20.0, 32.0);
        self.touch_drag(hit, crate::Drag::Sideways);
        let wid = self.wid(key);
        let hovered = self.hovered(hit);
        if self.input.pressed && hovered {
            self.mem.active = Some(wid);
        }
        let mut changed = false;
        let dragging = self.mem.active == Some(wid);
        if dragging {
            if let Some((px, _)) = self.input.pointer
                && (self.input.down || self.input.released)
            {
                let f = ((px - track.x) / track.w).clamp(0.0, 1.0);
                let v = min + f * (max - min);
                if (v - *value).abs() > f32::EPSILON {
                    *value = v;
                    changed = true;
                }
            }
            if self.input.released {
                self.mem.active = None;
            }
        }
        let f = ((*value - min) / (max - min)).clamp(0.0, 1.0);
        self.fill(track, 2.0, t.track);
        self.fill(
            Rect::new(track.x, track.y, track.w * f, track.h),
            2.0,
            t.accent,
        );
        let k = if hovered || dragging { 20.0 } else { 18.0 };
        let knob = Rect::new(
            track.x + track.w * f - k / 2.0,
            track.y + 2.0 - k / 2.0,
            k,
            k,
        );
        self.shadow(knob, k / 2.0, elevation::LOW);
        self.fill(knob, k / 2.0, Color::hex(0xffffff));
        changed
    }

    /// A row with a label and a value on the right. The value wraps if long.
    pub fn info_row(&mut self, label: &str, value: &str) {
        let t = self.theme;
        let vw = (self.area.w * 0.6).min(self.area.w - 200.0).max(120.0);
        let (_, vh) = self
            .text
            .measure(value, text::BODY, FontWeight::Regular, Some(vw));
        let h = size::ROW.max(vh + 2.0 * 14.0);
        let (r, _) = self.row_geom(h);
        self.row_separator(r);
        self.text_in(
            label,
            Rect::new(r.x + space::L, r.y, r.w - vw - 3.0 * space::L, size::ROW),
            text::BODY,
            FontWeight::Regular,
            t.text,
            false,
        );
        // Right-aligned when it fits on one line.
        let (one, _) = self.measure(value, text::BODY, FontWeight::Regular);
        let x = if one <= vw {
            r.right() - space::L - one
        } else {
            r.right() - space::L - vw
        };
        let y = if vh <= 22.0 {
            r.y + (size::ROW - vh) / 2.0
        } else {
            r.y + 14.0
        };
        self.text.draw(
            self.pix,
            value,
            x,
            y,
            text::BODY,
            FontWeight::Regular,
            t.text_dim,
            Some(vw),
        );
    }

    /// A selectable row (one of several choices): a check mark shows the
    /// selected one. Returns true when clicked.
    pub fn list_row(&mut self, key: &str, title: &str, detail: &str, selected: bool) -> bool {
        let row = self.row(key, title, detail, size::ICON);
        if selected {
            let c = self.theme.accent;
            let tr = row.trailing.center(size::ICON, size::ICON);
            check_mark(self.pix, tr, c);
        }
        row.clicked
    }

    /// A row with a label and a segmented control on the right.
    pub fn segmented_row(&mut self, label: &str, options: &[&str], selected: &mut usize) -> bool {
        let (r, _) = self.row_geom(size::ROW);
        self.row_separator(r);
        let mut w = 0.0;
        for o in options {
            w += self.measure(o, text::SMALL, FontWeight::Medium).0 + 2.0 * space::M + 2.0;
        }
        w += 4.0;
        let c = self.theme.text;
        self.row_text(r, label, "", c, r.w - w - 3.0 * space::L);
        let seg = Rect::new(r.right() - space::L - w, r.y + (r.h - 32.0) / 2.0, w, 32.0);
        self.segmented_at(label, seg, options, selected)
    }

    // ---------- controls ----------

    /// A button at an explicit position. Returns true when clicked.
    pub fn button_at(&mut self, label: &str, r: Rect, kind: ButtonKind, enabled: bool) -> bool {
        let wid = self.wid(label);
        let (hovered, mut clicked) = self.interact(wid, r);
        let pressed = hovered && self.input.down && self.mem.active == Some(wid);
        let t = self.theme;
        let (base, hover, fg) = match kind {
            ButtonKind::Primary => (t.accent, t.accent_hover, t.on_accent),
            ButtonKind::Danger => (t.danger, t.danger_hover, Color::hex(0xffffff)),
            ButtonKind::Secondary => (t.surface_hover, t.surface_active, t.text),
            ButtonKind::Ghost => (Color::TRANSPARENT, t.surface_hover, t.text),
        };
        let (bg, fg) = if !enabled {
            let b = if kind == ButtonKind::Ghost {
                Color::TRANSPARENT
            } else {
                t.surface_hover.mix(t.surface, 0.5)
            };
            (b, t.text_faint)
        } else if pressed {
            (hover.mix(Color::hex(0), 0.12), fg)
        } else if hovered {
            (hover, fg)
        } else {
            (base, fg)
        };
        if enabled && matches!(kind, ButtonKind::Primary | ButtonKind::Danger) {
            self.shadow(r, radius::M, elevation::LOW);
        }
        if enabled && kind == ButtonKind::Primary {
            // The accent fades into its warmer partner across the button.
            let (a, b) = if pressed {
                (
                    t.accent.mix(Color::hex(0), 0.12),
                    t.accent_2.mix(Color::hex(0), 0.12),
                )
            } else if hovered {
                (t.accent_hover, t.accent_2.mix(Color::hex(0xffffff), 0.12))
            } else {
                (t.accent, t.accent_2)
            };
            canvas::fill_rect_gradient_h(self.pix, r, radius::M, a, b);
        } else if bg.a > 0 {
            self.fill(r, radius::M, bg);
        }
        if enabled && matches!(kind, ButtonKind::Primary | ButtonKind::Danger) {
            // A faint highlight along the top edge gives the fill some body.
            self.fill_corners(
                Rect::new(r.x, r.y, r.w, r.h / 2.0),
                [radius::M, radius::M, 0.0, 0.0],
                Color::hex(0xffffff).with_alpha(14),
            );
        } else if kind == ButtonKind::Secondary {
            self.stroke(r, radius::M, 1.0, t.border.mix(t.text, 0.06));
        }
        let size = if r.h < size::CONTROL {
            text::SMALL
        } else {
            text::BODY
        };
        let lw = self
            .measure(label, size, FontWeight::Medium)
            .0
            .min(r.w - 16.0);
        self.text_in(
            label,
            r.center(lw, r.h),
            size,
            FontWeight::Medium,
            fg,
            false,
        );
        if !enabled {
            clicked = false;
        }
        clicked
    }

    /// Natural width of a button with this label.
    pub fn button_width(&mut self, label: &str) -> f32 {
        (self.measure(label, text::BODY, FontWeight::Medium).0 + 2.0 * space::L + 4.0).max(88.0)
    }

    /// A button at its natural width, on its own line at the left.
    pub fn button(&mut self, label: &str, kind: ButtonKind, enabled: bool) -> bool {
        let w = self.button_width(label);
        let r = self.allocate(size::CONTROL);
        let hit = self.button_at(label, Rect::new(r.x, r.y, w, r.h), kind, enabled);
        self.space(space::M);
        hit
    }

    /// Buttons side by side, right-aligned in `r` (last one rightmost).
    /// Returns the index of the clicked one.
    pub fn buttons_at(&mut self, r: Rect, items: &[(&str, ButtonKind, bool)]) -> Option<usize> {
        let mut x = r.right();
        let mut hit = None;
        for (i, (label, kind, enabled)) in items.iter().enumerate().rev() {
            let w = self.button_width(label);
            x -= w;
            if self.button_at(label, Rect::new(x, r.y, w, size::CONTROL), *kind, *enabled) {
                hit = Some(i);
            }
            x -= space::S;
        }
        hit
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
        if !label.is_empty() {
            let lr = self.allocate(18.0);
            self.draw_text(
                label,
                lr.x + space::XS,
                lr.y,
                text::SMALL,
                FontWeight::Medium,
                t.text_dim,
            );
            self.space(space::S);
        }
        let r = self.allocate(size::CONTROL + 2.0);
        let changed = self.text_field_at(label, r, value, placeholder, secret);
        self.space(space::M);
        changed
    }

    /// A text field at an explicit position, without a label.
    pub fn text_field_at(
        &mut self,
        key: &str,
        r: Rect,
        value: &mut String,
        placeholder: &str,
        secret: bool,
    ) -> bool {
        let t = self.theme;
        let wid = self.wid(key);
        self.mem.focus_order.push(wid);
        self.mem.labels.entry(wid).or_insert_with(|| {
            let name = key.split("##").next().unwrap_or(key);
            let name = if name.is_empty() { placeholder } else { name };
            format!(
                "{name}, {}",
                if secret {
                    "password field"
                } else {
                    "text field"
                }
            )
        });
        let hovered = self.hovered(r);
        if hovered {
            self.mem.cursor = crate::CursorIcon::Text;
        }
        if self.input.pressed && hovered {
            self.mem.focus = Some(wid);
        }
        let focused = self.mem.focus == Some(wid);
        if !focused && self.mem.selected_all == Some(wid) {
            self.mem.selected_all = None;
        }
        let mut changed = false;
        if focused {
            if self.input.keys.contains(&Key::Ctrl('a')) {
                self.mem.selected_all = Some(wid);
            }
            let all = self.mem.selected_all == Some(wid) && !value.is_empty();
            if all
                && !secret
                && self
                    .input
                    .keys
                    .iter()
                    .any(|k| matches!(k, Key::Ctrl('c') | Key::Ctrl('x')))
            {
                self.mem.clipboard_out = Some(Clip::Text(value.clone()));
            }
            let typed = self.input.text.chars().any(|c| !c.is_control())
                || self.input.paste.as_ref().is_some_and(|p| p.text.is_some());
            let erase = self
                .input
                .keys
                .iter()
                .any(|k| matches!(k, Key::Backspace | Key::Delete | Key::Ctrl('x')));
            if all && (typed || erase) {
                value.clear();
                changed = true;
                self.mem.selected_all = None;
            } else if self.input.keys.iter().any(|k| {
                matches!(
                    k,
                    Key::Left | Key::Right | Key::Home | Key::End | Key::Escape
                )
            }) {
                self.mem.selected_all = None;
            }
            let skip_backspace = all && erase;
            for ch in self.input.text.chars() {
                if !ch.is_control() {
                    value.push(ch);
                    changed = true;
                }
            }
            if let Some(text) = self.input.paste.as_ref().and_then(|p| p.text.as_ref()) {
                value.push_str(text.lines().next().unwrap_or(""));
                changed = true;
            }
            if !skip_backspace {
                for key in &self.input.keys {
                    if *key == Key::Backspace && value.pop().is_some() {
                        changed = true;
                    }
                }
            }
        }
        let all_shown = focused && self.mem.selected_all == Some(wid) && !value.is_empty();
        if focused {
            // Focus ring outside the field.
            self.stroke(
                Rect::new(r.x - 3.0, r.y - 3.0, r.w + 6.0, r.h + 6.0),
                radius::M + 3.0,
                3.0,
                t.accent.with_alpha(70),
            );
        }
        self.fill(r, radius::M, t.field);
        self.stroke(
            r,
            radius::M,
            1.0,
            if focused {
                t.accent
            } else if hovered {
                t.border.mix(t.text, 0.15)
            } else {
                t.border
            },
        );
        let shown: String = if secret {
            "•".repeat(value.chars().count())
        } else {
            value.clone()
        };
        let (text, color) = if shown.is_empty() {
            (placeholder.to_string(), t.text_faint)
        } else {
            (shown, t.text)
        };
        let room = r.w - 2.0 * space::M;
        // Long values scroll: show their end.
        let mut text = text;
        while !text.is_empty() && self.measure(&text, text::BODY, FontWeight::Regular).0 > room {
            text.remove(0);
        }
        let (tw, th) = self.measure(&text, text::BODY, FontWeight::Regular);
        let ty = r.y + (r.h - th) / 2.0;
        if all_shown {
            self.fill(
                Rect::new(r.x + space::M - 1.0, ty - 2.0, tw + 2.0, th + 4.0),
                radius::S,
                t.accent.with_alpha(90),
            );
        }
        self.draw_text(
            &text,
            r.x + space::M,
            ty,
            text::BODY,
            FontWeight::Regular,
            color,
        );
        if focused {
            self.mem.animating = true;
            let blink = ((self.mem.seconds() * 1.8) as u32).is_multiple_of(2);
            let cx = r.x + space::M + if value.is_empty() { 0.0 } else { tw } + 1.0;
            self.put_caret(Rect::new(cx, r.y, 2.0, r.h), r);
            if blink && !all_shown {
                self.fill(Rect::new(cx, r.y + 10.0, 1.5, r.h - 20.0), 0.75, t.accent);
            }
        }
        changed
    }

    /// One choice out of `options`, as a full-width row of segments.
    pub fn segmented(&mut self, key: &str, options: &[&str], selected: &mut usize) -> bool {
        let r = self.allocate(size::CONTROL);
        let changed = self.segmented_at(key, r, options, selected);
        self.space(space::M);
        changed
    }

    /// A segmented control in `r`. Returns true when the choice changes.
    pub fn segmented_at(
        &mut self,
        key: &str,
        r: Rect,
        options: &[&str],
        selected: &mut usize,
    ) -> bool {
        let t = self.theme;
        let n = options.len().max(1) as f32;
        let inner = r.shrink(2.0);
        let w = inner.w / n;
        self.fill(r, radius::M, t.field);
        self.stroke(r, radius::M, 1.0, t.border);
        let mut changed = false;
        // The chosen one's plate slides from choice to choice.
        let at = self.glide(&format!("{key}#plate"), *selected as f32);
        let plate = Rect::new(inner.x + at * w, inner.y, w, inner.h);
        if *selected < options.len() {
            self.shadow(plate, radius::S, elevation::LOW);
            self.fill(plate, radius::S, t.surface_active);
        }
        for (i, opt) in options.iter().enumerate() {
            let cell = Rect::new(inner.x + i as f32 * w, inner.y, w, inner.h);
            let (hovered, clicked) = self.interact(self.wid(&format!("{key}/{opt}")), cell);
            if clicked && *selected != i {
                *selected = i;
                changed = true;
            }
            let on = *selected == i;
            if hovered && !on {
                self.fill(cell, radius::S, t.surface.with_alpha(150));
            }
            let fg = if on { t.text } else { t.text_dim };
            let ow = self
                .measure(opt, text::SMALL, FontWeight::Medium)
                .0
                .min(cell.w - 8.0);
            self.text_in(
                opt,
                cell.center(ow, cell.h),
                text::SMALL,
                FontWeight::Medium,
                fg,
                false,
            );
        }
        changed
    }

    /// Progress bar. `fraction` None draws an indeterminate sweep.
    pub fn progress(&mut self, fraction: Option<f32>) {
        let t = self.theme;
        let r = self.allocate(6.0);
        self.fill(r, 3.0, t.surface_active);
        match fraction {
            Some(f) => {
                let f = self.glide(&format!("progress@{:.0}", r.y), f.clamp(0.0, 1.0));
                let w = (r.w * f).max(6.0);
                self.fill(Rect::new(r.x, r.y, w, r.h), 3.0, t.accent);
            }
            None => {
                self.mem.animating = true;
                let s = self.mem.seconds();
                let seg = r.w * 0.3;
                let x = r.x + ((s * 0.55).fract() * (r.w + seg)) - seg;
                let x0 = x.max(r.x);
                let x1 = (x + seg).min(r.right());
                if x1 > x0 {
                    self.fill(Rect::new(x0, r.y, x1 - x0, r.h), 3.0, t.accent);
                }
            }
        }
        self.space(space::M);
    }

    /// A spinning arc centred at (cx, cy).
    pub fn spinner(&mut self, cx: f32, cy: f32, r: f32) {
        self.mem.animating = true;
        let s = self.mem.seconds();
        let t = self.theme;
        canvas::stroke_circle(self.pix, cx, cy, r, 2.0, t.surface_active);
        let a = s * 300.0;
        canvas::stroke_arc(self.pix, cx, cy, r, a, a + 100.0, 2.0, t.accent);
    }

    /// A line with a spinner and a message: something is loading.
    pub fn loading(&mut self, message: &str) {
        let r = self.allocate(size::ROW);
        self.spinner(r.x + space::S + 2.0, r.y + r.h / 2.0, 8.0);
        let c = self.theme.text_dim;
        self.text_in(
            message,
            Rect::new(r.x + space::XL + 4.0, r.y, r.w - 32.0, r.h),
            text::BODY,
            FontWeight::Regular,
            c,
            false,
        );
    }

    /// A step marker: done (check), current (filled), or upcoming (ring).
    pub fn step(&mut self, label: &str, state: StepState) {
        let t = self.theme;
        let r = self.allocate(36.0);
        let (cx, cy) = (r.x + 10.0, r.y + r.h / 2.0);
        match state {
            StepState::Done => {
                canvas::fill_circle(self.pix, cx, cy, 9.0, t.accent_subtle);
                check_mark(
                    self.pix,
                    Rect::new(cx - 6.0, cy - 6.0, 12.0, 12.0),
                    t.accent,
                );
            }
            StepState::Current => {
                canvas::fill_circle(self.pix, cx, cy, 9.0, t.accent);
                canvas::fill_circle(self.pix, cx, cy, 3.5, t.on_accent);
            }
            StepState::Todo => {
                canvas::stroke_circle(self.pix, cx, cy, 8.0, 1.5, t.border.mix(t.text, 0.12));
            }
            StepState::Failed => {
                canvas::fill_circle(self.pix, cx, cy, 9.0, t.danger);
                let s = 3.5;
                canvas::stroke_polyline(
                    self.pix,
                    &[(cx - s, cy - s), (cx + s, cy + s)],
                    1.8,
                    t.on_accent,
                );
                canvas::stroke_polyline(
                    self.pix,
                    &[(cx + s, cy - s), (cx - s, cy + s)],
                    1.8,
                    t.on_accent,
                );
            }
        }
        let (color, weight) = match state {
            StepState::Current => (t.text, FontWeight::Medium),
            StepState::Todo => (t.text_faint, FontWeight::Regular),
            _ => (t.text_dim, FontWeight::Regular),
        };
        self.text_in(
            label,
            Rect::new(r.x + 30.0, r.y, r.w - 30.0, r.h),
            text::BODY,
            weight,
            color,
            false,
        );
    }

    /// A tinted message box: `color` is t.danger, t.success, t.warning or t.accent.
    pub fn callout(&mut self, text: &str, color: Color) {
        let t = self.theme;
        let w = self.area.w;
        let tw = w - 2.0 * space::L - 24.0;
        let (_, h) = self
            .text
            .measure(text, text::BODY, FontWeight::Regular, Some(tw));
        let r = self.allocate(h.max(20.0) + 2.0 * space::M);
        self.fill(r, radius::M, t.bg.mix(color, 0.12));
        self.stroke(r, radius::M, 1.0, t.bg.mix(color, 0.35));
        canvas::fill_circle(
            self.pix,
            r.x + space::L + 4.0,
            r.y + space::M + 10.0,
            4.0,
            color,
        );
        self.text.draw(
            self.pix,
            text,
            r.x + space::L + 20.0,
            r.y + space::M,
            text::BODY,
            FontWeight::Regular,
            t.text,
            Some(tw),
        );
        self.space(space::M);
    }

    /// A round avatar with the name's initial, centred at (cx, cy).
    pub fn avatar(&mut self, name: &str, cx: f32, cy: f32, r: f32) {
        // Each person has their own colour from the mineral palette.
        let (top, bottom) = crate::theme::Hue::for_name(name).gradient();
        canvas::fill_rect_gradient(
            self.pix,
            Rect::new(cx - r, cy - r, 2.0 * r, 2.0 * r),
            r,
            top,
            bottom,
        );
        canvas::stroke_circle(
            self.pix,
            cx,
            cy,
            r - 0.5,
            1.0,
            Color::hex(0xffffff).with_alpha(30),
        );
        let letter: String = name
            .chars()
            .find(|c| c.is_alphanumeric())
            .map(|c| c.to_uppercase().collect())
            .unwrap_or_else(|| "?".into());
        let size = (r * 0.9).round();
        let (lw, lh) = self.measure(&letter, size, FontWeight::Medium);
        self.draw_text(
            &letter,
            cx - lw / 2.0,
            cy - lh / 2.0,
            size,
            FontWeight::Medium,
            Color::hex(0xffffff),
        );
    }

    /// A password field with a go button inside it (lock and login screens).
    /// Returns true when the user submits (button or Enter).
    pub fn password_entry(&mut self, key: &str, r: Rect, value: &mut String, busy: bool) -> bool {
        let t = self.theme;
        let placeholder = if busy { "Checking…" } else { "Password" };
        self.text_field_at(key, r, value, placeholder, true);
        let go = Rect::new(r.right() - 37.0, r.y + (r.h - 32.0) / 2.0, 32.0, 32.0);
        let ready = !busy && !value.is_empty();
        let (hovered, clicked) = self.interact_at(&format!("{key}/go"), go);
        if hovered {
            // The button in the field isn't text.
            self.mem.cursor = Default::default();
        }
        if busy {
            self.spinner(go.x + 16.0, go.y + 16.0, 8.0);
        } else {
            self.fill(
                go,
                radius::S,
                if !ready {
                    t.surface_active
                } else if hovered {
                    t.accent_hover
                } else {
                    t.accent
                },
            );
            self.glyph(
                crate::glyphs::Glyph::ChevronRight,
                go.center(16.0, 16.0),
                if ready { t.on_accent } else { t.text_faint },
            );
        }
        ready && (clicked || self.input.keys.contains(&Key::Enter))
    }

    /// An empty-state message, centred in the rest of the area.
    pub fn empty_state(&mut self, title: &str, detail: &str) {
        let t = self.theme;
        let r = self.allocate(96.0);
        let (tw, _) = self.measure(title, text::LARGE, FontWeight::Medium);
        self.draw_text(
            title,
            r.x + (r.w - tw) / 2.0,
            r.y + 28.0,
            text::LARGE,
            FontWeight::Medium,
            t.text,
        );
        let (dw, _) = self.measure(detail, text::SMALL, FontWeight::Regular);
        self.draw_text(
            detail,
            r.x + (r.w - dw) / 2.0,
            r.y + 54.0,
            text::SMALL,
            FontWeight::Regular,
            t.text_dim,
        );
    }
}

/// A check mark filling `r`.
pub fn check_mark(pix: &mut PixmapMut, r: Rect, color: Color) {
    let (x, y, s) = (r.x, r.y, r.w);
    canvas::stroke_polyline(
        pix,
        &[
            (x + s * 0.15, y + s * 0.52),
            (x + s * 0.4, y + s * 0.76),
            (x + s * 0.86, y + s * 0.26),
        ],
        1.8,
        color,
    );
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StepState {
    Done,
    Current,
    Todo,
    Failed,
}
