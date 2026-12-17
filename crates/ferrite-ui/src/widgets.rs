//! App chrome shared by Ferrite's apps: toolbars, icon buttons, sidebars,
//! scrolling, popup menus, dialogs and tabs. See docs/design.md.

use crate::canvas::{FontWeight, Rect};
use crate::glyphs::Glyph;
use crate::theme::{Color, elevation, radius, size, space, text};
use crate::ui::{Key, Ui};

/// Height of an app's toolbar (header bar).
pub const TOOLBAR: f32 = 48.0;
/// Size of an icon button.
pub const ICON_BUTTON: f32 = 32.0;
/// Height of a list or menu row.
pub const LIST_ROW: f32 = 32.0;

/// One entry of a popup menu.
#[derive(Clone, Debug, Default)]
pub struct MenuItem {
    pub label: String,
    pub glyph: Option<Glyph>,
    /// Shown on the right, e.g. "Ctrl+C".
    pub shortcut: String,
    pub enabled: bool,
    /// Destructive: drawn in the danger colour.
    pub danger: bool,
    /// Draw a separator above this item.
    pub separator: bool,
}

impl MenuItem {
    pub fn new(label: &str) -> Self {
        Self {
            label: label.into(),
            enabled: true,
            ..Default::default()
        }
    }
    pub fn glyph(mut self, g: Glyph) -> Self {
        self.glyph = Some(g);
        self
    }
    pub fn shortcut(mut self, s: &str) -> Self {
        self.shortcut = s.into();
        self
    }
    pub fn enabled(mut self, on: bool) -> Self {
        self.enabled = on;
        self
    }
    pub fn danger(mut self) -> Self {
        self.danger = true;
        self
    }
    pub fn separator(mut self) -> Self {
        self.separator = true;
        self
    }
}

/// What happened to a tab bar this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TabEvent {
    Select(usize),
    Close(usize),
}

impl<'a, 'p> Ui<'a, 'p> {
    // ---------- toolbars and buttons ----------

    /// The background of a toolbar (header bar) across `r`.
    pub fn toolbar(&mut self, r: Rect) {
        let t = self.theme;
        self.fill(r, 0.0, t.chrome);
        self.fill(Rect::new(r.x, r.bottom() - 1.0, r.w, 1.0), 0.0, t.separator);
    }

    /// A square button showing `g`. `on` draws it pressed (a toggle that is
    /// on). Returns true when clicked.
    pub fn icon_button(&mut self, key: &str, g: Glyph, r: Rect, on: bool, enabled: bool) -> bool {
        let t = self.theme;
        let (hovered, clicked) = self.interact_at(key, r);
        let bg = if !enabled {
            None
        } else if on {
            Some(t.accent_subtle)
        } else if hovered && self.input.down {
            Some(t.surface_active)
        } else if hovered {
            Some(t.surface_hover)
        } else {
            None
        };
        if let Some(bg) = bg {
            self.fill(r, radius::M, bg);
        }
        let color = if !enabled {
            t.text_faint
        } else if on {
            t.accent
        } else {
            t.text.mix(t.text_dim, 0.35)
        };
        let s = size::ICON_M.min(r.w - 8.0);
        self.glyph(g, r.center(s, s), color);
        enabled && clicked
    }

    /// A button with a glyph and a label (toolbar style, no fill until
    /// hovered). Returns true when clicked.
    pub fn glyph_button(
        &mut self,
        key: &str,
        g: Glyph,
        label: &str,
        r: Rect,
        enabled: bool,
    ) -> bool {
        let t = self.theme;
        let (hovered, clicked) = self.interact_at(key, r);
        if enabled && hovered {
            self.fill(r, radius::M, t.surface_hover);
        }
        let color = if enabled { t.text } else { t.text_faint };
        let gs = size::ICON;
        self.glyph(
            g,
            Rect::new(r.x + space::S + 2.0, r.y + (r.h - gs) / 2.0, gs, gs),
            color,
        );
        self.text_in(
            label,
            Rect::new(
                r.x + space::S + gs + space::S,
                r.y,
                r.w - gs - 3.0 * space::S,
                r.h,
            ),
            text::BODY,
            FontWeight::Medium,
            color,
            false,
        );
        enabled && clicked
    }

    /// Width a [`Ui::glyph_button`] needs for `label`.
    pub fn glyph_button_width(&mut self, label: &str) -> f32 {
        self.measure(label, text::BODY, FontWeight::Medium).0 + size::ICON + 3.0 * space::S + 4.0
    }

    /// What's behind a sidebar item: it fades from one to the next.
    fn sidebar_plate(&mut self, key: &str, r: Rect, selected: bool, hovered: bool) {
        let t = self.theme;
        let on = self.glide(&format!("{key}#on"), if selected { 1.0 } else { 0.0 });
        let lit = hovered && !selected;
        let lit = self.glide(&format!("{key}#lit"), if lit { 1.0 } else { 0.0 });
        for (p, c) in [(lit, t.surface_hover), (on, t.accent_subtle)] {
            if p > 0.0 {
                self.fill(r, radius::M, c.with_alpha((c.a as f32 * p) as u8));
            }
        }
    }

    /// A sidebar entry: glyph and label, accent-tinted when selected. Glyphs
    /// of well-known places (home, documents, pictures...) get their colour.
    #[allow(clippy::too_many_arguments)]
    pub fn sidebar_item(
        &mut self,
        key: &str,
        g: Glyph,
        label: &str,
        r: Rect,
        selected: bool,
    ) -> bool {
        let t = self.theme;
        let (hovered, clicked) = self.interact_at(key, r);
        self.sidebar_plate(key, r, selected, hovered);
        let gs = size::ICON;
        // Places and devices keep their own colour; anything else is plain.
        let color = match glyph_hue(g) {
            Some(h) => {
                let c = h.color();
                if t.dark {
                    c.mix(Color::hex(0xffffff), 0.15)
                } else {
                    c.mix(Color::hex(0x000000), 0.08)
                }
            }
            None if selected => t.accent_text,
            None => t.text_dim,
        };
        self.glyph(
            g,
            Rect::new(r.x + space::M, r.y + (r.h - gs) / 2.0, gs, gs),
            color,
        );
        self.text_in(
            label,
            Rect::new(
                r.x + space::M + gs + space::M,
                r.y,
                r.w - gs - 3.0 * space::M,
                r.h,
            ),
            text::BODY,
            if selected {
                FontWeight::Medium
            } else {
                FontWeight::Regular
            },
            if selected {
                t.text
            } else {
                t.text.mix(t.text_dim, 0.3)
            },
            false,
        );
        clicked
    }

    /// A coloured square with a white glyph: how settings pages, places and
    /// categories show their colour.
    pub fn badge(&mut self, g: Glyph, hue: crate::theme::Hue, r: Rect) {
        let (top, bottom, fg) = self.theme.badge(hue);
        crate::canvas::fill_rect_gradient(self.pix, r, r.w * 0.28, top, bottom);
        let gs = (r.w * 0.64).round();
        self.glyph(g, r.center(gs, gs), fg);
    }

    /// A sidebar entry with its glyph on a coloured badge.
    pub fn sidebar_item_hue(
        &mut self,
        key: &str,
        g: Glyph,
        hue: crate::theme::Hue,
        label: &str,
        r: Rect,
        selected: bool,
    ) -> bool {
        let t = self.theme;
        let (hovered, clicked) = self.interact_at(key, r);
        self.sidebar_plate(key, r, selected, hovered);
        let bs = 24.0;
        self.badge(
            g,
            hue,
            Rect::new(r.x + space::S, r.y + (r.h - bs) / 2.0, bs, bs),
        );
        self.text_in(
            label,
            Rect::new(
                r.x + space::S + bs + space::M,
                r.y,
                r.w - bs - space::S - 2.0 * space::M,
                r.h,
            ),
            text::BODY,
            if selected {
                FontWeight::Medium
            } else {
                FontWeight::Regular
            },
            t.text,
            false,
        );
        clicked
    }

    /// A small heading inside a sidebar.
    pub fn sidebar_heading(&mut self, label: &str, r: Rect) {
        let t = self.theme;
        self.text_in(
            label,
            Rect::new(r.x + space::M, r.y, r.w - space::M, r.h),
            text::CAPTION,
            FontWeight::Semibold,
            t.text_faint,
            false,
        );
    }

    /// A search field with a magnifier glyph; returns true when it changed.
    pub fn search_field(
        &mut self,
        key: &str,
        r: Rect,
        value: &mut String,
        placeholder: &str,
    ) -> bool {
        let t = self.theme;
        let changed = self.text_field_at(key, r, value, placeholder, false);
        let gs = size::ICON;
        self.glyph(
            Glyph::Search,
            Rect::new(r.right() - space::M - gs, r.y + (r.h - gs) / 2.0, gs, gs),
            t.text_faint,
        );
        changed
    }

    // ---------- scrolling ----------

    /// A vertically scrolling area: returns how far its content is scrolled.
    /// Draw the content shifted up by that much, then (optionally) clip text
    /// to `view` with [`Ui::clip_text`]. Draws a thin scrollbar.
    pub fn scroll_area(&mut self, key: &str, view: Rect, content_h: f32) -> f32 {
        let off = self.scroll_update(key, view, content_h);
        self.scrollbar(key, view, content_h);
        off
    }

    /// Apply the wheel to scroll area `key` and return its offset, without
    /// drawing (draw the bar later with [`Ui::scrollbar`]).
    pub fn scroll_update(&mut self, key: &str, view: Rect, content_h: f32) -> f32 {
        let wid = self.wid(key);
        let max = (content_h - view.h).max(0.0);
        let mut off = self.mem.scrolls.get(&wid).copied().unwrap_or(0.0);
        if self.hovered(view) && self.input.scroll != 0.0 && !self.input.mods.ctrl {
            off += self.input.scroll;
        }
        off = off.clamp(0.0, max);
        self.mem.scrolls.insert(wid, off);
        off
    }

    /// The thin scroll bar of area `key`.
    pub fn scrollbar(&mut self, key: &str, view: Rect, content_h: f32) {
        let max = (content_h - view.h).max(0.0);
        if max <= 0.0 {
            return;
        }
        let off = self.scroll_offset(key).clamp(0.0, max);
        let t = self.theme;
        let track_h = view.h - 2.0 * space::XS;
        let thumb_h = (track_h * view.h / content_h).max(28.0);
        let y = view.y + space::XS + (track_h - thumb_h) * off / max;
        let hovered = self.hovered(view);
        self.fill(
            Rect::new(view.right() - 7.0, y, 4.0, thumb_h),
            2.0,
            t.text_faint.with_alpha(if hovered { 150 } else { 90 }),
        );
    }

    /// Scroll `key` so the span `top..top+h` (in content coordinates) is in
    /// a view `view_h` tall.
    pub fn scroll_into_view(&mut self, key: &str, top: f32, h: f32, view_h: f32) {
        let wid = self.wid(key);
        let off = self.mem.scrolls.get(&wid).copied().unwrap_or(0.0);
        let off = if top < off {
            top
        } else if top + h > off + view_h {
            top + h - view_h
        } else {
            off
        };
        self.mem.scrolls.insert(wid, off.max(0.0));
    }

    /// Set a scroll area's offset (e.g. back to the top after navigating).
    pub fn set_scroll(&mut self, key: &str, off: f32) {
        let wid = self.wid(key);
        self.mem.scrolls.insert(wid, off.max(0.0));
    }

    pub fn scroll_offset(&self, key: &str) -> f32 {
        self.mem.scrolls.get(&self.wid(key)).copied().unwrap_or(0.0)
    }

    /// Clip text drawing to `r` (None: the whole window).
    pub fn clip_text(&mut self, r: Option<Rect>) {
        self.text.clip = r;
    }

    /// The text clip set with [`Ui::clip_text`].
    pub fn clip_rect(&self) -> Option<Rect> {
        self.text.clip
    }

    /// A height remembered from last frame (e.g. a page's content height,
    /// known only after drawing it).
    pub fn mem_content(&mut self, key: &str) -> Option<f32> {
        let id = self.wid(&format!("{key}#content"));
        self.mem.group_heights.get(&id).copied()
    }

    pub fn mem_set_content(&mut self, key: &str, h: f32) {
        let id = self.wid(&format!("{key}#content"));
        self.mem.group_heights.insert(id, h);
    }

    /// Break `text` into lines no wider than `w`.
    pub fn wrap(
        &mut self,
        text: &str,
        w: f32,
        size: f32,
        weight: crate::canvas::FontWeight,
    ) -> Vec<String> {
        let mut lines = Vec::new();
        let mut cur = String::new();
        for word in text.split_whitespace() {
            let candidate = if cur.is_empty() {
                word.to_string()
            } else {
                format!("{cur} {word}")
            };
            if !cur.is_empty() && self.measure(&candidate, size, weight).0 > w {
                lines.push(std::mem::replace(&mut cur, word.to_string()));
            } else {
                cur = candidate;
            }
        }
        if !cur.is_empty() {
            lines.push(cur);
        }
        lines
    }

    // ---------- overlays: menus and dialogs ----------

    /// Draw `f` above the window's content; while it is shown, the content
    /// underneath ignores the pointer.
    pub fn overlay<R>(&mut self, f: impl FnOnce(&mut Ui<'a, 'p>) -> R) -> R {
        let prev = self.layer;
        self.layer = 1;
        self.mem.overlay_now = true;
        let clip = self.text.clip.take();
        let r = f(self);
        self.text.clip = clip;
        self.layer = prev;
        r
    }

    /// An overlay is open (this frame or the last): content should ignore
    /// keys meant for it.
    pub fn overlay_open(&self) -> bool {
        self.mem.overlay_prev || self.mem.overlay_now
    }

    /// Open the popup menu `key` at the pointer (call on right-click) or at
    /// `at`.
    pub fn open_menu(&mut self, key: &str, at: Option<(f32, f32)>) {
        let wid = self.wid(key);
        let at = at.or(self.input.pointer).unwrap_or((0.0, 0.0));
        self.mem.menu = Some((wid, at));
    }

    pub fn menu_open(&self, key: &str) -> bool {
        self.mem.menu.is_some_and(|(id, _)| id == self.wid(key))
    }

    pub fn close_menu(&mut self) {
        self.mem.menu = None;
    }

    /// Draw the popup menu `key` if it is open. Returns the chosen item.
    pub fn menu(&mut self, key: &str, items: &[MenuItem]) -> Option<usize> {
        let wid = self.wid(key);
        let (_, at) = self.mem.menu.filter(|(id, _)| *id == wid)?;
        let t = self.theme;
        let row = LIST_ROW;
        let pad = space::XS + 2.0;
        let seps = items.iter().filter(|i| i.separator).count() as f32;
        let mut w: f32 = 180.0;
        for it in items {
            let lw = self.measure(&it.label, text::BODY, FontWeight::Regular).0;
            let sw = self
                .measure(&it.shortcut, text::SMALL, FontWeight::Regular)
                .0;
            w = w.max(lw + sw + 2.0 * space::M + size::ICON + space::M + space::XL);
        }
        let h = items.len() as f32 * row + seps * (space::S + 1.0) + 2.0 * pad;
        let (ww, wh) = crate::canvas::logical_size(self.pix);
        let x = at.0.min(ww - w - space::XS).max(space::XS);
        let y = if at.1 + h > wh - space::XS {
            (at.1 - h).max(space::XS)
        } else {
            at.1
        };
        let p = self.enter(key);
        let r = Rect::new(x, y - (1.0 - p) * 10.0, w, h);
        let mut chosen = None;
        let close = self.overlay(|ui| {
            ui.shadow(r, radius::L, elevation::HIGH);
            ui.fill(r, radius::L, t.surface);
            ui.stroke(r, radius::L, 1.0, t.border);
            let mut cy = r.y + pad;
            let has_glyphs = items.iter().any(|i| i.glyph.is_some());
            for (i, it) in items.iter().enumerate() {
                if it.separator {
                    cy += space::S / 2.0;
                    ui.fill(
                        Rect::new(r.x + space::S, cy, r.w - 2.0 * space::S, 1.0),
                        0.0,
                        t.separator,
                    );
                    cy += space::S / 2.0 + 1.0;
                }
                let rr = Rect::new(r.x + pad, cy, r.w - 2.0 * pad, row);
                let (hovered, clicked) = ui.interact(wid ^ (i as u64 + 1).wrapping_mul(0x9e37), rr);
                if hovered && it.enabled {
                    ui.fill(
                        rr,
                        radius::S,
                        if it.danger {
                            t.danger.with_alpha(40)
                        } else {
                            t.surface_hover
                        },
                    );
                }
                let color = if !it.enabled {
                    t.text_faint
                } else if it.danger {
                    t.danger.mix(t.text, 0.25)
                } else {
                    t.text
                };
                let mut tx = rr.x + space::S + 2.0;
                if let Some(g) = it.glyph {
                    let gs = size::ICON;
                    ui.glyph(
                        g,
                        Rect::new(tx, rr.y + (row - gs) / 2.0, gs, gs),
                        if it.enabled && !it.danger {
                            t.text_dim
                        } else {
                            color
                        },
                    );
                }
                if has_glyphs {
                    tx += size::ICON + space::S + 2.0;
                }
                ui.text_in(
                    &it.label,
                    Rect::new(tx, rr.y, rr.right() - tx, row),
                    text::BODY,
                    FontWeight::Regular,
                    color,
                    false,
                );
                if !it.shortcut.is_empty() {
                    ui.text_in(
                        &it.shortcut,
                        Rect::new(rr.x, rr.y, rr.w - space::S, row),
                        text::SMALL,
                        FontWeight::Regular,
                        t.text_faint,
                        true,
                    );
                }
                if clicked && it.enabled {
                    chosen = Some(i);
                }
                cy += row;
            }
            // A click outside, Escape, or a choice closes the menu.
            let outside = (ui.input.pressed || ui.input.secondary)
                && ui.input.pointer.is_some_and(|p| !r.contains(p));
            outside || ui.input.keys.contains(&Key::Escape) || chosen.is_some()
        });
        if close {
            self.mem.menu = None;
        }
        chosen
    }

    /// A modal dialog `w` x `h`, centred over a dimmed window. `f` draws its
    /// content inside the card's padding and returns what the dialog
    /// decided; Escape is reported as `on_escape`.
    pub fn dialog<R>(&mut self, w: f32, h: f32, f: impl FnOnce(&mut Ui<'a, 'p>, Rect) -> R) -> R {
        let t = self.theme;
        let (ww, wh) = crate::canvas::logical_size(self.pix);
        let w = w.min(ww - 2.0 * space::L);
        let h = h.min(wh - 2.0 * space::L);
        // Comes up into place while the window behind it dims.
        let p = self.enter("dialog");
        let card = Rect::new((ww - w) / 2.0, (wh - h) / 2.0 + (1.0 - p) * 22.0, w, h);
        self.overlay(|ui| {
            ui.fill(
                Rect::new(0.0, 0.0, ww, wh),
                0.0,
                Color::rgb(0, 0, 0).with_alpha((110.0 * p) as u8),
            );
            ui.shadow(card, radius::XL, elevation::HIGH);
            ui.fill(card, radius::XL, t.surface);
            ui.stroke(card, radius::XL, 1.0, t.border);
            let inner = card.shrink(space::XL);
            ui.scope(inner, |ui| f(ui, inner))
        })
    }

    /// A dialog asking one question with buttons (main action last).
    /// Returns the index of the button pressed; Escape picks `cancel`.
    pub fn alert(
        &mut self,
        title: &str,
        message: &str,
        buttons: &[(&str, crate::ui::ButtonKind)],
        cancel: usize,
    ) -> Option<usize> {
        let t = self.theme;
        let msg_h = self
            .text
            .measure(message, text::BODY, FontWeight::Regular, Some(380.0))
            .1;
        let h = space::XL * 2.0 + 28.0 + space::S + msg_h + space::XL + size::CONTROL;
        self.dialog(428.0, h, |ui, r| {
            ui.draw_text(title, r.x, r.y, text::TITLE3, FontWeight::Semibold, t.text);
            ui.text.draw(
                ui.pix,
                message,
                r.x,
                r.y + 28.0 + space::S,
                text::BODY,
                FontWeight::Regular,
                t.text_dim,
                Some(r.w),
            );
            let items: Vec<(&str, crate::ui::ButtonKind, bool)> =
                buttons.iter().map(|(l, k)| (*l, *k, true)).collect();
            let row = Rect::new(r.x, r.bottom() - size::CONTROL, r.w, size::CONTROL);
            let mut choice = ui.buttons_at(row, &items);
            if ui.input.keys.contains(&Key::Escape) {
                choice = Some(cancel);
            }
            if ui.input.keys.contains(&Key::Enter) {
                choice = Some(buttons.len() - 1);
            }
            choice
        })
    }

    // ---------- tabs ----------

    /// A row of closable tabs across `r`. `dirty[i]` marks unsaved tabs (a
    /// dot instead of the close button until hovered).
    pub fn tabs(
        &mut self,
        key: &str,
        r: Rect,
        labels: &[String],
        dirty: &[bool],
        selected: usize,
    ) -> Option<TabEvent> {
        let t = self.theme;
        let mut ev = None;
        let n = labels.len().max(1) as f32;
        let tw = ((r.w - space::S) / n).clamp(80.0, 220.0);
        for (i, label) in labels.iter().enumerate() {
            let tr = Rect::new(
                r.x + space::XS + i as f32 * tw,
                r.y + space::XS,
                tw - space::XS,
                r.h - 2.0 * space::XS,
            );
            let (hovered, clicked) = self.interact_at(&format!("{key}/{i}"), tr);
            let on = i == selected;
            if on {
                self.fill(tr, radius::M, t.surface_active);
            } else if hovered {
                self.fill(tr, radius::M, t.surface_hover);
            }
            let close = Rect::new(tr.right() - 26.0, tr.y + (tr.h - 20.0) / 2.0, 20.0, 20.0);
            self.text_in(
                label,
                Rect::new(tr.x + space::M, tr.y, tr.w - space::M - 30.0, tr.h),
                text::SMALL,
                if on {
                    FontWeight::Medium
                } else {
                    FontWeight::Regular
                },
                if on { t.text } else { t.text_dim },
                false,
            );
            let (ch, cc) = self.interact_at(&format!("{key}/{i}/x"), close);
            if dirty.get(i).copied().unwrap_or(false) && !hovered {
                self.fill(close.center(8.0, 8.0), 4.0, t.text_dim);
            } else if hovered || on {
                if ch {
                    self.fill(close, 10.0, t.surface_hover.mix(t.text, 0.08));
                }
                self.glyph(Glyph::Close, close.center(14.0, 14.0), t.text_dim);
            }
            if cc {
                ev = Some(TabEvent::Close(i));
            } else if clicked && ev.is_none() {
                ev = Some(TabEvent::Select(i));
            }
            if self.input.middle && self.hovered(tr) {
                ev = Some(TabEvent::Close(i));
            }
        }
        ev
    }

    // ---------- lists ----------

    /// One row of a list: background for selection and hover. Returns
    /// (hovered, clicked).
    pub fn list_item(&mut self, key: &str, r: Rect, selected: bool) -> (bool, bool) {
        let t = self.theme;
        let (hovered, clicked) = self.interact_at(key, r);
        if selected {
            self.fill(r, radius::S, t.accent_subtle);
        } else if hovered {
            self.fill(r, radius::S, t.surface_hover);
        }
        (hovered, clicked)
    }

    /// A status bar across the bottom of `r` with left and right text.
    pub fn status_bar(&mut self, r: Rect, left: &str, right: &str) {
        let t = self.theme;
        self.fill(r, 0.0, t.chrome);
        self.fill(Rect::new(r.x, r.y, r.w, 1.0), 0.0, t.separator);
        let inner = Rect::new(r.x + space::M, r.y, r.w - 2.0 * space::M, r.h);
        self.text_in(
            left,
            inner,
            text::CAPTION,
            FontWeight::Regular,
            t.text_dim,
            false,
        );
        self.text_in(
            right,
            inner,
            text::CAPTION,
            FontWeight::Regular,
            t.text_dim,
            true,
        );
    }

    /// A toast-like message at the bottom centre of the window.
    pub fn banner(&mut self, msg: &str, error: bool) {
        let t = self.theme;
        let (ww, wh) = crate::canvas::logical_size(self.pix);
        let w = self.measure(msg, text::BODY, FontWeight::Medium).0 + 2.0 * space::L + 18.0;
        let r = Rect::new((ww - w) / 2.0, wh - 64.0, w, 40.0);
        self.shadow(r, 20.0, elevation::MID);
        self.fill(r, 20.0, t.surface_active);
        let dot = Rect::new(r.x + space::L - 2.0, r.y + 16.0, 8.0, 8.0);
        self.fill(dot, 4.0, if error { t.danger } else { t.success });
        self.text_in(
            msg,
            Rect::new(r.x + space::L + 14.0, r.y, w, r.h),
            text::BODY,
            FontWeight::Medium,
            t.text,
            false,
        );
    }
}

/// The colour of a place or device glyph in sidebars.
pub fn glyph_hue(g: Glyph) -> Option<crate::theme::Hue> {
    use crate::theme::Hue;
    Some(match g {
        Glyph::Home => Hue::Rust,
        Glyph::Desktop => Hue::Slate,
        Glyph::FileText | Glyph::Book => Hue::Ocean,
        Glyph::Download => Hue::Teal,
        Glyph::Image | Glyph::Camera => Hue::Violet,
        Glyph::Code => Hue::Teal,
        Glyph::Archive | Glyph::Package => Hue::Amber,
        Glyph::Music => Hue::Rose,
        Glyph::Video => Hue::Amber,
        Glyph::Trash => Hue::Slate,
        Glyph::Disk => Hue::Slate,
        Glyph::Usb => Hue::Amber,
        Glyph::Star | Glyph::Heart => Hue::Amber,
        Glyph::Clock => Hue::Teal,
        Glyph::Folder | Glyph::FolderOpen => Hue::Ocean,
        _ => return None,
    })
}
