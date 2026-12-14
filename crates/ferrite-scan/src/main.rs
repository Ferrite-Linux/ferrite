//! Scanner: scan documents and photos with SANE's `scanimage`.
//!
//!   ferrite-scan                    the app
//!   ferrite-scan --screenshot DIR   render a demo to DIR/scan.png
//!
//! Scanners are found with `scanimage -L` (network scanners through
//! sane-airscan, USB ones through sane-backends). A scan is saved to
//! Pictures/Scans as PNG, or as PDF for documents.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::mpsc::{Receiver, channel};

use ferrite_ui::theme::text;
use ferrite_ui::{App, ButtonKind, FontWeight, Image, Rect, Ui, WindowOptions, radius, space};

const SIDE: f32 = 340.0;

#[derive(Clone, Debug, PartialEq)]
struct Scanner {
    /// SANE device name, e.g. "airscan:e0:HP OfficeJet".
    device: String,
    label: String,
}

/// Parse `scanimage -L`: "device `airscan:e0:HP` is a eSCL HP OfficeJet ip=…".
fn parse_list(out: &str) -> Vec<Scanner> {
    out.lines()
        .filter_map(|l| {
            let rest = l.strip_prefix("device `")?;
            let (dev, desc) = rest.split_once("' is a ")?;
            let mut label = desc.split(" ip=").next().unwrap_or(desc).trim().to_string();
            for p in ["eSCL ", "WSD "] {
                if let Some(s) = label.strip_prefix(p) {
                    label = s.to_string();
                }
            }
            Some(Scanner {
                device: dev.to_string(),
                label,
            })
        })
        .collect()
}

fn find_scanners() -> Result<Vec<Scanner>, String> {
    let o = Command::new("scanimage").arg("-L").output().map_err(|_| {
        "Scanning isn't set up on this computer (scanimage is missing).".to_string()
    })?;
    let mut list = parse_list(&String::from_utf8_lossy(&o.stdout));
    // airscan lists network scanners twice (eSCL and WSD); keep the first.
    let mut seen = Vec::new();
    list.retain(|s| {
        let fresh = !seen.contains(&s.label);
        seen.push(s.label.clone());
        fresh
    });
    Ok(list)
}

struct Scan {
    path: PathBuf,
    preview: Option<Image>,
}

fn scan(device: &str, dpi: u32, color: bool, pdf: bool, out: &Path) -> Result<Scan, String> {
    if let Some(d) = out.parent() {
        std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
    }
    let o = Command::new("scanimage")
        .args([
            "-d",
            device,
            "--resolution",
            &dpi.to_string(),
            "--mode",
            if color { "Color" } else { "Gray" },
        ])
        .arg(format!("--format={}", if pdf { "pdf" } else { "png" }))
        .arg("-o")
        .arg(out)
        .output()
        .map_err(|e| e.to_string())?;
    if !o.status.success() {
        let _ = std::fs::remove_file(out);
        let e = String::from_utf8_lossy(&o.stderr);
        let e = e
            .lines()
            .rev()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("the scanner didn't answer");
        return Err(format!(
            "Couldn't scan: {}",
            e.trim_start_matches("scanimage: ")
        ));
    }
    let preview = if pdf {
        None
    } else {
        image::open(out).ok().map(|i| preview_of(i.to_rgba8()))
    };
    Ok(Scan {
        path: out.to_path_buf(),
        preview,
    })
}

/// A copy small enough to draw quickly.
fn preview_of(img: image::RgbaImage) -> Image {
    let (w, h) = img.dimensions();
    let s = (1400.0 / w.max(h) as f32).min(1.0);
    let img = if s < 1.0 {
        image::imageops::thumbnail(&img, (w as f32 * s) as u32, (h as f32 * s) as u32)
    } else {
        img
    };
    let (w, h) = img.dimensions();
    Image::from_rgba(w, h, img.into_raw())
}

struct ScanApp {
    scanners: Option<Vec<Scanner>>,
    finding: Option<Receiver<Result<Vec<Scanner>, String>>>,
    selected: usize,
    dpi: usize,
    color: bool,
    pdf: bool,
    scanning: Option<Receiver<Result<Scan, String>>>,
    last: Option<Scan>,
    message: Option<(String, bool)>,
    printing: Option<Receiver<Result<String, String>>>,
}

const DPI: [u32; 3] = [150, 300, 600];

impl ScanApp {
    fn new() -> Self {
        let mut a = Self {
            scanners: None,
            finding: None,
            selected: 0,
            dpi: 1,
            color: true,
            pdf: false,
            scanning: None,
            last: None,
            message: None,
            printing: None,
        };
        a.find();
        a
    }

    fn find(&mut self) {
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(find_scanners());
        });
        self.finding = Some(rx);
        self.scanners = None;
    }

    fn start(&mut self) {
        let Some(s) = self
            .scanners
            .as_ref()
            .and_then(|l| l.get(self.selected))
            .cloned()
        else {
            return;
        };
        let name = chrono::Local::now()
            .format("Scan %Y-%m-%d %H.%M.%S")
            .to_string();
        let out = ferrite_ui::picker::user_dir("PICTURES")
            .join("Scans")
            .join(format!("{name}.{}", if self.pdf { "pdf" } else { "png" }));
        let (dpi, color, pdf) = (DPI[self.dpi], self.color, self.pdf);
        let (tx, rx) = channel();
        std::thread::spawn(move || {
            let _ = tx.send(scan(&s.device, dpi, color, pdf, &out));
        });
        self.scanning = Some(rx);
        self.message = None;
    }
}

impl App for ScanApp {
    fn title(&self) -> Option<String> {
        Some("Scanner".into())
    }

    fn poll(&mut self) -> bool {
        let mut redraw = self.scanning.is_some();
        if let Some(r) = self.finding.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.finding = None;
            match r {
                Ok(l) => self.scanners = Some(l),
                Err(e) => {
                    self.scanners = Some(Vec::new());
                    self.message = Some((e, false));
                }
            }
            self.selected = 0;
            redraw = true;
        }
        if let Some(r) = self.printing.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.printing = None;
            self.message = Some(match r {
                Ok(m) => (m, true),
                Err(e) => (e, false),
            });
            redraw = true;
        }
        if let Some(r) = self.scanning.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.scanning = None;
            match r {
                Ok(s) => {
                    self.message = Some((
                        format!(
                            "Saved to Pictures/Scans as “{}”.",
                            s.path.file_name().unwrap_or_default().to_string_lossy()
                        ),
                        true,
                    ));
                    self.last = Some(s);
                }
                Err(e) => self.message = Some((e, false)),
            }
            redraw = true;
        }
        redraw
    }

    fn wants_frames(&self) -> bool {
        self.scanning.is_some() || self.finding.is_some()
    }

    fn frame(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let (w, h) = (ui.width(), ui.area.h);
        let side = Rect::new(0.0, 0.0, SIDE, h);
        ui.fill(side, 0.0, t.chrome);
        let view = Rect::new(SIDE, 0.0, w - SIDE, h);

        ui.scope(side.shrink(space::XL), |ui| {
            ui.title("Scanner");
            ui.space(space::M);
            ui.section("Scanner");
            let list = self.scanners.clone();
            ui.group("scanners", |ui| match &list {
                None => ui.loading("Looking for scanners…"),
                Some(l) if l.is_empty() => ui.empty_state(
                    "No scanner found",
                    "Turn it on, or plug it in, then search again.",
                ),
                Some(l) => {
                    for (i, s) in l.iter().enumerate() {
                        if ui.list_row(&format!("sc{i}"), &s.label, "", i == self.selected) {
                            self.selected = i;
                        }
                    }
                }
            });
            if self.finding.is_none()
                && ui.button("Search again", ButtonKind::Ghost, self.scanning.is_none())
            {
                self.find();
            }
            ui.section("Settings");
            ui.group("opts", |ui| {
                let mut c = if self.color { 0 } else { 1 };
                if ui.segmented_row("Colour", &["Colour", "Grey"], &mut c) {
                    self.color = c == 0;
                }
                ui.segmented_row("Quality", &["150", "300", "600"], &mut self.dpi);
                let mut f = if self.pdf { 1 } else { 0 };
                if ui.segmented_row("Save as", &["Picture", "PDF"], &mut f) {
                    self.pdf = f == 1;
                }
            });
            ui.hint("300 dpi suits documents; use 600 for photos you want to print.");
            ui.space(space::M);
            let ready =
                self.scanning.is_none() && self.scanners.as_ref().is_some_and(|l| !l.is_empty());
            if ui.button(
                if self.scanning.is_some() {
                    "Scanning…"
                } else {
                    "Scan"
                },
                ButtonKind::Primary,
                ready,
            ) {
                self.start();
            }
        });

        // The last scan.
        ui.fill(view, 0.0, t.bg);
        if self.scanning.is_some() {
            let cx = view.x + view.w / 2.0;
            ui.spinner(cx, view.y + view.h / 2.0 - 20.0, 14.0);
            ui.text_center(
                "Scanning… the scanner may take a minute.",
                Rect::new(view.x, view.y + view.h / 2.0 + 6.0, view.w, 24.0),
                text::BODY,
                FontWeight::Regular,
                t.text_dim,
            );
        } else if let Some(s) = &self.last {
            let area = Rect::new(
                view.x + space::XXL,
                view.y + space::L,
                view.w - 2.0 * space::XXL,
                view.h - space::L - 72.0,
            );
            match &s.preview {
                Some(img) => {
                    let k = (area.w / img.width as f32).min((area.h - 56.0) / img.height as f32);
                    let (iw, ih) = (img.width as f32 * k, img.height as f32 * k);
                    let r = Rect::new(
                        area.x + (area.w - iw) / 2.0,
                        area.y + 56.0 + (area.h - 56.0 - ih) / 2.0,
                        iw,
                        ih,
                    );
                    ui.fill(r.shrink(-1.0), radius::S, t.border);
                    ferrite_ui::canvas::draw_image(ui.pix, img, r);
                }
                None => ui.text_center(
                    "Saved as a PDF.",
                    Rect::new(area.x, area.y + 56.0, area.w, area.h - 56.0),
                    text::BODY,
                    FontWeight::Regular,
                    t.text_dim,
                ),
            }
            let row = Rect::new(area.x, area.y, area.w, 36.0);
            let open_label = if s.preview.is_some() {
                "Open in Images"
            } else {
                "Open"
            };
            match ui.buttons_at(
                row,
                &[
                    ("Show in Files", ButtonKind::Secondary, true),
                    ("Print", ButtonKind::Secondary, true),
                    (open_label, ButtonKind::Primary, true),
                ],
            ) {
                Some(0) => {
                    let dir = s
                        .path
                        .parent()
                        .unwrap_or(&s.path)
                        .to_string_lossy()
                        .to_string();
                    let _ = ferrite_desktop::apps::spawn_detached("ferrite-files", &[dir]);
                }
                Some(1) => {
                    self.printing = Some(ferrite_desktop::print::print_file(&s.path));
                    self.message = Some(("Printing…".into(), true));
                }
                Some(_) => {
                    let app = if s.preview.is_some() {
                        "ferrite-images"
                    } else {
                        "ferrite-docs"
                    };
                    let _ = ferrite_desktop::apps::spawn_detached(
                        app,
                        &[s.path.to_string_lossy().to_string()],
                    );
                }
                None => {}
            }
        } else {
            ui.scope(view.shrink(space::XXL * 2.0), |ui| {
                ui.space(view.h * 0.25);
                ui.empty_state(
                    "Nothing scanned yet",
                    "Put a page on the glass or in the feeder, then press Scan.",
                );
            });
        }
        if let Some((m, ok)) = &self.message {
            ui.banner(m, !ok);
        }
    }
}

fn demo() -> ScanApp {
    let (w, h) = (850u32, 1100u32);
    let mut px = vec![250u8; (w * h * 4) as usize];
    // A page with lines of "text".
    for line in 0..34 {
        let y0 = 120 + line * 26;
        let len = if line % 7 == 6 {
            380
        } else {
            620 + (line * 37 % 90)
        };
        for y in y0..y0 + 9 {
            for x in 110..110 + len {
                let i = ((y * w + x) * 4) as usize;
                px[i] = 70;
                px[i + 1] = 70;
                px[i + 2] = 74;
            }
        }
    }
    let mut a = ScanApp {
        scanners: Some(vec![Scanner {
            device: "airscan:e0".into(),
            label: "HP OfficeJet 8010".into(),
        }]),
        finding: None,
        selected: 0,
        dpi: 1,
        color: true,
        pdf: false,
        scanning: None,
        last: None,
        message: None,
        printing: None,
    };
    a.last = Some(Scan {
        path: PathBuf::from("Scan 2026-12-14 10.12.03.png"),
        preview: Some(Image::from_rgba(w, h, px)),
    });
    a.message = Some((
        "Saved to Pictures/Scans as “Scan 2026-12-14 10.12.03.png”.".into(),
        true,
    ));
    a
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--screenshot") {
        let dir = PathBuf::from(args.get(i + 1).cloned().unwrap_or_else(|| ".".into()));
        let _ = std::fs::create_dir_all(&dir);
        let mut app = demo();
        let _ = ferrite_ui::render_png(&mut app, 1100, 720, &dir.join("scan.png"));
        return;
    }
    let options = WindowOptions {
        title: "Scanner".into(),
        app_id: "org.ferrite.Scanner".into(),
        size: (1100, 720),
        fullscreen: false,
    };
    if let Err(e) = ferrite_ui::run(Box::new(ScanApp::new()), options) {
        eprintln!("ferrite-scan: {e}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn list() {
        let out = "device `airscan:e0:HP OfficeJet 8010' is a eSCL HP OfficeJet 8010 ip=192.168.1.20\ndevice `pixma:04A91234' is a CANON Canon PIXMA MG3600 multi-function peripheral\n";
        let l = super::parse_list(out);
        assert_eq!(l.len(), 2);
        assert_eq!(l[0].label, "HP OfficeJet 8010");
        assert_eq!(l[0].device, "airscan:e0:HP OfficeJet 8010");
    }
}
