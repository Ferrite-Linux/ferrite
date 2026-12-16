//! Space-bar previews. Decoding runs off the UI thread, with no external
//! application launched and no writes to the selected file.
use ferrite_ui::{ButtonKind, FontWeight, Image, Key, Rect, Ui, theme::text};
use std::{
    io::Read,
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, TryRecvError},
};

pub struct Preview {
    name: String,
    rx: Option<Receiver<Content>>,
    content: Content,
}
enum Content {
    Picture(Image),
    Lines(String),
}

impl Preview {
    pub fn new(path: PathBuf) -> Self {
        let name = path
            .file_name()
            .unwrap_or_default()
            .to_string_lossy()
            .into_owned();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ =
                tx.send(load(&path).unwrap_or_else(|| {
                    Content::Lines("No preview available for this file.".into())
                }));
        });
        Self {
            name,
            rx: Some(rx),
            content: Content::Lines("Loading…".into()),
        }
    }
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        self.content = match rx.try_recv() {
            Ok(c) => c,
            Err(TryRecvError::Empty) => return false,
            Err(TryRecvError::Disconnected) => Content::Lines("Preview unavailable.".into()),
        };
        self.rx = None;
        true
    }
    pub fn show(&self, ui: &mut Ui) -> bool {
        ui.dialog(760., 570., |ui, r| {
            let t = ui.theme.clone();
            ui.text_in(
                &self.name,
                Rect::new(r.x, r.y, r.w - 90., 34.),
                text::TITLE3,
                FontWeight::Semibold,
                t.text,
                false,
            );
            let area = Rect::new(r.x, r.y + 48., r.w.max(1.), (r.h - 48.).max(1.));
            match &self.content {
                Content::Picture(img) => {
                    let scale = (area.w / img.width as f32).min(area.h / img.height as f32);
                    ui.image(
                        img,
                        area.center(img.width as f32 * scale, img.height as f32 * scale),
                    );
                }
                Content::Lines(lines) => {
                    for (n, line) in lines.lines().take((area.h / 22.) as usize).enumerate() {
                        ui.text_in(
                            line,
                            Rect::new(area.x, area.y + n as f32 * 22., area.w, 22.),
                            text::BODY,
                            FontWeight::Regular,
                            t.text,
                            false,
                        );
                    }
                }
            }
            ui.button_at(
                "Close",
                Rect::new(r.right() - 78., r.y, 78., 34.),
                ButtonKind::Secondary,
                true,
            ) || ui.input.key(Key::Escape)
                || ui.input.text == " "
        })
    }
}

fn load(path: &Path) -> Option<Content> {
    let meta = path.metadata().ok()?;
    if !meta.is_file() {
        return None;
    }
    let ext = path
        .extension()
        .unwrap_or_default()
        .to_string_lossy()
        .to_ascii_lowercase();
    match ext.as_str() {
        "png" | "jpeg" | "jpg" | "gif" | "webp" | "bmp" | "tiff" | "ico"
            if meta.len() <= 64 * 1024 * 1024 =>
        {
            let mut reader = image::ImageReader::open(path)
                .ok()?
                .with_guessed_format()
                .ok()?;
            let mut limits = image::Limits::default();
            limits.max_alloc = Some(160 * 1024 * 1024);
            reader.limits(limits);
            let rgba = reader.decode().ok()?.thumbnail(1400, 1000).into_rgba8();
            Some(Content::Picture(Image::from_rgba(
                rgba.width(),
                rgba.height(),
                rgba.into_raw(),
            )))
        }
        "pdf" if meta.len() <= 64 * 1024 * 1024 => {
            use hayro::{PixmapSettings, hayro_syntax::Pdf, vello_cpu::color::palette::css::WHITE};
            let pdf = Pdf::new(std::fs::read(path).ok()?).ok()?;
            let page = pdf.pages().first()?;
            let (w, h) = page.render_dimensions();
            if !w.is_finite() || !h.is_finite() || w < 1. || h < 1. {
                return None;
            }
            let scale = (1400. / w).min(1000. / h);
            let pix = hayro::render(
                page,
                &Default::default(),
                &Default::default(),
                &Default::default(),
                &PixmapSettings {
                    x_scale: scale,
                    y_scale: scale,
                    bg_color: WHITE,
                },
            );
            Some(Content::Picture(Image {
                width: pix.width() as u32,
                height: pix.height() as u32,
                data: pix.data_as_u8_slice().to_vec(),
            }))
        }
        "mp3" | "mp4" | "m4v" | "mov" | "mkv" | "webm" | "flac" | "ogg" | "m4a" | "wav" => {
            let output = std::process::Command::new("ffmpeg")
                .args([
                    "-nostdin",
                    "-v",
                    "quiet",
                    "-protocol_whitelist",
                    "file",
                    "-format_whitelist",
                    "mp3,mov,matroska,webm,flac,ogg,wav",
                    "-i",
                ])
                .arg(path)
                .args([
                    "-map",
                    "0:v:0",
                    "-frames:v",
                    "1",
                    "-vf",
                    "scale=900:600:force_original_aspect_ratio=decrease",
                    "-c:v",
                    "png",
                    "-f",
                    "image2pipe",
                    "pipe:1",
                ])
                .output()
                .ok()?;
            if !output.status.success() {
                return Some(Content::Lines(format!(
                    "{}  ·  {}",
                    ferrite_desktop::kind_name(path, false),
                    ferrite_ui::picker::human_size(meta.len())
                )));
            }
            let img = image::load_from_memory(&output.stdout).ok()?.into_rgba8();
            Some(Content::Picture(Image::from_rgba(
                img.width(),
                img.height(),
                img.into_raw(),
            )))
        }
        _ => {
            let mut bytes = Vec::new();
            std::fs::File::open(path)
                .ok()?
                .take(8192)
                .read_to_end(&mut bytes)
                .ok()?;
            if bytes.contains(&0) {
                return None;
            }
            Some(Content::Lines(String::from_utf8_lossy(&bytes).into_owned()))
        }
    }
}

#[test]
fn previews_images_text_and_rejects_binary() {
    let dir = std::env::temp_dir().join(format!("ferrite-preview-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let file = dir.join("sample.txt");
    std::fs::write(&file, "Hello Ferrite").unwrap();
    assert!(matches!(load(&file),Some(Content::Lines(line)) if line=="Hello Ferrite"));
    std::fs::write(&file, [0, 1, 2, 3]).unwrap();
    assert!(load(&file).is_none());
    std::fs::remove_file(file).unwrap();
    let picture = dir.join("test.png");
    image::RgbImage::new(10, 20).save(&picture).unwrap();
    assert!(matches!(load(&picture),Some(Content::Picture(img)) if img.height==2*img.width));
    std::fs::remove_file(picture).unwrap();
    std::fs::remove_dir(dir).unwrap();
}
