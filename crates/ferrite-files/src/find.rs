//! Bounded filename search. Dropping the receiver cancels the previous walk.
use super::*;
use std::sync::mpsc::{Sender, TryRecvError};

const LIMIT: usize = 200;
enum Event {
    Hit(PathBuf),
    Done(&'static str),
}
pub struct Find {
    root: PathBuf,
    hidden: bool,
    query: String,
    first: bool,
    cancel: Option<Sender<()>>,
    rx: Option<Receiver<Event>>,
    hits: Vec<PathBuf>,
    status: &'static str,
}

fn walk(root: PathBuf, query: String, hidden: bool, tx: Sender<Event>, cancel: Receiver<()>) {
    let mut pending = vec![root];
    let mut count = 0;
    let mut skipped = false;
    let mut visited = 0;
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(dir) else {
            skipped = true;
            continue;
        };
        for entry in entries {
            if cancel.try_recv() != Err(TryRecvError::Empty) {
                return;
            }
            visited += 1;
            if visited > 100_000 {
                let _ = tx.send(Event::Done(
                    "Stopped after 100,000 entries. Try a smaller folder.",
                ));
                return;
            }
            let Ok(entry) = entry else {
                skipped = true;
                continue;
            };
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if !hidden && name.starts_with('.') {
                continue;
            }
            if name.to_lowercase().contains(&query) {
                if tx.send(Event::Hit(entry.path())).is_err() {
                    return;
                }
                count += 1;
                if count == LIMIT {
                    let _ = tx.send(Event::Done(
                        "First 200 matches. Refine your search to see others.",
                    ));
                    return;
                }
            }
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                pending.push(entry.path())
            }
        }
    }
    let _ = tx.send(Event::Done(if skipped {
        "Some folders could not be read."
    } else if count == 0 {
        "No matches"
    } else {
        "Select a match to show it in its folder."
    }));
}

impl Find {
    pub fn new(root: PathBuf, hidden: bool) -> Self {
        Self {
            root,
            hidden,
            first: true,
            query: String::new(),
            hits: vec![],
            rx: None,
            cancel: None,
            status: "Press Enter to search by name.",
        }
    }
    pub fn poll(&mut self) -> bool {
        let Some(rx) = &self.rx else { return false };
        let before = self.hits.len();
        loop {
            match rx.try_recv() {
                Ok(Event::Hit(path)) => self.hits.push(path),
                Ok(Event::Done(message)) => {
                    self.status = message;
                    break;
                }
                Err(TryRecvError::Empty) => return before != self.hits.len(),
                Err(_) => {
                    self.status = "Search interrupted.";
                    break;
                }
            }
        }
        self.rx = None;
        true
    }
    pub fn show(&mut self, ui: &mut Ui) -> (bool, Option<PathBuf>) {
        ui.dialog(640., 500., |ui, r| {
            let t = ui.theme.clone();
            ui.draw_text(
                "Find in this folder and subfolders",
                r.x,
                r.y,
                text::TITLE3,
                FontWeight::Semibold,
                t.text,
            );
            if self.first {
                ui.mem.focus = Some(ferrite_ui::ui::id("deep-query"));
                self.first = false
            }
            if ui.search_field(
                "deep-query",
                Rect::new(r.x, r.y + 42., r.w - 100., 36.),
                &mut self.query,
                "File or folder name",
            ) {
                self.cancel = None;
                self.rx = None;
                self.hits.clear();
                self.status = "Press Enter to search by name.";
            }
            let query = self.query.trim().to_lowercase();
            if (ui.button_at(
                "Find",
                Rect::new(r.right() - 88., r.y + 42., 88., 36.),
                ButtonKind::Secondary,
                !query.is_empty(),
            ) || ui.input.key(Key::Enter))
                && !query.is_empty()
            {
                let (tx, rx) = channel();
                let (stop, cancel) = channel();
                self.cancel = Some(stop);
                self.rx = Some(rx);
                self.hits.clear();
                self.status = "Searching…";
                ui.set_scroll("matches", 0.);
                let root = self.root.clone();
                let hidden = self.hidden;
                std::thread::spawn(move || walk(root, query, hidden, tx, cancel));
            }
            let area = Rect::new(r.x, r.y + 118., r.w, (r.h - 118.).max(0.));
            ui.text_in(
                self.status,
                Rect::new(r.x, r.y + 82., r.w, 32.),
                text::BODY,
                FontWeight::Regular,
                t.text,
                false,
            );
            let off = ui.scroll_area("matches", area, self.hits.len() as f32 * 36.);
            for (i, p) in self.hits.iter().enumerate() {
                let row = Rect::new(area.x, area.y + i as f32 * 36. - off, area.w - 12., 36.);
                if row.bottom() > area.bottom() || row.y < area.y {
                    continue;
                }
                if ui.list_item(&format!("find-{i}"), row, false).1 {
                    return (true, Some(p.clone()));
                }
                ui.text_in(
                    &p.strip_prefix(&self.root).unwrap_or(p).to_string_lossy(),
                    row,
                    text::BODY,
                    FontWeight::Regular,
                    t.text,
                    false,
                );
            }
            (
                ui.button_at(
                    "Close",
                    Rect::new(r.right() - 88., r.y, 88., 32.),
                    ButtonKind::Secondary,
                    true,
                ) || ui.input.key(Key::Escape),
                None,
            )
        })
    }
}

#[test]
fn nested_matches_skip_hidden_and_symlink_loops() {
    let root = std::env::temp_dir().join(format!("ferrite-find-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let nested = root.join("Downloads");
    std::fs::create_dir(&nested).unwrap();
    std::os::unix::fs::symlink(&root, nested.join("loop")).unwrap();
    std::fs::write(nested.join("Song.MP3"), []).unwrap();
    std::fs::write(root.join(".song.mp3"), []).unwrap();
    let (tx, rx) = channel();
    let (_stop, cancel) = channel();
    walk(root.clone(), "song".into(), false, tx, cancel);
    assert!(matches!(rx.recv(),Ok(Event::Hit(path)) if path==nested.join("Song.MP3")));
    assert!(matches!(rx.recv(), Ok(Event::Done(_))));
    std::fs::remove_dir_all(root).unwrap();
}
