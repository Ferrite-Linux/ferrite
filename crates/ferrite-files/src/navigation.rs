use super::*;
use ferrite_ui::TabEvent;

// Inactive tabs retain navigation state, but no stale directory listings.
#[derive(Clone)]
pub(super) struct Tab {
    loc: Location,
    back: Vec<Location>,
    forward: Vec<Location>,
    filter: String,
    scroll: f32,
}
impl Tab {
    pub fn new(path: PathBuf) -> Self {
        Self {
            loc: Location::Dir(path),
            back: Vec::new(),
            forward: Vec::new(),
            filter: String::new(),
            scroll: 0.,
        }
    }
    fn label(&self) -> String {
        match &self.loc {
            Location::Trash => "Trash".into(),
            Location::Dir(d) => d
                .file_name()
                .unwrap_or(d.as_os_str())
                .to_string_lossy()
                .into_owned(),
        }
    }
}

impl Files {
    fn save_tab(&mut self, ui: &Ui) {
        self.tabs[self.active_tab] = Tab {
            loc: self.loc.clone(),
            back: self.back.clone(),
            forward: self.forward.clone(),
            filter: self.search.clone(),
            scroll: ui.scroll_offset("files"),
        };
    }
    fn activate(&mut self, ui: &mut Ui, i: usize) {
        let t = &self.tabs[i];
        self.active_tab = i;
        self.loc = t.loc.clone();
        self.back.clone_from(&t.back);
        self.forward.clone_from(&t.forward);
        self.search.clone_from(&t.filter);
        ui.set_scroll("files", t.scroll);
        ui.mem.focus = None;
        self.selected.clear();
        self.anchor = None;
        self.reload();
    }
    pub fn new_tab(&mut self, ui: &mut Ui) {
        self.save_tab(ui);
        self.tabs.push(self.tabs[self.active_tab].clone());
        self.activate(ui, self.tabs.len() - 1);
    }
    pub fn tab_event(&mut self, ui: &mut Ui, event: TabEvent) {
        self.save_tab(ui);
        match event {
            TabEvent::Select(i) => self.activate(ui, i),
            TabEvent::Close(i) if self.tabs.len() > 1 => {
                self.tabs.remove(i);
                if i == self.active_tab {
                    self.activate(ui, i.min(self.tabs.len() - 1));
                } else if i < self.active_tab {
                    self.active_tab -= 1;
                }
            }
            _ => {}
        }
    }
    pub fn draw_tabs(&mut self, ui: &mut Ui, r: Rect) {
        let capacity = ((r.w - 48.) / 80.).floor().max(1.) as usize;
        let start = (self.active_tab + 1).saturating_sub(capacity);
        let mut labels: Vec<_> = self
            .tabs
            .iter()
            .skip(start)
            .take(capacity)
            .map(Tab::label)
            .collect();
        labels[self.active_tab - start] = self.title().unwrap_or_default();
        let strip = Rect::new(r.x, r.y, r.w - 40., r.h);
        ui.toolbar(r);
        if let Some(ev) = ui.tabs("folders", strip, &labels, &[], self.active_tab - start) {
            self.tab_event(
                ui,
                match ev {
                    TabEvent::Close(i) => TabEvent::Close(i + start),
                    TabEvent::Select(i) => TabEvent::Select(i + start),
                },
            );
        }
        if ui.icon_button(
            "new-tab",
            Glyph::Plus,
            Rect::new(r.right() - 36., r.y + 3., 30., 30.),
            false,
            true,
        ) {
            self.new_tab(ui);
        }
    }
    pub fn toggle_bookmark(&mut self) {
        let Some(dir) = self.dir().map(Path::to_owned) else {
            return;
        };
        let mut paths = self.bookmarks.clone();
        if let Some(i) = paths.iter().position(|p| p == &dir) {
            paths.remove(i);
        } else {
            paths.push(dir);
        }
        let result = save_bookmarks(&paths);
        match result {
            Ok(()) => self.bookmarks = paths,
            Err(e) => self.say(format!("Bookmarks: {e}"), true),
        }
    }
    pub fn undo_trash(&mut self) {
        let mut failed = Vec::new();
        let mut count = 0;
        let current = trash::list();
        for item in self.last_trash.drain(..) {
            if current.iter().any(|t| {
                t.path == item.path && t.original == item.original && t.deleted == item.deleted
            }) {
                if trash::restore(&item).is_ok() {
                    count += 1;
                } else {
                    failed.push(item);
                }
            }
        }
        self.last_trash = failed;
        self.reload();
        self.say(
            format!("Restored {count} items"),
            !self.last_trash.is_empty(),
        );
    }
}

fn bookmarks_path() -> PathBuf {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| ferrite_ui::picker::home().join(".config"))
        .join("ferrite/bookmarks.json")
}
pub fn bookmarks() -> Vec<PathBuf> {
    std::fs::read(bookmarks_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}
fn save_bookmarks(paths: &[PathBuf]) -> std::io::Result<()> {
    use std::io::Write;
    let file = bookmarks_path();
    std::fs::create_dir_all(file.parent().unwrap())?;
    let temp = file.with_extension(format!("{}.tmp", std::process::id()));
    let mut out = std::fs::File::create_new(&temp)?;
    out.write_all(&serde_json::to_vec(paths)?)?;
    std::fs::rename(temp, file)
}
