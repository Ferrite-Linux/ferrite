//! ferrite-settings: the desktop's Settings app.
//!
//! Desktop settings are saved to ~/.config/ferrite/desktop.toml, which the
//! compositor watches and applies at once. System settings (time zone,
//! Wi-Fi) go through timedatectl and nmcli.
//!
//!   ferrite-settings [PAGE]            PAGE: appearance, displays, sound,
//!                                      power, network, bluetooth, printers,
//!                                      input, shortcuts, notifications,
//!                                      accessibility, users, time, about
//!   ferrite-settings --screenshot DIR  render every page to DIR/*.png

mod backup;
mod bookmarks;
mod pages;
mod system;
mod welcome;

use std::collections::HashMap;
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use ferrite_config::{ACCENTS, Config, OutputsInfo, WALLPAPERS};
use ferrite_ui::theme::text;
use ferrite_ui::{
    App, ButtonKind, Color, FontWeight, Glyph, Hue, Image, Key, Rect, Theme, Ui, WindowOptions,
    canvas, check_mark, elevation, radius, size, space,
};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Page {
    Welcome,
    Appearance,
    Displays,
    Sound,
    Power,
    Network,
    Bluetooth,
    Printers,
    Input,
    Shortcuts,
    Notifications,
    Accessibility,
    Users,
    Time,
    About,
}

use ferrite_ui::search::page_details;

const PAGES: [(Page, &str); 15] = [
    (Page::Welcome, "welcome"),
    (Page::Appearance, "appearance"),
    (Page::Displays, "displays"),
    (Page::Sound, "sound"),
    (Page::Power, "power"),
    (Page::Network, "network"),
    (Page::Bluetooth, "bluetooth"),
    (Page::Printers, "printers"),
    (Page::Input, "input"),
    (Page::Shortcuts, "shortcuts"),
    (Page::Notifications, "notifications"),
    (Page::Accessibility, "accessibility"),
    (Page::Users, "users"),
    (Page::Time, "time"),
    (Page::About, "about"),
];

/// Keyboard layouts offered without typing: (xkb name, label).
const LAYOUTS: [(&str, &str); 8] = [
    ("us", "English (US)"),
    ("gb", "English (UK)"),
    ("de", "German"),
    ("fr", "French"),
    ("es", "Spanish"),
    ("it", "Italian"),
    ("ro", "Romanian"),
    ("pl", "Polish"),
];

/// A command running in the background, with its result to come.
type Job = Option<Receiver<Result<String, String>>>;

fn job(f: impl FnOnce() -> Result<String, String> + Send + 'static) -> Job {
    let (tx, rx) = channel();
    std::thread::spawn(move || {
        let _ = tx.send(f());
    });
    Some(rx)
}

/// How long a status message stays up.
const MESSAGE_TIME: Duration = Duration::from_secs(4);

pub struct Settings {
    setup: welcome::Setup,
    picking_source: bool,
    search: String,
    hit: usize,
    highlight: Option<&'static str>,
    page: Page,
    /// The hardware and system pages' state (pages.rs).
    x: pages::Extra,
    cfg: Config,
    outputs: OutputsInfo,
    /// Result of the last action, shown as a small banner: (text, ok, when).
    message: Option<(String, bool, Instant)>,
    /// Scroll offset of the page, and how tall it was last frame.
    scroll: f32,
    content_h: f32,
    // Appearance
    picture: String,
    thumbs: HashMap<String, Image>,
    // Displays
    mode_open: Option<String>,
    // Input
    layout: String,
    variant: String,
    custom_layout: bool,
    speed: f32,
    // Network
    net: Job,
    devices: Vec<system::NetDevice>,
    wifi: Vec<system::Wifi>,
    wifi_selected: Option<String>,
    wifi_password: String,
    net_action: Job,
    // Time
    tz_query: String,
    timezones: Vec<String>,
    timezone: String,
    ntp: bool,
    tz_action: Job,
    // About
    about: Vec<(String, String)>,
    about_job: Job,
}

impl Settings {
    fn new(page: Page) -> Self {
        let cfg = Config::load();
        let custom_layout = !LAYOUTS.iter().any(|(l, _)| *l == cfg.input.keyboard_layout)
            || !cfg.input.keyboard_variant.is_empty();
        let mut s = Self {
            setup: Default::default(),
            picking_source: false,
            search: String::new(),
            hit: 0,
            highlight: None,
            page,
            x: pages::Extra::default(),
            picture: if cfg.appearance.wallpaper.contains('/') {
                cfg.appearance.wallpaper.clone()
            } else {
                String::new()
            },
            thumbs: HashMap::new(),
            mode_open: None,
            layout: cfg.input.keyboard_layout.clone(),
            variant: cfg.input.keyboard_variant.clone(),
            custom_layout,
            speed: cfg.input.pointer_speed as f32,
            cfg,
            outputs: OutputsInfo::load(),
            message: None,
            scroll: 0.0,
            content_h: 0.0,
            net: None,
            devices: Vec::new(),
            wifi: Vec::new(),
            wifi_selected: None,
            wifi_password: String::new(),
            net_action: None,
            tz_query: String::new(),
            timezones: Vec::new(),
            timezone: String::new(),
            ntp: false,
            tz_action: None,
            about: Vec::new(),
            about_job: None,
        };
        s.open(page);
        s
    }

    fn open(&mut self, page: Page) {
        self.highlight = None;
        let leaving = self.page;
        self.page = page;
        self.message = None;
        self.scroll = 0.0;
        match page {
            Page::Welcome => self.load_choices(),
            Page::Displays => self.outputs = OutputsInfo::load(),
            Page::Network => self.net = job(system::network_scan),
            Page::Time => {
                if self.timezones.is_empty() {
                    self.timezones = system::timezones();
                }
                self.timezone = system::timezone();
                self.ntp = system::ntp();
            }
            Page::About if self.about.is_empty() => {
                self.about = system::about_quick();
                self.about_job = job(system::about_slow);
            }
            _ => {}
        }
        self.page_changed(leaving);
    }

    fn say(&mut self, text: impl Into<String>, ok: bool) {
        self.message = Some((text.into(), ok, Instant::now()));
    }

    fn save(&mut self) {
        if let Err(e) = self.cfg.save() {
            self.say(format!("Couldn't save settings: {e}"), false);
        }
    }

    fn sidebar(&mut self, ui: &mut Ui, r: Rect) {
        let t = ui.theme.clone();
        ui.fill(r, 0.0, t.chrome);
        ui.fill(Rect::new(r.right() - 1.0, r.y, 1.0, r.h), 0.0, t.separator);
        let pad = space::M;
        let field = Rect::new(r.x + pad, r.y + 18., r.w - 2. * pad, size::CONTROL);
        let id = ferrite_ui::ui::id("Find settings");
        if ui.input.ctrl('f') {
            ui.mem.focus = Some(id);
        }
        if ui.search_field("Find settings", field, &mut self.search, "Find settings") {
            self.hit = 0;
        }
        let focused = ui.mem.focus == Some(id);
        if focused && ui.input.key(Key::Escape) {
            self.search.clear();
            ui.mem.focus = None;
        }
        let mut y = r.y + 62.;
        if !self.search.trim().is_empty() {
            let hits: Vec<_> = ferrite_ui::search::find(&self.search)
                .into_iter()
                .filter_map(|d| PAGES.iter().find(|p| p.1 == d.page).map(|page| (d, page)))
                .collect();
            if hits.is_empty() {
                ui.text_in(
                    "No matching settings",
                    Rect::new(r.x + pad, y, r.w - 2. * pad, 32.),
                    text::SMALL,
                    FontWeight::Regular,
                    t.text_dim,
                    false,
                );
            }
            if focused && ui.input.key(Key::Down) {
                self.hit += 1;
            }
            if focused && ui.input.key(Key::Up) {
                self.hit = self.hit.saturating_sub(1);
            }
            self.hit = self.hit.min(hits.len().saturating_sub(1));
            let rows = ((r.bottom() - y) / 56.).max(1.) as usize;
            for (i, (dest, &(page, key))) in hits
                .iter()
                .copied()
                .enumerate()
                .skip(self.hit.saturating_sub(rows - 1))
                .take(rows)
            {
                let (label, glyph, hue) = page_details(key);
                let row = Rect::new(r.x + pad, y, r.w - 2. * pad, 52.);
                let (_, clicked) = ui.list_item(&format!("result{i}"), row, self.hit == i);
                ui.badge(glyph, hue, Rect::new(row.x + 6., y + 14., 24., 24.));
                ui.text_in(
                    dest.label,
                    Rect::new(row.x + 38., y + 4., row.w - 42., 22.),
                    text::BODY,
                    FontWeight::Medium,
                    t.text,
                    false,
                );
                ui.text_in(
                    label,
                    Rect::new(row.x + 38., y + 26., row.w - 42., 20.),
                    text::CAPTION,
                    FontWeight::Regular,
                    t.text_dim,
                    false,
                );
                if clicked || (focused && self.hit == i && ui.input.key(Key::Enter)) {
                    self.open(page);
                    self.highlight = Some(dest.label);
                    self.search.clear();
                    ui.mem.focus = None;
                    break;
                }
                y += 56.;
            }
            return;
        }
        let nav = Rect::new(r.x, y, r.w, (r.bottom() - y).max(1.));
        let height = (size::CONTROL + space::XXS) * PAGES.len() as f32;
        y -= ui.scroll_update("navigation", nav, height);
        for (i, (page, key)) in PAGES.iter().enumerate() {
            let (label, glyph, hue) = page_details(key);
            if y < nav.y - 0.1 {
                y += size::CONTROL + space::XXS;
                continue;
            }
            if y >= r.bottom() {
                break;
            }
            let row = Rect::new(r.x + pad, y, r.w - 2.0 * pad, size::CONTROL);
            let (hovered, clicked) = ui.interact_at(&format!("page{i}"), row);
            let on = self.page == *page;
            if on {
                ui.fill(row, radius::M, t.accent_subtle);
            } else if hovered {
                ui.fill(row, radius::M, t.surface);
            }
            ui.badge(glyph, hue, Rect::new(row.x + 6.0, row.y + 6.0, 24.0, 24.0));
            ui.text_in(
                label,
                Rect::new(row.x + 40.0, row.y, row.w - 48.0, row.h),
                text::BODY,
                if on {
                    FontWeight::Medium
                } else {
                    FontWeight::Regular
                },
                if on {
                    t.text
                } else {
                    t.text.mix(t.text_dim, 0.25)
                },
                false,
            );
            if clicked && !on {
                self.open(*page);
            }
            y += size::CONTROL + space::XXS;
        }
    }

    // ---------- pages ----------

    fn appearance(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        ui.page_header(
            "Appearance",
            "Colours and the wallpaper, for the whole desktop.",
        );

        ui.section("Style");
        let r = ui.allocate(150.0);
        let gap = space::M;
        let cw = ((r.w - gap) / 2.0).floor();
        for (i, (label, light)) in [("Dark", false), ("Light", true)].into_iter().enumerate() {
            let card = Rect::new(r.x + i as f32 * (cw + gap), r.y, cw, r.h);
            let (hovered, clicked) = ui.interact_at(&format!("style{label}"), card);
            let on = self.cfg.light() == light;
            let preview = Rect::new(card.x, card.y, card.w, card.h - 30.0);
            style_preview(ui, preview, light, self.cfg.accent(), &mut self.thumbs);
            ui.stroke(
                preview,
                radius::L,
                if on { 2.0 } else { 1.0 },
                if on {
                    t.accent
                } else if hovered {
                    t.border.mix(t.text, 0.3)
                } else {
                    t.border
                },
            );
            ui.text_in(
                label,
                Rect::new(card.x, preview.bottom() + space::S, card.w, 20.0),
                text::BODY,
                if on {
                    FontWeight::Medium
                } else {
                    FontWeight::Regular
                },
                if on { t.text } else { t.text_dim },
                false,
            );
            if clicked && !on {
                self.cfg.appearance.style = if light { "light" } else { "dark" }.into();
                // A built-in wallpaper made for the other style follows along.
                if self.cfg.wallpaper().is_some_and(|w| w.light != light)
                    && let Some(w) = WALLPAPERS.iter().find(|w| w.light == light)
                {
                    self.cfg.appearance.wallpaper = w.name.to_string();
                }
                self.save();
            }
        }

        ui.section("Accent colour");
        ui.group("accent", |ui| {
            let r = ui.allocate(72.0);
            let name = ACCENTS
                .iter()
                .find(|(n, _)| n.eq_ignore_ascii_case(&self.cfg.appearance.accent))
                .map(|(n, _)| *n)
                .unwrap_or("Rust");
            for (i, (aname, color)) in ACCENTS.iter().enumerate() {
                let cx = r.x + space::L + 16.0 + i as f32 * 44.0;
                let cy = r.y + r.h / 2.0;
                let hit = Rect::new(cx - 20.0, cy - 20.0, 40.0, 40.0);
                let (hovered, clicked) = ui.interact_at(&format!("accent{aname}"), hit);
                let on = *aname == name;
                let c = Color::hex(*color);
                if on {
                    canvas::stroke_circle(ui.pix, cx, cy, 18.0, 2.0, c);
                } else if hovered {
                    canvas::stroke_circle(ui.pix, cx, cy, 18.0, 2.0, t.border.mix(t.text, 0.2));
                }
                canvas::fill_circle(ui.pix, cx, cy, 13.0, c);
                if on {
                    check_mark(
                        ui.pix,
                        Rect::new(cx - 7.0, cy - 7.0, 14.0, 14.0),
                        Color::hex(0xffffff),
                    );
                }
                if clicked {
                    self.cfg.appearance.accent = aname.to_string();
                    self.save();
                }
            }
            ui.text_in(
                name,
                Rect::new(r.x, r.y, r.w - space::L - 4.0, r.h),
                text::BODY,
                FontWeight::Regular,
                t.text_dim,
                true,
            );
        });

        ui.section("Desktop");
        ui.group("desktop-layout", |ui| {
            use ferrite_config::PanelLayout::{Classic, Dock, Ferrite};
            let layouts = [Ferrite, Classic, Dock];
            let mut selected = layouts
                .iter()
                .position(|v| *v == self.cfg.appearance.panel_layout)
                .unwrap_or(0);
            if ui.segmented_row("Panel", &["Ferrite", "Classic", "Dock"], &mut selected) {
                self.cfg.appearance.panel_layout = layouts[selected];
                self.save();
            }
            if ui.switch_row(
                "Daylight wallpaper",
                "Switch scenes at 6 am, 10 am, 5 pm and 8 pm.",
                &mut self.cfg.appearance.dynamic_wallpaper,
            ) {
                self.save();
            }
        });
        ui.section("Wallpaper");
        let cols = 4.0;
        let gap = space::M;
        let tw = ((ui.area.w - gap * (cols - 1.0)) / cols).floor();
        let th = (tw * 0.625).round();
        let rows = (WALLPAPERS.len() as f32 / cols).ceil();
        let r = ui.allocate(rows * (th + 30.0 + gap) - gap);
        for (i, wp) in WALLPAPERS.iter().enumerate() {
            let name = wp.name;
            let (col, row) = ((i % 4) as f32, (i / 4) as f32);
            let tile = Rect::new(
                r.x + col * (tw + gap),
                r.y + row * (th + 30.0 + gap),
                tw,
                th,
            );
            let (hovered, clicked) = ui.interact_at(&format!("wall{name}"), tile);
            let on = !self.cfg.appearance.dynamic_wallpaper
                && self.cfg.appearance.wallpaper.eq_ignore_ascii_case(name);
            let key = format!("{name}{tw}");
            let img = self.thumbs.entry(key).or_insert_with(|| {
                // Render at the screen's shape, then shrink: the mark and glows
                // sit where they do on the real desktop.
                let pix = ferrite_ui::wallpaper::render_preset(tw as u32 * 2, th as u32 * 2, wp);
                ferrite_ui::wallpaper::rounded(pix, radius::M * 2.0)
            });
            if on {
                ui.stroke(
                    Rect::new(tile.x - 4.0, tile.y - 4.0, tile.w + 8.0, tile.h + 8.0),
                    radius::M + 4.0,
                    2.0,
                    t.accent,
                );
            }
            ui.image(img, tile);
            ui.stroke(
                tile,
                radius::M,
                1.0,
                if hovered && !on {
                    Color::hex(0xffffff).with_alpha(60)
                } else {
                    Color::hex(0xffffff).with_alpha(16)
                },
            );
            ui.text_in(
                name,
                Rect::new(tile.x, tile.bottom() + space::S, tile.w, 18.0),
                text::SMALL,
                if on {
                    FontWeight::Medium
                } else {
                    FontWeight::Regular
                },
                if on { t.text } else { t.text_dim },
                false,
            );
            if clicked {
                self.cfg.appearance.dynamic_wallpaper = false;
                self.cfg.appearance.wallpaper = name.to_string();
                self.save();
            }
        }
        ui.space(space::S);

        ui.section("Your own picture");
        let r = ui.allocate(size::CONTROL + 2.0);
        let bw = ui.button_width("Use picture");
        ui.text_field_at(
            "picture",
            Rect::new(r.x, r.y, r.w - bw - space::S, r.h),
            &mut self.picture,
            "/home/you/Pictures/wallpaper.png",
            false,
        );
        if ui.button_at(
            "Use picture",
            Rect::new(r.right() - bw, r.y + 1.0, bw, size::CONTROL),
            ButtonKind::Secondary,
            !self.picture.trim().is_empty(),
        ) {
            let path = self.picture.trim().to_string();
            if std::path::Path::new(&path).is_file() && path.ends_with(".png") {
                self.cfg.appearance.dynamic_wallpaper = false;
                self.cfg.appearance.wallpaper = path;
                self.save();
                self.say("Wallpaper set.", true);
            } else {
                self.say("That isn't a PNG file.", false);
            }
        }
        ui.space(space::S);
        ui.hint("A PNG file, scaled to fill each screen.");
    }

    fn displays(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        ui.page_header("Displays", "Resolution and arrangement of your screens.");
        if self.outputs.outputs.is_empty() {
            ui.group("none", |ui| {
                ui.empty_state(
                    "No display information yet",
                    "It comes from the desktop session; open Settings from the desktop.",
                );
            });
            return;
        }
        let mut outs = self.outputs.outputs.clone();
        outs.sort_by_key(|o| (!o.enabled, o.x));
        let n = outs.len();
        let primary_name = outs
            .iter()
            .find(|o| self.cfg.display(&o.name).primary)
            .or(outs.iter().find(|o| o.enabled))
            .map(|o| o.name.clone())
            .unwrap_or_default();

        // Arrangement preview: the screens to scale, side by side.
        ui.group("arrangement", |ui| {
            let r = ui.allocate(168.0);
            let enabled: Vec<_> = outs.iter().filter(|o| o.enabled).collect();
            let total_w: f32 = enabled.iter().map(|o| mode_size(&o.current).0).sum::<f32>();
            let max_h = enabled
                .iter()
                .map(|o| mode_size(&o.current).1)
                .fold(1.0f32, f32::max);
            let gap = space::S;
            let s = ((r.w - 64.0 - gap * enabled.len().saturating_sub(1) as f32)
                / total_w.max(1.0))
            .min((r.h - 56.0) / max_h);
            let used = total_w * s + gap * enabled.len().saturating_sub(1) as f32;
            let mut x = r.x + (r.w - used) / 2.0;
            for o in &enabled {
                let (w, h) = mode_size(&o.current);
                let b = Rect::new(x, r.y + (r.h - max_h * s) / 2.0, w * s, h * s);
                let primary = o.name == primary_name;
                ui.fill(b, radius::S, t.surface_active);
                ui.stroke(
                    b,
                    radius::S,
                    if primary { 2.0 } else { 1.0 },
                    if primary {
                        t.accent
                    } else {
                        t.border.mix(t.text, 0.1)
                    },
                );
                let nw = ui
                    .measure(&o.name, text::SMALL, FontWeight::Semibold)
                    .0
                    .min(b.w - 8.0);
                ui.text_in(
                    &o.name,
                    Rect::new(b.x, b.y + b.h / 2.0 - 18.0, b.w, 20.0).center(nw, 20.0),
                    text::SMALL,
                    FontWeight::Semibold,
                    t.text,
                    false,
                );
                let res = o
                    .current
                    .split('@')
                    .next()
                    .unwrap_or("")
                    .replace('x', " × ");
                let rw = ui
                    .measure(&res, text::CAPTION, FontWeight::Regular)
                    .0
                    .min(b.w - 8.0);
                ui.text_in(
                    &res,
                    Rect::new(b.x, b.y + b.h / 2.0 + 2.0, b.w, 18.0).center(rw, 18.0),
                    text::CAPTION,
                    FontWeight::Regular,
                    t.text_dim,
                    false,
                );
                x += b.w + gap;
            }
        });

        for (idx, o) in outs.iter().enumerate() {
            let mut d = self.cfg.display(&o.name);
            let primary = o.name == primary_name;
            let title = if o.description.is_empty() {
                o.name.clone()
            } else {
                format!("{} · {}", o.name, o.description)
            };
            ui.section(&title);
            let mut changed = false;
            let current = if d.mode.is_empty() {
                o.current.clone()
            } else {
                d.mode.clone()
            };
            let open = self.mode_open.as_deref() == Some(o.name.as_str());
            ui.group(&format!("display{}", o.name), |ui| {
                let mut enabled = o.enabled;
                if n > 1 && ui.switch_row("Use this display", "", &mut enabled) {
                    d.enabled = enabled;
                    changed = true;
                }
                if !o.enabled {
                    return;
                }
                let label = pretty_mode(&current);
                let lw = ui.measure(&label, text::BODY, FontWeight::Regular).0;
                let row = ui.row("res", "Resolution", "", lw + 26.0);
                ui.text_in(
                    &label,
                    Rect::new(row.trailing.x, row.rect.y, lw, row.rect.h),
                    text::BODY,
                    FontWeight::Regular,
                    t.text_dim,
                    false,
                );
                ui.glyph(
                    if open {
                        Glyph::ChevronDown
                    } else {
                        Glyph::ChevronRight
                    },
                    Rect::new(row.trailing.right() - 16.0, row.rect.y + 16.0, 16.0, 16.0),
                    t.text_dim,
                );
                if row.clicked {
                    self.mode_open = if open { None } else { Some(o.name.clone()) };
                }
                if open {
                    for m in o.modes.iter().take(16) {
                        let detail = if *m == o.preferred { "Recommended" } else { "" };
                        if ui.list_row(
                            &format!("mode{}{m}", o.name),
                            &pretty_mode(m),
                            detail,
                            *m == current,
                        ) && *m != current
                        {
                            d.mode = m.clone();
                            changed = true;
                            self.mode_open = None;
                        }
                    }
                }
                if n > 1 {
                    let mut is_primary = primary;
                    if ui.switch_row(
                        "Primary display",
                        "The panel and new windows go here",
                        &mut is_primary,
                    ) && is_primary
                    {
                        for (name, disp) in self.cfg.displays.iter_mut() {
                            if *name != o.name {
                                disp.primary = false;
                            }
                        }
                        d.primary = true;
                        changed = true;
                    }
                    let (lw, rw) = (ui.button_width("Move left"), ui.button_width("Move right"));
                    let row = ui.row(
                        "pos",
                        "Position",
                        "Left to right, as the screens stand",
                        lw + rw + space::S,
                    );
                    let tr = row.trailing;
                    let b = |x: f32, w: f32| {
                        Rect::new(x, tr.y + (tr.h - size::CONTROL_S) / 2.0, w, size::CONTROL_S)
                    };
                    if ui.button_at("Move left", b(tr.x, lw), ButtonKind::Secondary, idx > 0) {
                        self.reorder(&outs, idx, idx - 1);
                    }
                    if ui.button_at(
                        "Move right",
                        b(tr.x + lw + space::S, rw),
                        ButtonKind::Secondary,
                        idx + 1 < n && outs[idx + 1].enabled,
                    ) {
                        self.reorder(&outs, idx, idx + 1);
                    }
                }
            });
            if changed {
                self.cfg.displays.insert(o.name.clone(), d);
                self.save();
                self.say("Display settings applied.", true);
            }
        }
        if self.message.is_some() {
            // Pick up what the compositor did.
            self.outputs = OutputsInfo::load();
        }
    }

    fn reorder(&mut self, outs: &[ferrite_config::OutputInfo], from: usize, to: usize) {
        let mut names: Vec<String> = outs.iter().map(|o| o.name.clone()).collect();
        let n = names.remove(from);
        names.insert(to, n);
        for (i, name) in names.iter().enumerate() {
            self.cfg.displays.entry(name.clone()).or_default().order = i as i32;
        }
        self.save();
        self.say("Display settings applied.", true);
    }

    fn input(&mut self, ui: &mut Ui) {
        ui.page_header("Keyboard & mouse", "");
        ui.section("Keyboard layout");
        ui.group("layouts", |ui| {
            for (code, label) in LAYOUTS {
                let on = !self.custom_layout && self.cfg.input.keyboard_layout == code;
                if ui.list_row(&format!("layout{code}"), label, "", on) && !on {
                    self.custom_layout = false;
                    self.layout = code.to_string();
                    self.variant.clear();
                    self.apply_layout();
                }
            }
            let custom = self.custom_layout;
            if ui.list_row(
                "layout-other",
                "Other layout…",
                "Any xkb layout and variant",
                custom,
            ) && !custom
            {
                self.custom_layout = true;
            }
        });
        if self.custom_layout {
            let half = (ui.area.w - space::M) / 2.0;
            let top = ui.cursor;
            let area = ui.area;
            ui.scope(Rect::new(area.x, top, half, 90.0), |ui| {
                ui.text_field("Layout", &mut self.layout, "e.g. us", false);
            });
            ui.scope(Rect::new(area.x + half + space::M, top, half, 90.0), |ui| {
                ui.text_field("Variant", &mut self.variant, "none, or e.g. dvorak", false);
            });
            ui.cursor = top + 18.0 + space::S + size::CONTROL + 2.0 + space::M;
            let changed = self.layout != self.cfg.input.keyboard_layout
                || self.variant != self.cfg.input.keyboard_variant;
            if ui.button("Use layout", ButtonKind::Primary, changed)
                || (changed && ui.input.keys.contains(&Key::Enter))
            {
                self.apply_layout();
            }
            ui.space(space::S);
        }

        ui.section("Mouse & touchpad");
        ui.group("pointer", |ui| {
            if ui.slider_row("Pointer speed", &mut self.speed, -1.0, 1.0) && !ui.input.down {
                self.cfg.input.pointer_speed = (self.speed * 100.0).round() as f64 / 100.0;
                self.save();
            }
            if ui.input.released && (self.speed as f64 - self.cfg.input.pointer_speed).abs() > 0.005
            {
                self.cfg.input.pointer_speed = (self.speed * 100.0).round() as f64 / 100.0;
                self.save();
            }
            if ui.switch_row(
                "Natural scrolling",
                "Content moves with your fingers",
                &mut self.cfg.input.natural_scrolling,
            ) {
                self.save();
            }
            if ui.switch_row(
                "Tap to click",
                "Touchpads only",
                &mut self.cfg.input.tap_to_click,
            ) {
                self.save();
            }
        });
        ui.section("On-screen keyboard");
        ui.group("osk", |ui| {
            if ui.switch_row(
                "Show it when you tap a text field",
                "With a finger or a pen. The keyboard button on the panel always works",
                &mut self.cfg.input.touch_keyboard,
            ) {
                self.save();
            }
        });
    }

    fn apply_layout(&mut self) {
        let layout = self.layout.trim().to_string();
        if !system::layout_exists(&layout) {
            self.say(format!("Unknown keyboard layout “{layout}”."), false);
            return;
        }
        self.cfg.input.keyboard_layout = layout;
        self.cfg.input.keyboard_variant = self.variant.trim().to_string();
        self.save();
        self.say("Keyboard layout changed.", true);
    }

    fn network(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        ui.page_header("Network", "");
        if self.devices.is_empty() {
            ui.group("net-empty", |ui| {
                if self.net.is_some() {
                    ui.scope(
                        Rect::new(ui.area.x + space::L, ui.cursor, ui.area.w - 32.0, size::ROW),
                        |ui| ui.loading("Looking for network devices…"),
                    );
                    ui.space(size::ROW);
                } else {
                    ui.empty_state(
                        "No network devices",
                        "NetworkManager isn't running, or this computer has no network hardware.",
                    );
                }
            });
            return;
        }
        ui.section("Connections");
        ui.group("devices", |ui| {
            for d in &self.devices {
                let connected = d.state.starts_with("connected");
                let detail = if d.connection.is_empty() {
                    d.device.clone()
                } else {
                    format!("{} · {}", d.connection, d.device)
                };
                let state = if connected {
                    "Connected"
                } else {
                    d.state.as_str()
                };
                let sw = ui.measure(state, text::BODY, FontWeight::Regular).0 + 16.0;
                let row = ui.row(&format!("dev{}", d.device), d.kind_label(), &detail, sw);
                let dot = if connected { t.success } else { t.text_faint };
                canvas::fill_circle(
                    ui.pix,
                    row.trailing.x + 3.0,
                    row.rect.y + row.rect.h / 2.0,
                    3.5,
                    dot,
                );
                ui.text_in(
                    &capitalize(state),
                    Rect::new(row.trailing.x + 14.0, row.rect.y, sw - 14.0, row.rect.h),
                    text::BODY,
                    FontWeight::Regular,
                    t.text_dim,
                    false,
                );
            }
        });
        if !self.devices.iter().any(|d| d.kind == "wifi") {
            return;
        }
        // Section header with a scan button on the right.
        let r = ui.allocate(28.0);
        ui.draw_text(
            "Wi-Fi networks",
            r.x + space::XS,
            r.y + 6.0,
            text::SMALL,
            FontWeight::Semibold,
            t.text_dim,
        );
        if self.net.is_some() {
            ui.spinner(r.right() - 10.0, r.y + 13.0, 7.0);
        } else if ui.button_at(
            "Scan again",
            Rect::new(r.right() - 96.0, r.y, 96.0, size::CONTROL_S),
            ButtonKind::Ghost,
            true,
        ) {
            self.net = job(system::network_scan);
        }
        ui.space(space::S);
        let wifi = self.wifi.clone();
        ui.group("wifi", |ui| {
            if wifi.is_empty() {
                ui.empty_state(
                    "No Wi-Fi networks in range",
                    "Move closer to a network, then scan again.",
                );
                return;
            }
            for w in wifi.iter().take(8) {
                let detail = match (w.in_use, w.secure) {
                    (true, _) => "Connected",
                    (false, true) => "Secured",
                    (false, false) => "Open",
                };
                let row = ui.row(&format!("wifi{}", w.ssid), &w.ssid, detail, 44.0);
                signal_bars(
                    ui,
                    row.trailing.x,
                    row.rect.y + row.rect.h / 2.0,
                    w.signal,
                    &t,
                );
                if w.in_use {
                    check_mark(
                        ui.pix,
                        Rect::new(
                            row.trailing.right() - 16.0,
                            row.rect.y + row.rect.h / 2.0 - 8.0,
                            16.0,
                            16.0,
                        ),
                        t.accent,
                    );
                }
                if row.clicked && !w.in_use {
                    self.wifi_selected = if self.wifi_selected.as_deref() == Some(&w.ssid) {
                        None
                    } else {
                        Some(w.ssid.clone())
                    };
                    self.wifi_password.clear();
                }
                if self.wifi_selected.as_deref() == Some(w.ssid.as_str()) {
                    // Inline: password and Connect, inside the group.
                    let r = ui.allocate(size::CONTROL + 2.0 + 2.0 * space::M);
                    let inner = Rect::new(
                        r.x + space::L,
                        r.y + space::M,
                        r.w - 2.0 * space::L,
                        size::CONTROL + 2.0,
                    );
                    let bw = ui.button_width("Connect");
                    let ready =
                        self.net_action.is_none() && (!w.secure || !self.wifi_password.is_empty());
                    if w.secure {
                        ui.text_field_at(
                            "wifi-password",
                            Rect::new(inner.x, inner.y, inner.w - bw - space::S, inner.h),
                            &mut self.wifi_password,
                            "Password",
                            true,
                        );
                    }
                    if ui.button_at(
                        "Connect",
                        Rect::new(inner.right() - bw, inner.y + 1.0, bw, size::CONTROL),
                        ButtonKind::Primary,
                        ready,
                    ) || (ready && ui.input.keys.contains(&Key::Enter))
                    {
                        let ssid = w.ssid.clone();
                        let pw = std::mem::take(&mut self.wifi_password);
                        self.net_action = job(move || system::wifi_connect(&ssid, &pw));
                        self.say(format!("Connecting to {}…", w.ssid), true);
                    }
                }
            }
        });
    }

    fn notifications(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        ui.page_header("Notifications & lock", "");
        ui.section("Notifications");
        ui.group("notes", |ui| {
            if ui.switch_row(
                "Do not disturb",
                "Only urgent notifications are shown",
                &mut self.cfg.notifications.do_not_disturb,
            ) {
                self.save();
            }
            let bw = ui.button_width("Send");
            let row = ui.row(
                "test-note",
                "Test notification",
                "See how notifications look",
                bw,
            );
            if ui.button_at(
                "Send",
                Rect::new(
                    row.trailing.x,
                    row.rect.y + (row.rect.h - size::CONTROL_S) / 2.0,
                    bw,
                    size::CONTROL_S,
                ),
                ButtonKind::Secondary,
                true,
            ) {
                system::spawn(&[
                    "notify-send",
                    "-a",
                    "Settings",
                    "-i",
                    "ferrite-settings",
                    "Hello from Ferrite",
                    "Notifications show up here, in the top right corner.",
                ]);
            }
        });

        ui.section("Lock screen");
        ui.group("lock", |ui| {
            const MINUTES: [u32; 6] = [0, 2, 5, 10, 15, 30];
            let labels = ["Never", "2 min", "5 min", "10 min", "15 min", "30 min"];
            let mut sel = MINUTES
                .iter()
                .position(|m| *m == self.cfg.lock.idle_minutes)
                .unwrap_or(3);
            if ui.segmented_row("Lock when idle for", &labels, &mut sel) {
                self.cfg.lock.idle_minutes = MINUTES[sel];
                self.save();
            }
            let bw = ui.button_width("Lock now");
            let row = ui.row("lock-now", "Lock the screen now", "", bw);
            if ui.button_at(
                "Lock now",
                Rect::new(
                    row.trailing.x,
                    row.rect.y + (row.rect.h - size::CONTROL_S) / 2.0,
                    bw,
                    size::CONTROL_S,
                ),
                ButtonKind::Secondary,
                true,
            ) {
                system::spawn(&["loginctl", "lock-session"]);
            }
        });
        let _ = t;
        ui.hint("Super+L locks the screen at any time.");
    }

    fn time(&mut self, ui: &mut Ui) {
        ui.page_header("Date & time", "");
        ui.section("Time");
        ui.group("time", |ui| {
            if ui.switch_row(
                "Set the time automatically",
                "From time servers on the internet",
                &mut self.ntp,
            ) {
                let on = self.ntp;
                self.tz_action = job(move || system::set_ntp(on));
            }
            if ui.switch_row("24-hour clock", "", &mut self.cfg.appearance.clock_24h) {
                self.save();
            }
            if ui.switch_row(
                "Show seconds in the panel",
                "",
                &mut self.cfg.appearance.clock_seconds,
            ) {
                self.save();
            }
        });

        ui.section("Time zone");
        ui.group("tz-current", |ui| {
            let city = self
                .timezone
                .rsplit('/')
                .next()
                .unwrap_or("")
                .replace('_', " ");
            ui.info_row("Current time zone", &format!("{city} ({})", self.timezone));
        });
        let r = ui.allocate(size::CONTROL + 2.0);
        ui.text_field_at(
            "tz-search",
            r,
            &mut self.tz_query,
            "Search for a city, e.g. Berlin",
            false,
        );
        ui.glyph(
            Glyph::Search,
            Rect::new(r.right() - 30.0, r.y + 11.0, 16.0, 16.0),
            ui.theme.text_faint,
        );
        ui.space(space::M);
        let q = self.tz_query.to_lowercase().replace(' ', "_");
        if q.len() >= 2 {
            let matches: Vec<String> = self
                .timezones
                .iter()
                .filter(|z| z.to_lowercase().contains(&q))
                .take(6)
                .cloned()
                .collect();
            ui.group("tz-results", |ui| {
                if matches.is_empty() {
                    ui.empty_state("No time zone matches", "Try a nearby big city.");
                }
                for z in matches {
                    let city = z.rsplit('/').next().unwrap_or(&z).replace('_', " ");
                    if ui.list_row(&format!("tz{z}"), &city, &z, z == self.timezone)
                        && self.tz_action.is_none()
                    {
                        let zone = z.clone();
                        self.tz_action = job(move || system::set_timezone(&zone));
                    }
                }
            });
        }
    }

    fn about_page(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        // Hero: the mark, the name, the tagline.
        let r = ui.allocate(150.0);
        ui.logo(r.x + r.w / 2.0, r.y + 40.0, 72.0);
        let name = system::os_name();
        let nw = ui.measure(&name, text::TITLE2, FontWeight::Semibold).0;
        ui.draw_text(
            &name,
            r.x + (r.w - nw) / 2.0,
            r.y + 88.0,
            text::TITLE2,
            FontWeight::Semibold,
            t.text,
        );
        let tag = "Made in Rust, from the desktop to the apps";
        let tw = ui.measure(tag, text::BODY, FontWeight::Regular).0;
        ui.draw_text(
            tag,
            r.x + (r.w - tw) / 2.0,
            r.y + 120.0,
            text::BODY,
            FontWeight::Regular,
            t.text_dim,
        );
        ui.space(space::L);
        ui.section("This computer");
        let about = self.about.clone();
        let loading = self.about_job.is_some();
        ui.group("about", |ui| {
            for (k, v) in &about {
                ui.info_row(k, v);
            }
            if loading {
                ui.scope(
                    Rect::new(ui.area.x + space::L, ui.cursor, ui.area.w - 32.0, size::ROW),
                    |ui| ui.loading("Reading disk and system image…"),
                );
                ui.space(size::ROW);
            }
        });
        ui.hint(
            "Install software with  sudo dnf install NAME  and update with  sudo ferrite update.",
        );
    }
}

impl Settings {
    /// Example hardware for screenshots taken outside a desktop session.
    fn demo(&mut self) {
        use ferrite_config::OutputInfo;
        self.demo_extra();
        if self.outputs.outputs.is_empty() {
            let modes: Vec<String> = ["2560x1440@60", "1920x1080@60", "1600x900@60", "1280x720@60"]
                .iter()
                .map(|m| m.to_string())
                .collect();
            self.outputs.outputs = vec![
                OutputInfo {
                    name: "DP-1".into(),
                    description: "Dell U2723QE".into(),
                    modes: modes.clone(),
                    current: "2560x1440@60".into(),
                    preferred: "2560x1440@60".into(),
                    enabled: true,
                    x: 0,
                },
                OutputInfo {
                    name: "eDP-1".into(),
                    description: "Built-in display".into(),
                    modes,
                    current: "1920x1080@60".into(),
                    preferred: "1920x1080@60".into(),
                    enabled: true,
                    x: 2560,
                },
            ];
        }
        if self.page == Page::Network && self.wifi.is_empty() {
            let dev = |d: &str, k: &str, st: &str, c: &str| system::NetDevice {
                device: d.into(),
                kind: k.into(),
                state: st.into(),
                connection: c.into(),
            };
            self.devices = vec![
                dev("enp1s0", "ethernet", "connected", "Wired connection 1"),
                dev("wlp2s0", "wifi", "connected", "Hearth"),
            ];
            let wifi = |s: &str, sig: u32, sec: bool, used: bool| system::Wifi {
                ssid: s.into(),
                signal: sig,
                secure: sec,
                in_use: used,
            };
            self.wifi = vec![
                wifi("Hearth", 88, true, true),
                wifi("Forge-5G", 64, true, false),
                wifi("Café Guest", 41, false, false),
                wifi("DIRECT-printer", 18, true, false),
            ];
            self.wifi_selected = Some("Forge-5G".into());
            self.net = None;
        }
    }
}

fn mode_size(mode: &str) -> (f32, f32) {
    let res = mode.split('@').next().unwrap_or("");
    let mut it = res.split('x').map(|n| n.parse::<f32>().unwrap_or(0.0));
    (it.next().unwrap_or(16.0), it.next().unwrap_or(9.0))
}

/// "1920x1080@60" as "1920 × 1080 · 60 Hz".
fn pretty_mode(m: &str) -> String {
    match m.split_once('@') {
        Some((res, hz)) => format!("{} · {hz} Hz", res.replace('x', " × ")),
        None => m.replace('x', " × "),
    }
}

fn capitalize(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_uppercase().collect::<String>() + c.as_str(),
        None => String::new(),
    }
}

/// Four rising bars, lit up to the signal strength.
fn signal_bars(ui: &mut Ui, x: f32, cy: f32, signal: u32, t: &Theme) {
    let lit = match signal {
        0..=24 => 1,
        25..=49 => 2,
        50..=74 => 3,
        _ => 4,
    };
    for i in 0..4 {
        let h = 4.0 + i as f32 * 3.0;
        let b = Rect::new(x + i as f32 * 5.0, cy + 7.0 - h, 3.0, h);
        ui.fill(b, 1.0, if i < lit { t.text } else { t.surface_active });
    }
}

impl App for Settings {
    fn frame(&mut self, ui: &mut Ui) {
        let w = ui.width();
        let h = ui.area.h;
        let side = size::SIDEBAR;
        // Scroll the page with the wheel (anywhere right of the sidebar).
        let over_page = ui.input.pointer.is_some_and(|(x, _)| x > side);
        if over_page && ui.input.scroll != 0.0 {
            self.scroll += ui.input.scroll;
        }
        let max_scroll = (self.content_h - h).max(0.0);
        self.scroll = self.scroll.clamp(0.0, max_scroll);

        let cw = (w - side - 2.0 * space::XXXL).min(size::CONTENT_MAX);
        let cx = side + ((w - side - cw) / 2.0).max(space::XXXL);
        let rise = ui.page_rise("page", &format!("{:?}", self.page));
        let top = space::XXL + 8.0 - self.scroll + rise;
        let content = Rect::new(cx, top, cw, 10_000.0);
        let end = ui.scope(content, |ui| {
            match self.page {
                Page::Welcome => self.welcome(ui),
                Page::Appearance => {
                    self.appearance(ui);
                    self.windows_section(ui);
                }
                Page::Displays => {
                    self.displays(ui);
                    self.displays_extras(ui);
                }
                Page::Sound => self.sound(ui),
                Page::Power => self.power(ui),
                Page::Network => {
                    self.network(ui);
                    self.network_extras(ui);
                }
                Page::Bluetooth => self.bluetooth(ui),
                Page::Printers => self.printers(ui),
                Page::Input => self.input(ui),
                Page::Shortcuts => self.shortcuts(ui),
                Page::Notifications => self.notifications(ui),
                Page::Accessibility => self.accessibility(ui),
                Page::Users => self.users(ui),
                Page::Time => self.time(ui),
                Page::About => self.about_page(ui),
            }
            ui.cursor
        });
        let new_h = end - top + space::XXL;
        if (new_h - self.content_h).abs() > 0.5 {
            self.content_h = new_h;
            ui.mem.animating = true;
        }
        let t = ui.theme.clone();
        ui.page_fade("page", Rect::new(side, 0.0, w - side, h));
        // Scroll indicator.
        if max_scroll > 0.0 {
            let track = h - 16.0;
            let bar = (track * h / self.content_h).max(32.0);
            let y = 8.0 + (track - bar) * self.scroll / max_scroll;
            ui.fill(
                Rect::new(w - 8.0, y, 4.0, bar),
                2.0,
                Color::hex(0xffffff).with_alpha(40),
            );
        }
        // The sidebar goes on top of anything scrolled under it.
        self.sidebar(ui, Rect::new(0.0, 0.0, side, h));
        self.transfer_picker(ui);

        if let Some((msg, ok, _)) = &self.message {
            let mw = ui.measure(msg, text::BODY, FontWeight::Medium).0;
            let bw = mw + 2.0 * space::L + 18.0;
            let r = Rect::new(cx + (cw - bw) / 2.0, h - space::XL - 40.0, bw, 40.0);
            ui.shadow(r, 20.0, elevation::MID);
            ui.fill(r, 20.0, t.surface_active);
            ui.stroke(r, 20.0, 1.0, t.border.mix(t.text, 0.08));
            canvas::fill_circle(
                ui.pix,
                r.x + space::L + 4.0,
                r.y + 20.0,
                4.0,
                if *ok { t.success } else { t.danger },
            );
            ui.text_in(
                msg,
                Rect::new(r.x + space::L + 18.0, r.y, mw, r.h),
                text::BODY,
                FontWeight::Medium,
                t.text,
                false,
            );
        }
    }

    fn poll(&mut self) -> bool {
        let mut changed = self.poll_extra();
        if let Some((_, _, at)) = &self.message
            && at.elapsed() > MESSAGE_TIME
        {
            self.message = None;
            changed = true;
        }
        if let Some(rx) = &self.net
            && let Ok(res) = rx.try_recv()
        {
            self.net = None;
            match res {
                Ok(text) => {
                    let (d, w) = system::parse_network(&text);
                    self.devices = d;
                    self.wifi = w;
                }
                Err(e) => self.say(e, false),
            }
            changed = true;
        }
        if let Some(rx) = &self.net_action
            && let Ok(res) = rx.try_recv()
        {
            self.net_action = None;
            match res {
                Ok(m) => self.say(m, true),
                Err(e) => self.say(e, false),
            }
            self.wifi_selected = None;
            self.net = job(system::network_scan);
            changed = true;
        }
        if let Some(rx) = &self.tz_action
            && let Ok(res) = rx.try_recv()
        {
            self.tz_action = None;
            self.timezone = system::timezone();
            self.ntp = system::ntp();
            match res {
                Ok(m) => self.say(m, true),
                Err(e) => self.say(e, false),
            }
            self.tz_query.clear();
            changed = true;
        }
        if let Some(rx) = &self.about_job
            && let Ok(res) = rx.try_recv()
        {
            self.about_job = None;
            if let Ok(text) = res {
                for line in text.lines() {
                    if let Some((k, v)) = line.split_once('\t') {
                        self.about.push((k.into(), v.into()));
                    }
                }
            }
            changed = true;
        }
        changed
    }

    fn theme(&self) -> Option<Theme> {
        let a = &self.cfg.accessibility;
        Some(Theme::for_settings(
            self.cfg.accent(),
            self.cfg.light(),
            a.high_contrast,
            a.large_text,
        ))
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let mut page = Page::Appearance;
    let mut highlight = None;
    let mut screenshot = None;
    while let Some(a) = args.next() {
        match a.as_str() {
            "--backup" => {
                if let Err(e) = backup::run() {
                    eprintln!("{e}");
                    std::process::exit(1);
                }
                return;
            }
            "--focus" => highlight = args.next(),
            "--screenshot" => screenshot = args.next(),
            "-h" | "--help" => {
                println!("usage: ferrite-settings [PAGE] [--screenshot DIR]");
                println!(
                    "pages: {}",
                    PAGES.iter().map(|p| p.1).collect::<Vec<_>>().join(" ")
                );
                return;
            }
            other => {
                if let Some((p, ..)) = PAGES.iter().find(|(_, key)| *key == other) {
                    page = *p;
                }
            }
        }
    }
    if let Some(dir) = screenshot {
        for (p, key) in PAGES {
            let mut app = Settings::new(p);
            for _ in 0..30 {
                app.poll();
                std::thread::sleep(std::time::Duration::from_millis(50));
            }
            app.demo();
            if p == Page::Power {
                app.search = "make computer faster".into();
                let path = std::path::Path::new(&dir).join("search.png");
                if let Err(e) = ferrite_ui::render_png(&mut app, 1040, 720, &path) {
                    eprintln!("{}: {e}", path.display());
                }
                app.search.clear();
            }
            let path = std::path::Path::new(&dir).join(format!("{key}.png"));
            if let Err(e) = ferrite_ui::render_png(&mut app, 1040, 720, &path) {
                eprintln!("{}: {e}", path.display());
            }
        }
        return;
    }
    let options = WindowOptions {
        title: "Settings".into(),
        app_id: "ferrite-settings".into(),
        size: (1040, 720),
        fullscreen: false,
    };
    let mut app = Settings::new(page);
    if page == Page::Welcome
        && let Some(base) = Config::path().parent()
        && std::fs::create_dir_all(base).is_ok()
    {
        let _ = std::fs::File::create_new(base.join("welcomed"));
    }
    app.highlight = ferrite_ui::search::INDEX
        .iter()
        .find(|d| {
            Some(d.label) == highlight.as_deref()
                && PAGES.iter().any(|p| p.0 == page && p.1 == d.page)
        })
        .map(|d| d.label);
    if let Err(e) = ferrite_ui::run(Box::new(app), options) {
        eprintln!("ferrite-settings: {e}");
        std::process::exit(1);
    }
}

/// A tiny window in the dark or light style, for the style picker.
fn style_preview(
    ui: &mut Ui,
    r: Rect,
    light: bool,
    accent: u32,
    thumbs: &mut HashMap<String, ferrite_ui::Image>,
) {
    let t = if light {
        Theme::light(accent)
    } else {
        Theme::with_accent(accent)
    };
    let wp = WALLPAPERS
        .iter()
        .find(|w| w.light == light)
        .unwrap_or(&WALLPAPERS[0]);
    let key = format!("style-{light}-{}x{}", r.w as u32, r.h as u32);
    let img = thumbs.entry(key).or_insert_with(|| {
        let pix = ferrite_ui::wallpaper::render_preset(r.w as u32 * 2, r.h as u32 * 2, wp);
        ferrite_ui::wallpaper::rounded(pix, radius::L * 2.0)
    });
    ui.image(img, r);
    // A window: sidebar, title, two rows, a switch and a primary button.
    let win = Rect::new(r.x + r.w * 0.14, r.y + r.h * 0.16, r.w * 0.72, r.h * 0.84);
    ui.fill_corners(win, [radius::M, radius::M, 0.0, 0.0], t.bg);
    let side = Rect::new(win.x, win.y, win.w * 0.3, win.h);
    ui.fill_corners(side, [radius::M, 0.0, 0.0, 0.0], t.chrome);
    for (i, hue) in [Hue::Rust, Hue::Ocean, Hue::Moss, Hue::Violet]
        .iter()
        .enumerate()
    {
        let y = side.y + 10.0 + i as f32 * 14.0;
        let (c, _) = hue.gradient();
        ui.fill(Rect::new(side.x + 8.0, y, 8.0, 8.0), 2.5, c);
        ui.fill(
            Rect::new(side.x + 20.0, y + 2.0, side.w - 30.0, 4.0),
            2.0,
            if i == 0 { t.text } else { t.text_faint },
        );
    }
    let body = Rect::new(
        side.right() + 10.0,
        win.y + 10.0,
        win.right() - side.right() - 20.0,
        win.h,
    );
    ui.fill(Rect::new(body.x, body.y, body.w * 0.5, 6.0), 3.0, t.text);
    let card = Rect::new(body.x, body.y + 14.0, body.w, 34.0);
    ui.fill(card, 5.0, t.surface);
    ui.fill(
        Rect::new(card.x + 6.0, card.y + 8.0, card.w * 0.4, 4.0),
        2.0,
        t.text_dim,
    );
    ui.fill(
        Rect::new(card.x + 6.0, card.y + 21.0, card.w * 0.3, 4.0),
        2.0,
        t.text_faint,
    );
    let sw = Rect::new(card.right() - 24.0, card.y + 6.0, 18.0, 10.0);
    ui.fill(sw, 5.0, t.accent);
    ui.fill(
        Rect::new(sw.right() - 9.0, sw.y + 1.5, 7.0, 7.0),
        3.5,
        Color::hex(0xffffff),
    );
    let btn = Rect::new(body.right() - 40.0, card.bottom() + 8.0, 40.0, 13.0);
    ui.fill(btn, 4.0, t.accent);
}

#[test]
fn search_opens_power_without_changing_the_profile() {
    use ferrite_ui::{Input, TextEngine, UiMemory};
    let mut app = Settings::new(Page::Appearance);
    let mut pixels = vec![0; 1040 * 720 * 4];
    let mut text = TextEngine::new();
    let mut mem = UiMemory::default();
    let query = Input {
        keys: vec![Key::Ctrl('f')],
        ..Input::default()
    };
    let typed = Input {
        text: "make computer faster".into(),
        ..Input::default()
    };
    let enter = Input {
        keys: vec![Key::Enter],
        ..Input::default()
    };
    for input in [query, typed, enter] {
        ferrite_ui::draw_frame(
            &mut app,
            &mut pixels,
            1040,
            720,
            &mut text,
            &input,
            &mut mem,
            &Theme::default(),
        );
    }
    assert_eq!(app.page, Page::Power);
    assert_eq!(app.highlight, Some("Power mode"));
    assert!(app.search.is_empty());
}
