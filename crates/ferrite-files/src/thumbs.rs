//! Image thumbnails, made on a worker thread and kept in memory.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::time::SystemTime;

use ferrite_ui::Image;

const SIZE: u32 = 128;
/// Don't decode huge files just for a thumbnail.
const MAX_BYTES: u64 = 60_000_000;

pub struct Thumbs {
    done: HashMap<PathBuf, (Option<SystemTime>, Option<Image>)>,
    pending: HashSet<PathBuf>,
    tx: Sender<PathBuf>,
    rx: Receiver<(PathBuf, Option<Image>)>,
}

impl Thumbs {
    pub fn new() -> Self {
        let (tx, jobs) = channel::<PathBuf>();
        let (done_tx, rx) = channel();
        std::thread::spawn(move || {
            while let Ok(p) = jobs.recv() {
                let img = make(&p);
                if done_tx.send((p, img)).is_err() {
                    break;
                }
            }
        });
        Self {
            done: HashMap::new(),
            pending: HashSet::new(),
            tx,
            rx,
        }
    }

    /// The thumbnail of `p`, or None while it's being made (or if it can't be).
    pub fn get(&mut self, p: &Path, modified: Option<SystemTime>) -> Option<&Image> {
        match self.done.get(p) {
            Some((m, _)) if *m == modified => {}
            _ => {
                if self.pending.insert(p.to_path_buf()) {
                    let _ = self.tx.send(p.to_path_buf());
                }
                if !self.done.contains_key(p) {
                    return None;
                }
            }
        }
        self.done.get(p).and_then(|(_, i)| i.as_ref())
    }

    /// Collect finished thumbnails; true if any arrived.
    pub fn poll(&mut self) -> bool {
        let mut any = false;
        while let Ok((p, img)) = self.rx.try_recv() {
            let m = std::fs::metadata(&p).ok().and_then(|m| m.modified().ok());
            self.pending.remove(&p);
            self.done.insert(p, (m, img));
            any = true;
        }
        if self.done.len() > 2000 {
            self.done.clear();
        }
        any
    }
}

fn make(p: &Path) -> Option<Image> {
    if std::fs::metadata(p).ok()?.len() > MAX_BYTES {
        return None;
    }
    let img = image::ImageReader::open(p)
        .ok()?
        .with_guessed_format()
        .ok()?
        .decode()
        .ok()?;
    let t = img.thumbnail(SIZE, SIZE).to_rgba8();
    let (w, h) = t.dimensions();
    Some(Image::from_rgba(w, h, t.into_raw()))
}
