//! Fingers on a touchscreen, turned into the input widgets know: a tap is a
//! click, holding still is the secondary button, dragging scrolls (and goes on
//! for a while after a flick), two fingers zoom. Sliders and other things that
//! are dragged say so with [`Ui::touch_drag`] and get a held button instead.

use std::time::{Duration, Instant};

use crate::canvas::Rect;
use crate::ui::{Input, Ui, UiMemory};

type Pos = (f32, f32);

/// How far a finger wobbles during a tap.
const SLOP: f32 = 10.0;
/// Two taps this close together are a double tap.
const DOUBLE: Duration = Duration::from_millis(400);
const HOLD: Duration = Duration::from_millis(500);
/// A flick slower than this (pixels a second) just stops.
const FLICK: f32 = 120.0;
/// How much of a flick's speed is left after a second.
const GLIDE: f32 = 0.06;
/// The least change of the fingers' distance that zooms.
const PINCH: f32 = 1.03;

/// What dragging a finger does in a place that doesn't scroll.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Drag {
    /// Moves it in any direction (a zoomed picture).
    Any,
    /// Moves it sideways; up and down still scrolls (a slider in a page).
    Sideways,
}

#[derive(Default)]
enum Phase {
    #[default]
    Idle,
    /// Down, and it isn't clear yet what for.
    Waiting { start: Pos, since: Instant },
    /// Holds the button down.
    Dragging,
    Scrolling {
        last: Pos,
        /// Pixels a second, smoothed.
        speed: Pos,
        at: Instant,
    },
    /// Two fingers: how far apart they were at the last zoom step.
    Pinching { apart: f32 },
    /// Done (held, or zoomed) until every finger is up.
    Spent,
    /// Flicked: still scrolling with no finger down.
    Gliding { speed: Pos, at: Instant },
}

#[derive(Default)]
pub struct Touch {
    phase: Phase,
    fingers: Vec<(i32, Pos)>,
    /// For after the next frame, so that each step of a click is drawn.
    next: Option<Pos>,
    release: bool,
    leave: bool,
    /// The last tap: when, where and which of a double tap it was.
    tapped: Option<(Instant, Pos, u8)>,
}

fn apart(a: Pos, b: Pos) -> f32 {
    ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt().max(1.0)
}

impl Touch {
    pub fn down(&mut self, id: i32, p: Pos, input: &mut Input, now: Instant) {
        self.fingers.retain(|(i, _)| *i != id);
        self.fingers.push((id, p));
        match (&self.phase, self.fingers.as_slice()) {
            (_, [_]) => {
                // A finger on a gliding page stops it, and isn't a tap.
                self.phase = match self.phase {
                    Phase::Gliding { .. } => Phase::Scrolling {
                        last: p,
                        speed: (0.0, 0.0),
                        at: now,
                    },
                    _ => Phase::Waiting {
                        start: p,
                        since: now,
                    },
                };
                // A tap right after another: finish that one first.
                if !self.release {
                    self.leave = false;
                    input.pointer = Some(p);
                }
            }
            (Phase::Waiting { .. } | Phase::Scrolling { .. }, [(_, a), (_, b)]) => {
                input.pointer = Some(((a.0 + b.0) / 2.0, (a.1 + b.1) / 2.0));
                self.phase = Phase::Pinching {
                    apart: apart(*a, *b),
                };
            }
            (Phase::Dragging, _) => {}
            _ => self.phase = Phase::Spent,
        }
    }

    pub fn motion(&mut self, id: i32, p: Pos, input: &mut Input, mem: &UiMemory, now: Instant) {
        let Some(i) = self.fingers.iter().position(|(i, _)| *i == id) else {
            return;
        };
        self.fingers[i].1 = p;
        match &mut self.phase {
            Phase::Waiting { start, .. } => {
                let start = *start;
                let (dx, dy) = (p.0 - start.0, p.1 - start.1);
                if apart(start, p) < SLOP {
                    return;
                }
                let held = mem
                    .touch_drags
                    .iter()
                    .rev()
                    .find(|(r, _)| r.contains(start));
                if held.is_some_and(|(_, d)| *d == Drag::Any || dx.abs() > dy.abs()) {
                    self.press(start, input, now);
                    self.next = Some(p);
                    self.phase = Phase::Dragging;
                } else {
                    self.phase = Phase::Scrolling {
                        last: p,
                        speed: (0.0, 0.0),
                        at: now,
                    };
                    input.scroll -= dy;
                    input.scroll_x -= dx;
                }
            }
            Phase::Dragging if i == 0 => {
                // Not before the press was drawn where it happened.
                if input.pressed || self.next.is_some() {
                    self.next = Some(p);
                } else {
                    input.pointer = Some(p);
                }
            }
            Phase::Scrolling { last, speed, at } if i == 0 => {
                let (dx, dy) = (last.0 - p.0, last.1 - p.1);
                let dt = now.duration_since(*at).as_secs_f32().max(0.004);
                let keep = (-dt / 0.04).exp();
                speed.0 = speed.0 * keep + dx / dt * (1.0 - keep);
                speed.1 = speed.1 * keep + dy / dt * (1.0 - keep);
                (*last, *at) = (p, now);
                input.scroll += dy;
                input.scroll_x += dx;
            }
            Phase::Pinching { apart: was } if self.fingers.len() >= 2 => {
                let d = apart(self.fingers[0].1, self.fingers[1].1);
                let by = d / *was;
                if by > PINCH || by < 1.0 / PINCH {
                    // On top of what wasn't drawn yet.
                    input.pinch = Some(input.pinch.unwrap_or(1.0) * by);
                    *was = d;
                }
            }
            _ => {}
        }
    }

    pub fn up(&mut self, id: i32, input: &mut Input, now: Instant) {
        self.fingers.retain(|(i, _)| *i != id);
        match self.phase {
            Phase::Waiting { start, .. } => {
                self.press(start, input, now);
                self.release = true;
                self.phase = Phase::Idle;
            }
            // The first finger held it; another one doesn't take over.
            Phase::Dragging if self.fingers.is_empty() => {
                self.release = true;
                self.phase = Phase::Idle;
            }
            Phase::Scrolling { speed, at, .. } => {
                // A finger that rested before lifting doesn't flick.
                let rested = now.duration_since(at) > Duration::from_millis(80);
                let fast = speed.0.abs().max(speed.1.abs()) > FLICK;
                if fast && !rested && self.fingers.is_empty() {
                    self.phase = Phase::Gliding { speed, at: now };
                } else {
                    self.end();
                }
            }
            Phase::Pinching { .. } => {
                self.phase = Phase::Spent;
                if self.fingers.is_empty() {
                    self.end();
                }
            }
            Phase::Spent if self.fingers.is_empty() => self.end(),
            _ => {}
        }
    }

    /// The desktop took the fingers away (it moves the window, say).
    pub fn cancel(&mut self, input: &mut Input) {
        self.fingers.clear();
        self.next = None;
        self.release = false;
        self.phase = Phase::Idle;
        if input.down {
            // Let go, but nowhere: that clicks nothing.
            input.pointer = None;
            input.down = false;
            input.released = true;
        }
        self.leave = true;
    }

    /// Call often: holding and gliding happen without events. Returns whether
    /// there is something to draw.
    pub fn tick(&mut self, input: &mut Input, now: Instant) -> bool {
        match &mut self.phase {
            Phase::Waiting { start, since } if now.duration_since(*since) >= HOLD => {
                input.pointer = Some(*start);
                input.secondary = true;
                self.phase = Phase::Spent;
                true
            }
            Phase::Gliding { speed, at } => {
                let dt = now.duration_since(*at).as_secs_f32();
                if dt < 0.008 {
                    return false;
                }
                *at = now;
                input.scroll += speed.1 * dt;
                input.scroll_x += speed.0 * dt;
                let left = GLIDE.powf(dt);
                *speed = (speed.0 * left, speed.1 * left);
                if speed.0.abs().max(speed.1.abs()) < 20.0 {
                    self.end();
                }
                true
            }
            _ => false,
        }
    }

    /// Something happens by itself soon: [`Touch::tick`] has to be called.
    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Waiting { .. } | Phase::Gliding { .. })
    }

    /// A frame was drawn with the input so far. Returns whether another one
    /// has to follow, to let go of a tapped button say.
    pub fn frame_done(&mut self, input: &mut Input) -> bool {
        if let Some(p) = self.next.take() {
            input.pointer = Some(p);
            true
        } else if std::mem::take(&mut self.release) {
            input.down = false;
            input.released = true;
            self.leave = true;
            true
        } else if std::mem::take(&mut self.leave) {
            // No finger, nothing hovered.
            input.pointer = None;
            true
        } else {
            false
        }
    }

    fn press(&mut self, p: Pos, input: &mut Input, now: Instant) {
        input.pointer = Some(p);
        input.down = true;
        input.pressed = true;
        input.clicks = match self.tapped {
            Some((t, at, n)) if now.duration_since(t) < DOUBLE && apart(at, p) < 24.0 => {
                n.saturating_add(1)
            }
            _ => 1,
        };
        self.tapped = Some((now, p, input.clicks));
    }

    fn end(&mut self) {
        self.phase = Phase::Idle;
        self.leave = true;
    }
}

impl Ui<'_, '_> {
    /// A finger dragging in `r` moves what's there instead of scrolling.
    pub fn touch_drag(&mut self, r: Rect, drag: Drag) {
        if !self.blocked() {
            self.mem.touch_drags.push((r, drag));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Screen {
        touch: Touch,
        input: Input,
        mem: UiMemory,
        now: Instant,
    }

    impl Screen {
        fn new() -> Self {
            Self {
                touch: Touch::default(),
                input: Input::default(),
                mem: UiMemory::default(),
                now: Instant::now(),
            }
        }
        fn wait(&mut self, ms: u64) -> &mut Self {
            self.now += Duration::from_millis(ms);
            self
        }
        fn down(&mut self, id: i32, p: Pos) {
            self.touch.down(id, p, &mut self.input, self.now);
        }
        fn motion(&mut self, id: i32, p: Pos) {
            self.touch
                .motion(id, p, &mut self.input, &self.mem, self.now);
        }
        fn up(&mut self, id: i32) {
            self.touch.up(id, &mut self.input, self.now);
        }
        /// Draw a frame; returns what it saw.
        fn frame(&mut self) -> Input {
            let seen = self.input.clone();
            self.input.end_frame();
            self.touch.frame_done(&mut self.input);
            seen
        }
    }

    #[test]
    fn a_tap_is_a_click() {
        let mut s = Screen::new();
        s.down(0, (50.0, 50.0));
        assert!(!s.frame().pressed);
        s.wait(80).motion(0, (53.0, 48.0));
        s.up(0);
        let f = s.frame();
        assert!(f.pressed && f.down && !f.released);
        assert_eq!(f.pointer, Some((50.0, 50.0)));
        let f = s.frame();
        assert!(f.released && !f.down);
        assert_eq!(f.pointer, Some((50.0, 50.0)));
        assert_eq!(s.frame().pointer, None);
    }

    #[test]
    fn double_taps_count() {
        let mut s = Screen::new();
        for n in 1..=2 {
            s.wait(150).down(0, (50.0, 50.0 + 5.0 * n as f32));
            s.up(0);
            assert_eq!(s.frame().clicks, n);
            s.frame();
        }
        s.wait(600).down(0, (50.0, 50.0));
        s.up(0);
        assert_eq!(s.frame().clicks, 1);
    }

    #[test]
    fn holding_is_the_secondary_button() {
        let mut s = Screen::new();
        s.down(0, (50.0, 50.0));
        s.wait(300);
        assert!(!s.touch.tick(&mut s.input, s.now));
        s.wait(300);
        assert!(s.touch.tick(&mut s.input, s.now));
        assert!(s.frame().secondary);
        s.up(0);
        assert!(!s.frame().pressed);
        assert_eq!(s.frame().pointer, None);
    }

    #[test]
    fn dragging_scrolls_and_a_flick_glides() {
        let mut s = Screen::new();
        s.down(0, (50.0, 300.0));
        let mut scrolled = 0.0;
        for i in 1..=10 {
            s.wait(10).motion(0, (50.0, 300.0 - 15.0 * i as f32));
            let f = s.frame();
            assert!(!f.pressed);
            scrolled += f.scroll;
        }
        assert_eq!(scrolled, 150.0);
        s.up(0);
        s.wait(16);
        assert!(s.touch.tick(&mut s.input, s.now));
        assert!(s.frame().scroll > 5.0);
        // It comes to rest by itself.
        for _ in 0..300 {
            s.wait(16);
            s.touch.tick(&mut s.input, s.now);
            s.frame();
        }
        assert!(!s.touch.busy());
        assert_eq!(s.frame().pointer, None);
    }

    #[test]
    fn sliders_are_dragged_sideways_only() {
        let mut s = Screen::new();
        let r = Rect::new(0.0, 0.0, 100.0, 100.0);
        s.mem.touch_drags.push((r, Drag::Sideways));
        s.down(0, (50.0, 50.0));
        s.motion(0, (70.0, 52.0));
        let f = s.frame();
        assert!(f.pressed && f.pointer == Some((50.0, 50.0)));
        let f = s.frame();
        assert!(f.down && f.pointer == Some((70.0, 52.0)));
        s.up(0);
        assert!(s.input.down);
        s.frame();
        assert!(s.frame().released);

        let mut s = Screen::new();
        s.mem.touch_drags.push((r, Drag::Sideways));
        s.down(0, (50.0, 50.0));
        s.motion(0, (52.0, 80.0));
        let f = s.frame();
        assert!(!f.pressed && f.scroll == -30.0);
    }

    #[test]
    fn two_fingers_zoom() {
        let mut s = Screen::new();
        s.down(0, (100.0, 100.0));
        s.down(1, (200.0, 100.0));
        for x in [210.0, 230.0, 300.0] {
            s.motion(1, (x, 100.0));
        }
        assert!((s.frame().pinch.unwrap() - 2.0).abs() < 0.001);
        assert_eq!(s.frame().pinch, None);
        s.up(1);
        s.up(0);
        assert!(!s.frame().pressed);
    }
}
