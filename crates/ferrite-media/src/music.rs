//! The music player: a compact portrait window with the album art on top,
//! the title, how far the song is, and previous, play and next below.

use ferrite_ui::theme::text;
use ferrite_ui::{Color, FontWeight, Glyph, Image, Rect, Ui, space};

use crate::{Media, clock};
use std::path::Path;
use std::process::Command;
use std::sync::mpsc::{self, Receiver};

/// The window: album art across the width, with the controls under it.
pub const SIZE: (u32, u32) = (320, 500);
/// Space around the art, and what everything under it takes.
const MARGIN: f32 = 24.0;
const BELOW: f32 = 204.0;
const ART_RADIUS: f32 = 14.0;

/// Decode the MP3 picture independently of mpv's one-frame video output.
/// A missing picture or decoder leaves the usual mpv fallback in place.
pub(super) fn read_cover(path: &Path) -> Option<Receiver<Image>> {
    if !path.extension()?.eq_ignore_ascii_case("mp3") {
        return None;
    }
    let path = path.to_owned();
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("mp3-cover".into())
        .spawn(move || {
            if path.is_file()
                && let Some(img) = decode_cover(&path)
            {
                let _ = tx.send(img);
            }
        })
        .ok()?;
    Some(rx)
}

fn decode_cover(path: &Path) -> Option<Image> {
    const SIDE: usize = 640;
    let filter = format!("crop=min(iw\\,ih):min(iw\\,ih),scale={SIDE}:{SIDE}");
    let out = Command::new("ffmpeg")
        .args([
            "-nostdin",
            "-v",
            "quiet",
            "-protocol_whitelist",
            "file",
            "-f",
            "mp3",
            "-i",
        ])
        .arg(path)
        .args([
            "-map",
            "0:v:0",
            "-frames:v",
            "1",
            "-vf",
            &filter,
            "-pix_fmt",
            "rgba",
            "-f",
            "rawvideo",
            "pipe:1",
        ])
        .output()
        .ok()?;
    if !out.status.success() || out.stdout.len() != SIDE * SIDE * 4 {
        return None;
    }
    let radius = ART_RADIUS * SIDE as f32 / (SIZE.0 as f32 - 2.0 * MARGIN);
    Some(square(&out.stdout, SIDE, SIDE, radius))
}

/// The middle square of a `w`×`h` picture, with round corners.
fn square(px: &[u8], w: usize, h: usize, radius: f32) -> Image {
    let side = w.min(h);
    let (x0, y0) = ((w - side) / 2, (h - side) / 2);
    let mut out = Vec::with_capacity(side * side * 4);
    for y in 0..side {
        let row = ((y0 + y) * w + x0) * 4;
        out.extend_from_slice(&px[row..row + side * 4]);
    }
    let s = side as f32;
    for y in 0..side {
        for x in 0..side {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            // Distance past the corner's circle (0 away from the corners).
            let dx = (radius - fx).max(fx - (s - radius)).max(0.0);
            let dy = (radius - fy).max(fy - (s - radius)).max(0.0);
            if dx > 0.0 && dy > 0.0 {
                let cover = (radius - dx.hypot(dy) + 0.5).clamp(0.0, 1.0);
                let alpha = &mut out[(y * side + x) * 4 + 3];
                *alpha = (cover * *alpha as f32).round() as u8;
            }
        }
    }
    Image::from_rgba(side as u32, side as u32, out)
}

impl Media {
    /// Draw the cover anew when the song or the size changed.
    fn update_cover(&mut self, side: f32) {
        let Ok(p) = &self.player else { return };
        if !self.has_cover {
            return;
        }
        let k = ferrite_ui::canvas::scale();
        let want = (side * k).round() as i32;
        if self.frame.is_some() && self.frame_size == (want, want) {
            return;
        }
        let vw = p.int("dwidth").unwrap_or(1).max(1) as f32;
        let vh = p.int("dheight").unwrap_or(1).max(1) as f32;
        // Fill the square; what sticks out is cut off.
        let s = (want as f32 / vw).max(want as f32 / vh);
        let (dw, dh) = ((vw * s).round() as i32, (vh * s).round() as i32);
        if p.render(dw, dh, &mut self.buf) {
            self.frame = Some(square(&self.buf, dw as usize, dh as usize, ART_RADIUS * k));
            self.frame_size = (want, want);
        }
    }

    pub fn music_player(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let (w, h) = (ui.width(), ui.area.h);
        let active = self.picker.is_none();
        let art = (w - 2.0 * MARGIN)
            .min(h - MARGIN - BELOW)
            .clamp(120.0, 560.0)
            .round();
        let x = ((w - art) / 2.0).round();
        let y = (MARGIN + (h - MARGIN - art - BELOW).max(0.0) / 2.0).round();
        // Controls keep their width when the art gets small.
        let cw = art.max((w - 2.0 * MARGIN).min(272.0));
        let cx = ((w - cw) / 2.0).round();

        // ---- album art ----
        let cover = Rect::new(x, y, art, art);
        ui.shadow(cover, ART_RADIUS, ferrite_ui::elevation::MID);
        self.update_cover(art);
        match self
            .embedded
            .as_ref()
            .or_else(|| self.frame.as_ref().filter(|_| self.has_cover))
        {
            Some(img) => ui.image(img, cover),
            None => {
                ui.fill(cover, ART_RADIUS, t.accent.mix(t.bg, 0.5));
                let g = art * 0.4;
                ui.glyph(Glyph::Music, cover.center(g, g), Color::hex(0xffffff));
            }
        }

        // ---- song ----
        let mut y = cover.bottom() + 14.0;
        ui.text_center(
            &self.title,
            Rect::new(cx, y, cw, 24.0),
            text::TITLE3,
            FontWeight::Semibold,
            t.text,
        );
        y += 24.0;
        let artist = self
            .player
            .as_ref()
            .ok()
            .and_then(|p| p.string("metadata/by-key/Artist"));
        if let Some(artist) = artist {
            ui.text_center(
                &artist,
                Rect::new(cx, y, cw, 20.0),
                text::SMALL,
                FontWeight::Regular,
                t.text_dim,
            );
        }
        y += 20.0;

        // ---- how far ----
        let track = Rect::new(cx, y + 14.0, cw, 4.0);
        let frac = if self.dur > 0.0 {
            (self.pos / self.dur).clamp(0.0, 1.0) as f32
        } else {
            0.0
        };
        let hover = slider(ui, "seekbar", track, frac, t.accent, self.seeking);
        if active && hover && ui.input.pressed {
            self.seeking = true;
        }
        if self.seeking {
            if let (Some(p), Ok(pl)) = (ui.input.pointer, &self.player) {
                let f = ((p.0 - track.x) / track.w).clamp(0.0, 1.0);
                pl.command(&[
                    "seek",
                    &format!("{}", f * 100.0),
                    "absolute-percent+keyframes",
                ]);
            }
            if !ui.input.down {
                self.seeking = false;
            }
        }
        let times = Rect::new(cx, track.bottom() + 7.0, cw, 16.0);
        for (s, right) in [(self.pos, false), (self.dur, true)] {
            ui.text_in(
                &clock(s),
                times,
                text::CAPTION,
                FontWeight::Medium,
                t.text_dim,
                right,
            );
        }
        if self.playlist.len() > 1 {
            ui.text_center(
                &format!("{} of {}", self.index + 1, self.playlist.len()),
                times,
                text::CAPTION,
                FontWeight::Regular,
                t.text_faint,
            );
        }
        y = times.bottom() + 8.0;

        // ---- previous, play, next ----
        let mid = cx + cw / 2.0;
        let big = Rect::new(mid - 26.0, y, 52.0, 52.0);
        let (hov, clicked) = ui.interact_at("playpause", big);
        ui.fill(big, 26.0, if hov { t.accent_hover } else { t.accent });
        let icon = if self.paused {
            Glyph::Play
        } else {
            Glyph::Pause
        };
        ui.glyph(icon, big.center(24.0, 24.0), t.on_accent);
        if active && clicked {
            self.toggle();
        }
        let side = |dx: f32| Rect::new(mid + dx - 22.0, y + 4.0, 44.0, 44.0);
        if button(ui, "prev", Glyph::SkipBack, side(-72.0), 24.0, true) && active {
            self.back();
        }
        let more = self.index + 1 < self.playlist.len();
        if button(ui, "next", Glyph::SkipForward, side(72.0), 24.0, more) && active {
            self.step(1);
        }
        y += 52.0 + space::S;

        // ---- volume, open ----
        let silent = self.muted || self.volume < 1.0;
        let icon = if silent {
            Glyph::VolumeMute
        } else {
            Glyph::Volume
        };
        let mute = button(
            ui,
            "mute",
            icon,
            Rect::new(cx - 6.0, y, 28.0, 28.0),
            16.0,
            true,
        );
        let open = Rect::new(cx + cw - 22.0, y, 28.0, 28.0);
        let open = button(ui, "open", Glyph::FolderOpen, open, 16.0, true);
        let vt = Rect::new(cx + 32.0, y + 12.0, cw - 64.0, 4.0);
        let level = if silent {
            0.0
        } else {
            (self.volume / 100.0).clamp(0.0, 1.0) as f32
        };
        let hover = slider(ui, "volume", vt, level, t.text_dim, false);
        if !active {
            return;
        }
        if open {
            self.open_picker();
        }
        if let Ok(pl) = &self.player {
            if mute {
                pl.set("mute", if self.muted { "no" } else { "yes" });
            }
            if hover
                && ui.input.down
                && !self.seeking
                && let Some(p) = ui.input.pointer
            {
                let f = ((p.0 - vt.x) / vt.w).clamp(0.0, 1.0) * 100.0;
                pl.set("volume", &format!("{f:.0}"));
                pl.set("mute", "no");
            }
            if ui.input.scroll != 0.0 {
                let v = (self.volume - ui.input.scroll as f64 / 6.0).clamp(0.0, 100.0);
                pl.set("volume", &format!("{v:.0}"));
            }
        }
    }

    /// Back to the start of the song, or to the one before when it has only
    /// just begun.
    fn back(&mut self) {
        if self.index == 0 || self.pos > 3.0 {
            if let Ok(p) = &self.player {
                p.command(&["seek", "0", "absolute"]);
            }
        } else {
            self.step(-1);
        }
    }
}

/// A thin bar filled up to `frac`; returns whether the pointer is on it.
fn slider(ui: &mut Ui, id: &str, track: Rect, frac: f32, color: Color, held: bool) -> bool {
    let hit = Rect::new(track.x - 6.0, track.y - 9.0, track.w + 12.0, track.h + 18.0);
    ui.touch_drag(hit, ferrite_ui::Drag::Sideways);
    let (hover, _) = ui.interact_at(id, hit);
    let rest = ui.theme.text.with_alpha(40);
    ui.fill(track, 2.0, rest);
    let done = track.w * frac;
    ui.fill(Rect::new(track.x, track.y, done, track.h), 2.0, color);
    if hover || held {
        let knob = Rect::new(track.x + done - 6.0, track.y - 4.0, 12.0, 12.0);
        let c = ui.theme.text;
        ui.fill(knob, 6.0, c);
    }
    hover
}

/// A round icon button; returns whether it was clicked.
fn button(ui: &mut Ui, id: &str, g: Glyph, r: Rect, size: f32, enabled: bool) -> bool {
    let (hover, clicked) = ui.interact_at(id, r);
    let fg = ui.theme.text;
    if hover && enabled {
        ui.fill(r, r.w / 2.0, fg.with_alpha(26));
    }
    ui.glyph(
        g,
        r.center(size, size),
        if enabled { fg } else { fg.with_alpha(70) },
    );
    clicked && enabled
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "requires FFmpeg with MP3 encoding"]
    fn reads_embedded_mp3_art_without_a_video_player() {
        let dir = std::env::temp_dir().join(format!("ferrite-art-{}", std::process::id()));
        std::fs::create_dir(&dir).unwrap();
        let path = dir.join("song with spaces.MP3");
        for (codec, version) in [("mjpeg", "3"), ("png", "4")] {
            let status = Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "error",
                    "-f",
                    "lavfi",
                    "-i",
                    "sine=duration=1",
                    "-f",
                    "lavfi",
                    "-i",
                    "color=red:s=360x200",
                    "-map",
                    "0:a",
                    "-map",
                    "1:v",
                    "-frames:v",
                    "1",
                    "-c:v",
                    codec,
                    "-disposition:v",
                    "attached_pic",
                    "-id3v2_version",
                    version,
                    "-metadata:s:v",
                    "comment=Cover (front)",
                    "-n",
                ])
                .arg(&path)
                .status()
                .unwrap();
            assert!(status.success());
            let image = read_cover(&path)
                .unwrap()
                .recv_timeout(std::time::Duration::from_secs(10))
                .unwrap();
            let center = (image.width * (image.height / 2) + image.width / 2) as usize * 4;
            assert!(image.data[center] > 240 && image.data[center + 1] < 15);
            assert_eq!(image.data[3], 0);
            std::fs::remove_file(&path).unwrap();
        }
        std::fs::remove_dir(dir).unwrap();
    }

    #[test]
    fn cover_is_square_with_round_corners() {
        let px = vec![255u8; 40 * 20 * 4];
        let img = square(&px, 40, 20, 5.0);
        assert_eq!((img.width, img.height), (20, 20));
        assert_eq!(img.data[3], 0); // the corner
        assert_eq!(img.data[(10 * 20 + 10) * 4 + 3], 255); // the middle
        assert_eq!(img.data[10 * 4 + 3], 255); // the top edge
    }
}
