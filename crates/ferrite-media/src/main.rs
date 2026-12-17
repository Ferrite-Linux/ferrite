//! Media: play video and music. Videos get a wide window; music a compact
//! portrait player (see music.rs).

mod mpv;
mod music;
mod remote;

use std::path::{Path, PathBuf};
use std::time::Instant;

use ferrite_ui::picker::{FilePicker, Picked};
use ferrite_ui::theme::text;
use ferrite_ui::{App, Color, FontWeight, Glyph, Image, Key, Rect, Ui, WindowOptions, space};

const EXTS: &[&str] = &[
    "mp4", "mkv", "webm", "mov", "avi", "m4v", "ogv", "mpg", "mpeg", "ts", "wmv", "flv", "3gp",
    "mp3", "flac", "ogg", "oga", "opus", "wav", "m4a", "aac", "wma", "aiff", "ape", "mka",
];
/// Of those, music.
const AUDIO: &[&str] = &[
    "mp3", "flac", "ogg", "oga", "opus", "wav", "m4a", "aac", "wma", "aiff", "ape", "mka",
];
const BAR_H: f32 = 84.0;

struct Media {
    remote: Option<remote::Remote>,
    player: Result<mpv::Player, String>,
    playlist: Vec<PathBuf>,
    index: usize,
    frame: Option<Image>,
    buf: Vec<u8>,
    /// The size the last frame was drawn at.
    frame_size: (i32, i32),
    error: Option<String>,
    picker: Option<FilePicker>,
    /// Controls show while the pointer moves, then hide over video.
    last_motion: Instant,
    last_pointer: Option<(f32, f32)>,
    fullscreen: bool,
    seeking: bool,
    // Cached from mpv each poll.
    pos: f64,
    /// The position last drawn.
    drawn_pos: f64,
    /// When the file was loaded: its cover comes shortly after.
    loaded: Option<Instant>,
    dur: f64,
    paused: bool,
    volume: f64,
    muted: bool,
    has_video: bool,
    /// The music file has a cover (mpv shows it as a one-frame video).
    has_cover: bool,
    embedded: Option<Image>,
    cover_rx: Option<std::sync::mpsc::Receiver<Image>>,
    title: String,
}

fn is_media(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| EXTS.contains(&e.to_ascii_lowercase().as_str()))
}

fn is_audio(p: &Path) -> bool {
    p.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| AUDIO.contains(&e.to_ascii_lowercase().as_str()))
}

fn clock(s: f64) -> String {
    let s = s.max(0.0) as u64;
    if s >= 3600 {
        format!("{}:{:02}:{:02}", s / 3600, s / 60 % 60, s % 60)
    } else {
        format!("{}:{:02}", s / 60, s % 60)
    }
}

impl Media {
    fn new(files: Vec<PathBuf>) -> Self {
        let mut m = Self {
            remote: None,
            player: mpv::Player::new(),
            playlist: Vec::new(),
            index: 0,
            frame: None,
            buf: Vec::new(),
            frame_size: (0, 0),
            error: None,
            picker: None,
            last_motion: Instant::now(),
            last_pointer: None,
            fullscreen: false,
            seeking: false,
            pos: 0.0,
            drawn_pos: 0.0,
            loaded: None,
            dur: 0.0,
            paused: true,
            volume: 100.0,
            muted: false,
            has_video: false,
            has_cover: false,
            embedded: None,
            cover_rx: None,
            title: String::new(),
        };
        match files.len() {
            0 => {}
            1 => m.reopen(&files[0]),
            _ => {
                m.playlist = files;
                m.play();
            }
        }
        m
    }

    /// Music is playing (or about to): the compact player.
    fn music(&self) -> bool {
        self.playlist.get(self.index).is_some_and(|p| is_audio(p))
    }

    fn open_picker(&mut self) {
        let dir = self
            .playlist
            .get(self.index)
            .and_then(|p| p.parent())
            .map(Path::to_path_buf)
            .unwrap_or_else(|| ferrite_ui::picker::user_dir("VIDEOS"));
        self.picker = Some(FilePicker::open("Open media", EXTS, Some(dir)));
    }

    fn play(&mut self) {
        let Some(p) = self.playlist.get(self.index).cloned() else {
            return;
        };
        self.error = None;
        self.frame = None;
        self.loaded = None;
        self.has_cover = false;
        self.embedded = None;
        // Dropping the previous receiver discards late results after a skip.
        self.cover_rx = music::read_cover(&p);
        self.title = p
            .file_stem()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        if let Ok(pl) = &self.player {
            pl.load(&p.to_string_lossy());
        }
    }

    fn step(&mut self, d: isize) {
        if self.playlist.is_empty() {
            return;
        }
        let n = self.playlist.len() as isize;
        let next = self.index as isize + d;
        if !(0..n).contains(&next) {
            return;
        }
        self.index = next as usize;
        self.play();
    }

    fn toggle(&mut self) {
        if let Ok(p) = &self.player {
            // At the end: start over.
            if self.dur > 0.0 && self.pos >= self.dur - 0.5 && self.paused {
                p.command(&["seek", "0", "absolute"]);
            }
            p.set("pause", if self.paused { "no" } else { "yes" });
        }
    }

    fn seek(&self, by: f64) {
        if let Ok(p) = &self.player {
            p.command(&["seek", &format!("{by}"), "relative+exact"]);
        }
    }
}

impl App for Media {
    fn title(&self) -> Option<String> {
        Some(if self.title.is_empty() {
            "Media".into()
        } else {
            format!("{} — Media", self.title)
        })
    }

    fn fullscreen(&self) -> Option<bool> {
        Some(self.fullscreen && !self.music())
    }

    fn window_size(&self) -> Option<(u32, u32)> {
        Some(if self.music() {
            music::SIZE
        } else {
            (960, 600)
        })
    }

    fn wants_frames(&self) -> bool {
        self.player.is_ok() && !self.paused && self.has_video
    }

    fn poll(&mut self) -> bool {
        if let Some(cmd) = self.remote.as_ref().and_then(|r| r.rx.try_recv().ok()) {
            match cmd {
                remote::Command::Previous => self.step(-1),
                remote::Command::Next => self.step(1),
                remote::Command::Toggle => self.toggle(),
            }
        }
        let music = self.music();
        let Ok(p) = &self.player else { return false };
        let mut redraw = false;
        for e in p.events() {
            match e {
                mpv::Happened::Loaded => {
                    // Without a title tag mpv gives the file name; ours is
                    // that without the ending.
                    let file = p.string("filename");
                    if let Some(t) = p
                        .string("media-title")
                        .filter(|t| !t.is_empty() && Some(t) != file.as_ref())
                    {
                        self.title = t;
                    }
                    self.loaded = Some(Instant::now());
                    redraw = true;
                }
                mpv::Happened::Ended { error } => {
                    if let Some(e) = error {
                        self.error = Some(format!("This file can't be played: {e}"));
                    }
                    redraw = true;
                }
            }
        }
        let pos = p.double("time-pos").unwrap_or(0.0);
        let dur = p.double("duration").unwrap_or(0.0);
        let paused = p.flag("pause").unwrap_or(true);
        // keep-open pauses at the end: move on through the playlist.
        if p.flag("eof-reached").unwrap_or(false)
            && self.index + 1 < self.playlist.len()
            && !self.seeking
        {
            self.index += 1;
            self.play();
            return true;
        }
        if let Some(rx) = &self.cover_rx {
            match rx.try_recv() {
                Ok(img) => {
                    self.embedded = Some(img);
                    self.cover_rx = None;
                    redraw = true;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.cover_rx = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let picture = p.int("dwidth").unwrap_or(0) > 0;
        self.has_video = picture && !music;
        self.has_cover = picture && music && self.loaded.is_some() && self.embedded.is_none();
        self.volume = p.double("volume").unwrap_or(100.0);
        self.muted = p.flag("mute").unwrap_or(false);
        if (pos - self.drawn_pos).abs() > 0.2 || dur != self.dur || paused != self.paused {
            redraw = true;
        }
        self.pos = pos;
        self.dur = dur;
        self.paused = paused;
        if let Some(remote) = &self.remote {
            remote.update(
                if self.error.is_none() {
                    &self.title
                } else {
                    ""
                },
                paused,
            );
        }
        // mpv doesn't say when a cover replaced the one before: draw it anew
        // for a moment after the song changed.
        let new_cover =
            self.has_cover && self.loaded.is_some_and(|l| l.elapsed().as_secs_f32() < 1.5);
        if p.frame_ready() || new_cover {
            redraw = true;
            self.frame_size = (0, 0); // draw anew in frame()
        }
        if !self.paused
            && self.last_motion.elapsed().as_secs_f32() > 2.5
            && self.last_motion.elapsed().as_secs_f32() < 3.0
        {
            redraw = true;
        }
        redraw
    }

    fn frame(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        self.drawn_pos = self.pos;
        let (w, h) = (ui.width(), ui.area.h);
        let full = Rect::new(0.0, 0.0, w, h);
        ui.fill(
            full,
            0.0,
            if self.has_video {
                Color::hex(0x000000)
            } else {
                t.bg
            },
        );
        if ui.input.pointer != self.last_pointer {
            self.last_pointer = ui.input.pointer;
            self.last_motion = Instant::now();
        }
        let modal = self.picker.is_some();
        let music = self.music() && self.player.is_ok();
        let show_controls = !self.has_video
            || self.paused
            || self.last_motion.elapsed().as_secs_f32() < 2.5
            || ui.input.pointer.is_some_and(|p| p.1 > h - BAR_H);
        let video_area = if self.has_video && !show_controls {
            full
        } else {
            Rect::new(0.0, 0.0, w, h - if self.has_video { 0.0 } else { BAR_H })
        };

        // ---- picture ----
        match &self.player {
            Err(e) => {
                let e = e.clone();
                ui.scope(full.shrink(space::XXL), |ui| {
                    ui.empty_state("Can't play media", &e)
                });
            }
            Ok(p) => {
                if self.has_video {
                    let vw = p.int("dwidth").unwrap_or(16) as f32;
                    let vh = p.int("dheight").unwrap_or(9) as f32;
                    let s = (video_area.w / vw).min(video_area.h / vh);
                    let (dw, dh) = ((vw * s).round() as i32, (vh * s).round() as i32);
                    if (self.frame_size != (dw, dh) || self.frame.is_none())
                        && p.render(dw, dh, &mut self.buf)
                    {
                        self.frame = Some(Image::from_rgba(
                            dw as u32,
                            dh as u32,
                            std::mem::take(&mut self.buf),
                        ));
                        self.frame_size = (dw, dh);
                    }
                    if let Some(img) = &self.frame {
                        let r = Rect::new(
                            (w - img.width as f32) / 2.0,
                            (h - img.height as f32) / 2.0,
                            img.width as f32,
                            img.height as f32,
                        );
                        ui.image(img, r);
                    }
                } else if music {
                    // Drawn below.
                } else {
                    ui.scope(video_area.shrink(space::XXL), |ui| {
                        ui.empty_state(
                            "Nothing playing",
                            "Open a video or some music, or double-click one in Files.",
                        )
                    });
                    let bw = ui.button_width("Open…");
                    let r = Rect::new(
                        (w - bw) / 2.0,
                        video_area.h / 2.0 + 60.0,
                        bw,
                        ferrite_ui::size::CONTROL,
                    );
                    if ui.button_at("Open…", r, ferrite_ui::ButtonKind::Primary, true) {
                        self.picker = Some(FilePicker::open(
                            "Open media",
                            EXTS,
                            Some(ferrite_ui::picker::user_dir("VIDEOS")),
                        ));
                    }
                }
            }
        }
        if music {
            self.music_player(ui);
        }
        if self.player.is_ok()
            && let Some(e) = &self.error
        {
            ui.banner(e, true);
        }

        // ---- keys ----
        if !modal {
            if ui.input.text == " "
                || ui.input.text == "k"
                || ui.input.key(Key::Enter) && !self.playlist.is_empty()
            {
                self.toggle();
            }
            if ui.input.key(Key::Right) || ui.input.text == "l" {
                self.seek(if ui.input.mods.shift { 60.0 } else { 5.0 });
            }
            if ui.input.key(Key::Left) || ui.input.text == "j" {
                self.seek(if ui.input.mods.shift { -60.0 } else { -5.0 });
            }
            if let Ok(p) = &self.player {
                if ui.input.key(Key::Up) {
                    p.set("volume", &format!("{}", (self.volume + 5.0).min(130.0)));
                }
                if ui.input.key(Key::Down) {
                    p.set("volume", &format!("{}", (self.volume - 5.0).max(0.0)));
                }
                if ui.input.text == "m" {
                    p.set("mute", if self.muted { "no" } else { "yes" });
                }
            }
            if !music && (ui.input.text == "f" || ui.input.key(Key::F11)) {
                self.fullscreen = !self.fullscreen;
            }
            if ui.input.key(Key::Escape) && self.fullscreen {
                self.fullscreen = false;
            }
            if ui.input.key(Key::PageDown) || ui.input.text == "n" {
                self.step(1);
            }
            if ui.input.key(Key::PageUp) || ui.input.text == "p" {
                self.step(-1);
            }
            if ui.input.ctrl('o') {
                self.open_picker();
            }
            // Click toggles, double-click fullscreen.
            if ui.input.pressed
                && ui.input.pointer.is_some_and(|p| p.1 < h - BAR_H)
                && self.has_video
            {
                if ui.input.double_clicked() {
                    self.fullscreen = !self.fullscreen;
                    self.toggle();
                } else {
                    self.toggle();
                }
            }
        }

        // ---- controls ----
        if show_controls && !music && self.player.is_ok() {
            let bar = Rect::new(0.0, h - BAR_H, w, BAR_H);
            if self.has_video {
                // Fade into the video.
                for i in 0..8 {
                    let a = (i as f32 / 8.0 * 200.0) as u8;
                    ui.fill(
                        Rect::new(0.0, bar.y - 40.0 + i as f32 * 15.5, w, 16.0),
                        0.0,
                        Color::hex(0x000000).with_alpha(a),
                    );
                }
            } else {
                ui.fill(bar, 0.0, t.chrome);
                ui.fill(Rect::new(0.0, bar.y, w, 1.0), 0.0, t.separator);
            }
            // Seek bar.
            let sx = space::XL + 60.0;
            let sw = w - 2.0 * sx;
            let track = Rect::new(sx, bar.y + 18.0, sw, 4.0);
            let hit = Rect::new(track.x - 6.0, track.y - 10.0, track.w + 12.0, 24.0);
            let (hov, _) = ui.interact_at("seekbar", hit);
            let frac = if self.dur > 0.0 {
                (self.pos / self.dur).clamp(0.0, 1.0) as f32
            } else {
                0.0
            };
            ui.fill(track, 2.0, Color::hex(0xffffff).with_alpha(50));
            ui.fill(
                Rect::new(track.x, track.y, track.w * frac, track.h),
                2.0,
                t.accent,
            );
            if hov || self.seeking {
                ui.fill(
                    Rect::new(track.x + track.w * frac - 7.0, track.y - 5.0, 14.0, 14.0),
                    7.0,
                    Color::hex(0xffffff),
                );
            }
            ui.touch_drag(
                Rect::new(track.x, track.y - 12.0, track.w, 28.0),
                ferrite_ui::Drag::Sideways,
            );
            if hov && ui.input.pressed {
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
            let fg = if self.has_video {
                Color::hex(0xffffff)
            } else {
                t.text
            };
            let dim = if self.has_video {
                Color::hex(0xffffff).with_alpha(190)
            } else {
                t.text_dim
            };
            ui.text_in(
                &clock(self.pos),
                Rect::new(space::XL, track.y - 9.0, 56.0, 22.0),
                text::CAPTION,
                FontWeight::Medium,
                dim,
                false,
            );
            ui.text_in(
                &clock(self.dur),
                Rect::new(w - space::XL - 56.0, track.y - 9.0, 56.0, 22.0),
                text::CAPTION,
                FontWeight::Medium,
                dim,
                true,
            );
            // Buttons.
            let cy = bar.y + 38.0;
            let mid = w / 2.0;
            let big = Rect::new(mid - 22.0, cy - 2.0, 44.0, 44.0);
            let (bh, bc) = ui.interact_at("playpause", big);
            ui.fill(big, 22.0, if bh { t.accent_hover } else { t.accent });
            ui.glyph(
                if self.paused {
                    Glyph::Play
                } else {
                    Glyph::Pause
                },
                big.center(22.0, 22.0),
                t.on_accent,
            );
            if bc {
                self.toggle();
            }
            let small = |ui: &mut Ui, id: &str, g: Glyph, r: Rect, enabled: bool| -> bool {
                let (hov, c) = ui.interact_at(id, r);
                if hov && enabled {
                    ui.fill(r, 18.0, Color::hex(0xffffff).with_alpha(30));
                }
                ui.glyph(
                    g,
                    r.center(20.0, 20.0),
                    if enabled { fg } else { dim.with_alpha(80) },
                );
                c && enabled
            };
            if small(
                ui,
                "prev",
                Glyph::SkipBack,
                Rect::new(mid - 80.0, cy + 2.0, 36.0, 36.0),
                self.index > 0,
            ) {
                self.step(-1);
            }
            if small(
                ui,
                "next",
                Glyph::SkipForward,
                Rect::new(mid + 44.0, cy + 2.0, 36.0, 36.0),
                self.index + 1 < self.playlist.len(),
            ) {
                self.step(1);
            }
            // Left: open and the title.
            if small(
                ui,
                "open",
                Glyph::FolderOpen,
                Rect::new(space::L, cy + 2.0, 36.0, 36.0),
                true,
            ) {
                self.open_picker();
            }
            if self.has_video {
                ui.text_in(
                    &self.title,
                    Rect::new(space::L + 44.0, cy + 2.0, mid - 140.0, 36.0),
                    text::SMALL,
                    FontWeight::Medium,
                    fg,
                    false,
                );
            } else if self.playlist.len() > 1 {
                ui.text_in(
                    &format!("{} of {}", self.index + 1, self.playlist.len()),
                    Rect::new(space::L + 44.0, cy + 2.0, mid - 140.0, 36.0),
                    text::SMALL,
                    FontWeight::Regular,
                    dim,
                    false,
                );
            }
            // Right: volume, fullscreen.
            let mut rx = w - space::L - 36.0;
            if self.has_video
                && small(
                    ui,
                    "fs",
                    Glyph::Fullscreen,
                    Rect::new(rx, cy + 2.0, 36.0, 36.0),
                    true,
                )
            {
                self.fullscreen = !self.fullscreen;
            }
            if self.has_video {
                rx -= 40.0;
            }
            let vol_w = 90.0;
            let vt = Rect::new(rx - vol_w - 4.0, cy + 18.0, vol_w, 4.0);
            ui.fill(vt, 2.0, Color::hex(0xffffff).with_alpha(50));
            let vf = if self.muted {
                0.0
            } else {
                (self.volume / 100.0).clamp(0.0, 1.3) as f32 / 1.3
            };
            ui.fill(Rect::new(vt.x, vt.y, vt.w * vf, vt.h), 2.0, fg);
            let vhit = Rect::new(vt.x - 4.0, vt.y - 10.0, vt.w + 8.0, 24.0);
            ui.touch_drag(vhit, ferrite_ui::Drag::Sideways);
            let (vh, _) = ui.interact_at("volume", vhit);
            if vh
                && ui.input.down
                && let (Some(p), Ok(pl)) = (ui.input.pointer, &self.player)
            {
                let f = ((p.0 - vt.x) / vt.w).clamp(0.0, 1.0) * 130.0;
                pl.set("volume", &format!("{f:.0}"));
                pl.set("mute", "no");
            }
            if small(
                ui,
                "mute",
                if self.muted || self.volume < 1.0 {
                    Glyph::VolumeMute
                } else {
                    Glyph::Volume
                },
                Rect::new(vt.x - 42.0, cy + 2.0, 36.0, 36.0),
                true,
            ) && let Ok(pl) = &self.player
            {
                pl.set("mute", if self.muted { "no" } else { "yes" });
            }
        }
        if self.has_video && !self.paused {
            // Hide the bar after a while (redraws come with frames anyway).
            ui.mem.animating = self.last_motion.elapsed().as_secs_f32() < 3.0;
        }

        if let Some(p) = &mut self.picker {
            match ui.file_picker(p) {
                Picked::Cancel => self.picker = None,
                Picked::Path(path) => {
                    self.picker = None;
                    self.reopen(&path);
                }
                Picked::Nothing => {}
            }
        }
    }
}

impl Media {
    /// Play `path`, with the rest of its folder after it.
    fn reopen(&mut self, path: &Path) {
        let mut list: Vec<PathBuf> = path
            .parent()
            .and_then(|d| std::fs::read_dir(d).ok())
            .map(|rd| {
                rd.flatten()
                    .map(|e| e.path())
                    // Music goes on with music, videos with videos.
                    .filter(|x| is_media(x) && is_audio(x) == is_audio(path))
                    .collect()
            })
            .unwrap_or_default();
        list.sort();
        if !list.iter().any(|x| x == path) {
            list = vec![path.to_path_buf()];
        }
        self.index = list.iter().position(|x| x == path).unwrap_or(0);
        self.playlist = list;
        self.play();
    }
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--screenshot") {
        let dir = PathBuf::from(args.get(i + 1).cloned().unwrap_or_else(|| ".".into()));
        let _ = std::fs::create_dir_all(&dir);
        let mut app = Media::new(Vec::new());
        app.playlist = vec![
            PathBuf::from("/music/Evening.flac"),
            PathBuf::from("/music/Morning.flac"),
        ];
        app.title = "Evening".into();
        app.dur = 214.0;
        app.pos = 81.0;
        app.paused = false;
        let (w, h) = music::SIZE;
        let _ = ferrite_ui::render_png(&mut app, w, h, &dir.join("media.png"));
        app.open_picker();
        let _ = ferrite_ui::render_png(&mut app, w, h, &dir.join("media-open.png"));
        // With a test video from mpv's built-in generator, if asked.
        if let Some(url) = args.get(i + 2) {
            let mut app = Media::new(Vec::new());
            app.playlist = vec![PathBuf::from(url)];
            app.play();
            for _ in 0..30 {
                std::thread::sleep(std::time::Duration::from_millis(100));
                app.poll();
            }
            app.last_motion = Instant::now();
            let (w, h) = app.window_size().unwrap_or((960, 600));
            let _ = ferrite_ui::render_png(&mut app, w, h, &dir.join("media-file.png"));
        }
        return;
    }
    let files: Vec<PathBuf> = args
        .iter()
        .filter(|a| !a.starts_with('-'))
        .map(|a| ferrite_desktop::uri_to_path(a).unwrap_or_else(|| PathBuf::from(a)))
        .map(|p| std::path::absolute(&p).unwrap_or(p))
        .collect();
    let options = WindowOptions {
        title: "Media".into(),
        app_id: "org.ferrite.Media".into(),
        size: (960, 600),
        fullscreen: false,
    };
    let mut app = Media::new(files);
    app.remote = remote::Remote::start().ok();
    if let Err(e) = ferrite_ui::run(Box::new(app), options) {
        eprintln!("ferrite-media: {e}");
        std::process::exit(1);
    }
}
