//! Small movements in the toolkit: switches that slide, pages and menus that
//! settle into place, a wheel that scrolls smoothly. A widget asks every
//! frame where it is on its way; while something moves, frames keep coming.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use crate::canvas::Rect;
use crate::ui::{Id, Ui, id};

const GLIDE: Duration = Duration::from_millis(180);
const ENTER: Duration = Duration::from_millis(200);
const PAGE: Duration = Duration::from_millis(240);
/// How far a new page comes up from.
const PAGE_RISE: f32 = 18.0;

struct Glide {
    from: f32,
    to: f32,
    start: Instant,
    /// The frame that last asked.
    seen: u64,
}

struct Page {
    shows: Id,
    since: Option<Instant>,
}

#[derive(Default)]
pub struct Motion {
    /// Nothing moves (reduced motion): everything is where it's going.
    pub still: bool,
    /// Something is on its way: draw another frame right after this one.
    pub moving: bool,
    frame: u64,
    glides: HashMap<Id, Glide>,
    pages: HashMap<Id, Page>,
}

fn ease(p: f32) -> f32 {
    1.0 - (1.0 - p.clamp(0.0, 1.0)).powi(3)
}

fn done(start: Instant, time: Duration) -> f32 {
    (start.elapsed().as_secs_f32() / time.as_secs_f32()).min(1.0)
}

impl Motion {
    pub(crate) fn new_frame(&mut self) {
        self.frame += 1;
        self.moving = false;
        let frame = self.frame;
        self.glides.retain(|_, g| g.seen + 1 >= frame);
    }

    fn glide(&mut self, wid: Id, first: f32, to: f32, time: Duration) -> f32 {
        if self.still {
            return to;
        }
        let frame = self.frame;
        let g = self.glides.entry(wid).or_insert_with(|| Glide {
            from: first,
            to,
            start: Instant::now(),
            seen: frame,
        });
        g.seen = frame;
        let mut p = done(g.start, time);
        if g.to != to {
            g.from += (g.to - g.from) * ease(p);
            g.to = to;
            g.start = Instant::now();
            p = 0.0;
        }
        if p < 1.0 && g.from != g.to {
            self.moving = true;
        }
        g.from + (g.to - g.from) * ease(p)
    }
}

impl<'a, 'p> Ui<'a, 'p> {
    /// `to`, reached smoothly whenever it changes. `key` names what moves.
    pub fn glide(&mut self, key: &str, to: f32) -> f32 {
        let wid = self.wid(key);
        self.mem.motion.glide(wid, to, to, GLIDE)
    }

    /// The caret of the focused text field, which is at `field`.
    pub(crate) fn put_caret(&mut self, caret: Rect, field: Rect) {
        self.mem.caret = Some(caret);
        self.mem.caret_pressed |=
            self.input.pressed && self.input.pointer.is_some_and(|p| field.contains(p));
    }

    /// From 0 to 1 when something that wasn't there last frame appears.
    pub fn enter(&mut self, key: &str) -> f32 {
        let wid = id(key).rotate_left(9);
        self.mem.motion.glide(wid, 0.0, 1.0, ENTER)
    }

    /// For content that changes as a whole: how far below its place to draw
    /// it. `shows` says which page it is. Call [`Ui::page_fade`] after
    /// drawing it.
    pub fn page_rise(&mut self, key: &str, shows: &str) -> f32 {
        PAGE_RISE * (1.0 - self.page_progress(key, Some(id(shows))))
    }

    /// Fade the page in: covers what was drawn in `area`, less and less.
    pub fn page_fade(&mut self, key: &str, area: Rect) {
        let p = self.page_progress(key, None);
        if p < 1.0 {
            let bg = self.theme.bg;
            self.fill(area, 0.0, bg.with_alpha((255.0 * (1.0 - p)) as u8));
        }
    }

    fn page_progress(&mut self, key: &str, shows: Option<Id>) -> f32 {
        let wid = id(key);
        let m = &mut self.mem.motion;
        if let Some(shows) = shows {
            match m.pages.get_mut(&wid) {
                Some(p) if p.shows != shows => {
                    p.shows = shows;
                    p.since = (!m.still).then(Instant::now);
                }
                Some(_) => {}
                // The first one is there with the window.
                None => {
                    m.pages.insert(wid, Page { shows, since: None });
                }
            }
        }
        let Some(page) = m.pages.get_mut(&wid) else {
            return 1.0;
        };
        let Some(since) = page.since else {
            return 1.0;
        };
        let p = done(since, PAGE);
        if p >= 1.0 {
            page.since = None;
            return 1.0;
        }
        m.moving = true;
        ease(p)
    }
}

/// A mouse wheel turns in steps; this hands them out over a few frames.
#[derive(Default)]
pub struct Wheel {
    left: f32,
    last: Option<Instant>,
}

impl Wheel {
    pub fn turn(&mut self, by: f32) {
        // Turning back stops what's left of the other direction.
        if by * self.left < 0.0 {
            self.left = 0.0;
        }
        self.left += by;
    }

    /// All that's left at once.
    pub fn rest(self) -> f32 {
        self.left
    }

    pub fn busy(&self) -> bool {
        self.left != 0.0
    }

    /// How much to scroll in the frame about to be drawn.
    pub fn step(&mut self) -> f32 {
        let now = Instant::now();
        let dt = self
            .last
            .replace(now)
            .map_or(0.016, |t| (now - t).as_secs_f32())
            .clamp(0.008, 0.05);
        let by = self.left * (1.0 - (-dt / 0.05).exp());
        let by = if self.left.abs() < 1.0 { self.left } else { by };
        self.left -= by;
        if self.left == 0.0 {
            self.last = None;
        }
        by
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_wheel_step_arrives_whole() {
        let mut w = Wheel::default();
        w.turn(45.0);
        let (mut sum, mut frames) = (0.0, 0);
        while w.busy() {
            sum += w.step();
            frames += 1;
        }
        assert!((sum - 45.0).abs() < 0.01 && frames > 3, "{sum} in {frames}");
    }

    #[test]
    fn still_means_there_at_once() {
        let mut m = Motion {
            still: true,
            ..Default::default()
        };
        assert_eq!(m.glide(1, 0.0, 1.0, GLIDE), 1.0);
        assert!(!m.moving);
    }

    #[test]
    fn glides_start_where_they_are() {
        let mut m = Motion::default();
        m.new_frame();
        assert_eq!(m.glide(1, 0.0, 0.0, GLIDE), 0.0);
        assert!(m.glide(1, 0.0, 1.0, GLIDE) < 0.2);
        assert!(m.moving);
    }
}
