//! Text Editor: tabs, syntax colours, find and replace.

use std::path::{Path, PathBuf};
use std::time::Instant;

use ferrite_ui::editor::{EditorStyle, Lang, Pos, TextEdit};
use ferrite_ui::picker::{FilePicker, Picked};
use ferrite_ui::theme::text;
use ferrite_ui::widgets::{ICON_BUTTON, TOOLBAR};
use ferrite_ui::{
    App, ButtonKind, FontWeight, Glyph, Key, MenuItem, Rect, TabEvent, Ui, WindowOptions, size,
    space,
};

const TABS_H: f32 = 36.0;
const FIND_H: f32 = 44.0;
const STATUS_H: f32 = 28.0;
/// Files bigger than this open read-only-ish slowly; warn instead.
const MAX_FILE: u64 = 50_000_000;

struct Doc {
    path: Option<PathBuf>,
    edit: TextEdit,
    /// Untitled number.
    n: usize,
    /// The file ended with a newline (kept on save).
    trailing_newline: bool,
    crlf: bool,
}

impl Doc {
    fn title(&self) -> String {
        match &self.path {
            Some(p) => p
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default(),
            None if self.n <= 1 => "Untitled".into(),
            None => format!("Untitled {}", self.n),
        }
    }

    fn is_blank(&self) -> bool {
        self.path.is_none()
            && !self.edit.modified
            && self.edit.lines.len() == 1
            && self.edit.lines[0].is_empty()
    }

    fn contents(&self) -> String {
        let mut s = self.edit.text();
        if self.trailing_newline && !s.ends_with('\n') {
            s.push('\n');
        }
        if self.crlf {
            s = s.replace('\n', "\r\n");
        }
        s
    }
}

enum Pending {
    /// Ask to save `doc` before closing it; then close the window if `quit`.
    CloseDoc {
        doc: usize,
        quit: bool,
    },
    Picker {
        picker: FilePicker,
        save_doc: Option<usize>,
        then_close: Option<bool>,
    },
    GoToLine {
        value: String,
        first: bool,
    },
}

struct Editor {
    docs: Vec<Doc>,
    cur: usize,
    untitled: usize,
    find_open: bool,
    replace_open: bool,
    find: String,
    replace: String,
    focus_find: bool,
    pending: Option<Pending>,
    style: EditorStyle,
    message: Option<(String, bool, Instant)>,
    printing: Option<std::sync::mpsc::Receiver<Result<String, String>>>,
    exit: bool,
}

fn load(path: &Path) -> Result<Doc, String> {
    let meta =
        std::fs::metadata(path).map_err(|e| format!("Couldn't open {}: {e}", path.display()))?;
    if meta.len() > MAX_FILE {
        return Err(format!(
            "{} is too big to edit here ({} MB)",
            path.display(),
            meta.len() / 1_000_000
        ));
    }
    let bytes =
        std::fs::read(path).map_err(|e| format!("Couldn't open {}: {e}", path.display()))?;
    if bytes.iter().take(8000).any(|&b| b == 0) {
        return Err(format!("{} isn't a text file", path.display()));
    }
    let text = String::from_utf8_lossy(&bytes).to_string();
    let crlf = text.contains("\r\n");
    let trailing_newline = text.ends_with('\n');
    let body = text.strip_suffix('\n').unwrap_or(&text);
    let mut edit = TextEdit::new(body);
    edit.lang = Lang::from_path(path);
    Ok(Doc {
        path: Some(path.to_path_buf()),
        edit,
        n: 0,
        trailing_newline,
        crlf,
    })
}

impl Editor {
    fn new(files: &[PathBuf]) -> Self {
        let mut e = Self {
            docs: Vec::new(),
            cur: 0,
            untitled: 0,
            find_open: false,
            replace_open: false,
            find: String::new(),
            replace: String::new(),
            focus_find: false,
            pending: None,
            style: EditorStyle::default(),
            message: None,
            printing: None,
            exit: false,
        };
        for f in files {
            e.open(f);
        }
        if e.docs.is_empty() {
            e.new_doc();
        }
        e
    }

    /// Print what's in the tab now (saved or not), as plain text.
    fn print(&mut self) {
        let d = &self.docs[self.cur];
        let dir = std::env::var_os("XDG_RUNTIME_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(std::env::temp_dir);
        let file = dir.join(format!("ferrite-print-{}.txt", std::process::id()));
        match std::fs::write(&file, d.edit.text()) {
            Ok(()) => {
                self.printing = Some(ferrite_desktop::print::print_file(&file));
                self.say("Printing…", false);
            }
            Err(e) => self.say(format!("Couldn't print: {e}"), true),
        }
    }

    fn say(&mut self, msg: impl Into<String>, error: bool) {
        self.message = Some((msg.into(), error, Instant::now()));
    }

    fn new_doc(&mut self) {
        self.untitled += 1;
        self.docs.push(Doc {
            path: None,
            edit: TextEdit::new(""),
            n: self.untitled,
            trailing_newline: true,
            crlf: false,
        });
        self.cur = self.docs.len() - 1;
    }

    fn open(&mut self, path: &Path) {
        if let Some(i) = self
            .docs
            .iter()
            .position(|d| d.path.as_deref() == Some(path))
        {
            self.cur = i;
            return;
        }
        if !path.exists() {
            // A new file: start empty, save creates it.
            let mut edit = TextEdit::new("");
            edit.lang = Lang::from_path(path);
            self.docs.push(Doc {
                path: Some(path.to_path_buf()),
                edit,
                n: 0,
                trailing_newline: true,
                crlf: false,
            });
            self.cur = self.docs.len() - 1;
            return;
        }
        match load(path) {
            Ok(d) => {
                // Replace a blank Untitled tab.
                if self.docs.len() == 1 && self.docs[0].is_blank() {
                    self.docs[0] = d;
                    self.cur = 0;
                } else {
                    self.docs.push(d);
                    self.cur = self.docs.len() - 1;
                }
            }
            Err(e) => self.say(e, true),
        }
    }

    /// Save doc `i`; false if it needs a name first (or failed).
    fn save(&mut self, i: usize) -> bool {
        let Some(path) = self.docs[i].path.clone() else {
            return false;
        };
        match std::fs::write(&path, self.docs[i].contents()) {
            Ok(()) => {
                self.docs[i].edit.mark_saved();
                self.say(
                    format!(
                        "Saved {}",
                        path.file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default()
                    ),
                    false,
                );
                true
            }
            Err(e) => {
                self.say(format!("Couldn't save: {e}"), true);
                false
            }
        }
    }

    fn save_as(&mut self, i: usize, then_close: Option<bool>) {
        let d = &self.docs[i];
        let dir = d
            .path
            .as_ref()
            .and_then(|p| p.parent().map(Path::to_path_buf))
            .or_else(|| Some(ferrite_ui::picker::user_dir("DOCUMENTS")));
        let name = d
            .path
            .as_ref()
            .and_then(|p| p.file_name())
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| "Untitled.txt".into());
        self.pending = Some(Pending::Picker {
            picker: FilePicker::save("Save as", &name, dir),
            save_doc: Some(i),
            then_close,
        });
    }

    fn close(&mut self, i: usize, quit: bool) {
        if self.docs[i].edit.modified {
            self.cur = i;
            self.pending = Some(Pending::CloseDoc { doc: i, quit });
            return;
        }
        self.docs.remove(i);
        if self.docs.is_empty() {
            if quit {
                self.exit = true;
                return;
            }
            self.new_doc();
        }
        self.cur = self.cur.min(self.docs.len() - 1);
        if quit {
            self.quit();
        }
    }

    /// Close every tab, asking about unsaved ones one by one.
    fn quit(&mut self) {
        match self.docs.iter().position(|d| d.edit.modified) {
            Some(i) => {
                self.cur = i;
                self.pending = Some(Pending::CloseDoc { doc: i, quit: true });
            }
            None => self.exit = true,
        }
    }

    fn doc(&mut self) -> &mut Doc {
        &mut self.docs[self.cur]
    }
}

impl App for Editor {
    fn title(&self) -> Option<String> {
        let d = &self.docs[self.cur];
        Some(format!(
            "{}{} — Text Editor",
            if d.edit.modified { "• " } else { "" },
            d.title()
        ))
    }

    fn close_requested(&mut self) -> bool {
        if self.docs.iter().any(|d| d.edit.modified) {
            self.quit();
            false
        } else {
            true
        }
    }

    fn should_exit(&self) -> bool {
        self.exit
    }

    fn poll(&mut self) -> bool {
        if let Some(r) = self.printing.as_ref().and_then(|rx| rx.try_recv().ok()) {
            self.printing = None;
            match r {
                Ok(m) => self.say(m, false),
                Err(e) => self.say(e, true),
            }
            return true;
        }
        if self
            .message
            .as_ref()
            .is_some_and(|m| m.2.elapsed().as_secs() >= 3)
        {
            self.message = None;
            return true;
        }
        false
    }

    fn frame(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let (w, h) = (ui.width(), ui.area.h);
        let modal = self.pending.is_some() || ui.overlay_open();

        // ---- shortcuts ----
        if !modal {
            let c = |ch: char| ui.input.ctrl(ch);
            let shift = ui.input.mods.shift;
            if c('n') {
                self.new_doc();
            }
            if c('p') {
                self.print();
            }
            if c('o') {
                let dir = self.docs[self.cur]
                    .path
                    .as_ref()
                    .and_then(|p| p.parent().map(Path::to_path_buf));
                self.pending = Some(Pending::Picker {
                    picker: FilePicker::open("Open", &[], dir),
                    save_doc: None,
                    then_close: None,
                });
            }
            if c('s') {
                let i = self.cur;
                if shift || !self.save(i) && self.docs[i].path.is_none() {
                    self.save_as(i, None);
                }
            }
            if c('w') {
                self.close(self.cur, false);
            }
            if c('q') {
                self.quit();
            }
            if c('f') || c('h') {
                self.find_open = true;
                self.replace_open = c('h');
                self.focus_find = true;
                if let Some(sel) = self.docs[self.cur].edit.selected_text()
                    && !sel.contains('\n')
                {
                    self.find = sel;
                }
            }
            if c('g') {
                self.pending = Some(Pending::GoToLine {
                    value: String::new(),
                    first: true,
                });
            }
            if c('=') || c('+') {
                self.style.font_size = (self.style.font_size + 1.0).min(32.0);
            }
            if c('-') {
                self.style.font_size = (self.style.font_size - 1.0).max(9.0);
            }
            if c('0') {
                self.style.font_size = EditorStyle::default().font_size;
            }
            if ui.input.key(Key::Escape) && self.find_open {
                self.find_open = false;
                self.docs[self.cur].edit.search.clear();
            }
            // Ctrl+Tab / Ctrl+PageDown cycle tabs.
            if ui.input.mods.ctrl
                && (ui.input.keys.contains(&Key::Tab) || ui.input.keys.contains(&Key::PageDown))
            {
                self.cur = (self.cur + 1) % self.docs.len();
            }
            if ui.input.mods.ctrl && ui.input.keys.contains(&Key::PageUp) {
                self.cur = (self.cur + self.docs.len() - 1) % self.docs.len();
            }
        }

        // ---- toolbar ----
        let tb = Rect::new(0.0, 0.0, w, TOOLBAR);
        ui.toolbar(tb);
        let b = ICON_BUTTON;
        let by = (TOOLBAR - b) / 2.0;
        let mut x = space::S;
        if ui.icon_button("new", Glyph::Plus, Rect::new(x, by, b, b), false, true) {
            self.new_doc();
        }
        x += b + 2.0;
        let ow = ui.glyph_button_width("Open");
        if ui.glyph_button(
            "open",
            Glyph::FolderOpen,
            "Open",
            Rect::new(x, by, ow, b),
            true,
        ) {
            let dir = self.docs[self.cur]
                .path
                .as_ref()
                .and_then(|p| p.parent().map(Path::to_path_buf));
            self.pending = Some(Pending::Picker {
                picker: FilePicker::open("Open", &[], dir),
                save_doc: None,
                then_close: None,
            });
        }
        x += ow + 2.0;
        let sw = ui.glyph_button_width("Save");
        let can_save = self.docs[self.cur].edit.modified || self.docs[self.cur].path.is_none();
        if ui.glyph_button(
            "save",
            Glyph::Save,
            "Save",
            Rect::new(x, by, sw, b),
            can_save,
        ) {
            let i = self.cur;
            if !self.save(i) && self.docs[i].path.is_none() {
                self.save_as(i, None);
            }
        }
        x += sw + space::M;
        let (cu, cr) = (
            self.docs[self.cur].edit.can_undo(),
            self.docs[self.cur].edit.can_redo(),
        );
        if ui.icon_button("undo", Glyph::Undo, Rect::new(x, by, b, b), false, cu) {
            self.doc().edit.undo();
        }
        x += b + 2.0;
        if ui.icon_button("redo", Glyph::Redo, Rect::new(x, by, b, b), false, cr) {
            self.doc().edit.redo();
        }
        let mut rx = w - space::S - b;
        if ui.icon_button("menu", Glyph::Menu, Rect::new(rx, by, b, b), false, true) {
            ui.open_menu("main", Some((rx - 190.0, TOOLBAR - 4.0)));
        }
        rx -= b + 2.0;
        if ui.icon_button(
            "find",
            Glyph::Search,
            Rect::new(rx, by, b, b),
            self.find_open,
            true,
        ) {
            self.find_open = !self.find_open;
            self.focus_find = self.find_open;
            if !self.find_open {
                self.doc().edit.search.clear();
            }
        }
        // Title in the middle.
        let title = self.docs[self.cur].title();
        let sub = self.docs[self.cur]
            .path
            .as_ref()
            .and_then(|p| p.parent())
            .map(|p| {
                p.to_string_lossy().replacen(
                    &ferrite_ui::picker::home().to_string_lossy().to_string(),
                    "~",
                    1,
                )
            })
            .unwrap_or_default();
        let mid = Rect::new(w * 0.3, 0.0, w * 0.4, TOOLBAR);
        if sub.is_empty() {
            ui.text_center(&title, mid, text::BODY, FontWeight::Semibold, t.text);
        } else {
            let (tw, _) = ui.measure(&title, text::BODY, FontWeight::Semibold);
            ui.draw_text(
                &title,
                mid.x + (mid.w - tw) / 2.0,
                6.0,
                text::BODY,
                FontWeight::Semibold,
                t.text,
            );
            let (sw, _) = ui.measure(&sub, text::CAPTION, FontWeight::Regular);
            ui.draw_text(
                &sub,
                mid.x + (mid.w - sw.min(mid.w)) / 2.0,
                25.0,
                text::CAPTION,
                FontWeight::Regular,
                t.text_faint,
            );
        }

        // ---- tabs (only with more than one document) ----
        let mut y = TOOLBAR;
        if self.docs.len() > 1 {
            let tr = Rect::new(0.0, y, w, TABS_H);
            ui.fill(tr, 0.0, t.chrome);
            let labels: Vec<String> = self.docs.iter().map(Doc::title).collect();
            let dirty: Vec<bool> = self.docs.iter().map(|d| d.edit.modified).collect();
            match ui.tabs("tabs", tr, &labels, &dirty, self.cur) {
                Some(TabEvent::Select(i)) => self.cur = i,
                Some(TabEvent::Close(i)) => self.close(i, false),
                None => {}
            }
            ui.fill(Rect::new(0.0, tr.bottom() - 1.0, w, 1.0), 0.0, t.separator);
            y += TABS_H;
        }

        // ---- find bar ----
        if self.find_open {
            let rows = if self.replace_open { 2.0 } else { 1.0 };
            let fr = Rect::new(0.0, y, w, FIND_H * rows);
            ui.fill(fr, 0.0, t.surface);
            ui.fill(Rect::new(0.0, fr.bottom() - 1.0, w, 1.0), 0.0, t.separator);
            let fw = (w * 0.4).clamp(220.0, 420.0);
            let fy = y + (FIND_H - size::CONTROL_S) / 2.0;
            if self.focus_find {
                ui.mem.focus = Some(ferrite_ui::ui::id("find"));
                self.focus_find = false;
            }
            let before = self.find.clone();
            ui.text_field_at(
                "find",
                Rect::new(space::M, fy, fw, size::CONTROL_S),
                &mut self.find,
                "Find",
                false,
            );
            let changed = before != self.find;
            let focused_find = ui.mem.focus == Some(ferrite_ui::ui::id("find"));
            let find = self.find.clone();
            self.doc().edit.search = find.clone();
            let count = count_matches(&self.docs[self.cur].edit.lines, &find);
            let mut bx = space::M + fw + space::S;
            if ui.icon_button(
                "prev",
                Glyph::ChevronUp,
                Rect::new(bx, fy, size::CONTROL_S, size::CONTROL_S),
                false,
                count > 0,
            ) {
                self.doc().edit.find(&find, true);
            }
            bx += size::CONTROL_S + 2.0;
            if ui.icon_button(
                "next",
                Glyph::ChevronDown,
                Rect::new(bx, fy, size::CONTROL_S, size::CONTROL_S),
                false,
                count > 0,
            ) || focused_find && ui.input.key(Key::Enter) && !ui.input.mods.shift
            {
                self.doc().edit.find(&find, false);
            }
            if focused_find && ui.input.key(Key::Enter) && ui.input.mods.shift {
                self.doc().edit.find(&find, true);
            }
            if changed && !find.is_empty() {
                // Jump to the first match at or after the cursor as you type.
                let c = self.docs[self.cur].edit.cursor;
                let start = self.docs[self.cur]
                    .edit
                    .selection()
                    .map(|(a, _)| a)
                    .unwrap_or(c);
                self.doc().edit.move_to(start, false);
                self.doc().edit.find(&find, false);
            }
            bx += size::CONTROL_S + space::M;
            let label = if find.is_empty() {
                String::new()
            } else if count == 0 {
                "No matches".into()
            } else if count == 1 {
                "1 match".into()
            } else {
                format!("{count} matches")
            };
            ui.text_in(
                &label,
                Rect::new(bx, y, 120.0, FIND_H),
                text::SMALL,
                FontWeight::Regular,
                if count == 0 && !find.is_empty() {
                    t.danger
                } else {
                    t.text_dim
                },
                false,
            );
            if ui.icon_button(
                "replace-toggle",
                Glyph::Pencil,
                Rect::new(
                    w - space::M - 2.0 * size::CONTROL_S - 4.0,
                    fy,
                    size::CONTROL_S,
                    size::CONTROL_S,
                ),
                self.replace_open,
                true,
            ) {
                self.replace_open = !self.replace_open;
            }
            if ui.icon_button(
                "find-close",
                Glyph::Close,
                Rect::new(
                    w - space::M - size::CONTROL_S,
                    fy,
                    size::CONTROL_S,
                    size::CONTROL_S,
                ),
                false,
                true,
            ) {
                self.find_open = false;
                self.doc().edit.search.clear();
            }
            if self.replace_open {
                let ry = fy + FIND_H;
                ui.text_field_at(
                    "replace",
                    Rect::new(space::M, ry, fw, size::CONTROL_S),
                    &mut self.replace,
                    "Replace with",
                    false,
                );
                let mut bx = space::M + fw + space::S;
                let one_w = ui.button_width("Replace");
                if ui.button_at(
                    "Replace",
                    Rect::new(bx, ry, one_w, size::CONTROL_S),
                    ButtonKind::Secondary,
                    count > 0,
                ) {
                    let rep = self.replace.clone();
                    let ed = &mut self.doc().edit;
                    if ed.selected_text().as_deref() == Some(find.as_str()) {
                        ed.insert(&rep);
                    }
                    ed.find(&find, false);
                }
                bx += one_w + space::S;
                let all_w = ui.button_width("Replace all");
                if ui.button_at(
                    "Replace all",
                    Rect::new(bx, ry, all_w, size::CONTROL_S),
                    ButtonKind::Secondary,
                    count > 0,
                ) {
                    let rep = self.replace.clone();
                    let n = self.doc().edit.replace_all(&find, &rep);
                    self.say(format!("Replaced {n}"), false);
                }
            }
            y += fr.h;
        }

        // ---- the text ----
        let er = Rect::new(0.0, y, w, h - y - STATUS_H);
        let typing_elsewhere = ui
            .mem
            .focus
            .is_some_and(|f| f == ferrite_ui::ui::id("find") || f == ferrite_ui::ui::id("replace"));
        if !typing_elsewhere && !modal {
            ui.mem.focus = Some(ferrite_ui::ui::id("editor"));
        }
        let style = self.style;
        let cur = self.cur;
        ui.text_editor("editor", er, &mut self.docs[cur].edit, style);

        // ---- status bar ----
        let d = &self.docs[self.cur];
        let Pos { line, col } = d.edit.cursor;
        let mut left = format!("Line {}, Column {}", line + 1, col + 1);
        if let Some(s) = d.edit.selected_text() {
            left.push_str(&format!(" · {} selected", s.chars().count()));
        }
        let right = format!(
            "{}{} · {}",
            d.edit.lang.name(),
            if d.crlf { " · CRLF" } else { "" },
            if self.style.font_size == EditorStyle::default().font_size {
                "100%".to_string()
            } else {
                format!(
                    "{:.0}%",
                    self.style.font_size / EditorStyle::default().font_size * 100.0
                )
            }
        );
        ui.status_bar(Rect::new(0.0, h - STATUS_H, w, STATUS_H), &left, &right);

        // ---- menu ----
        if ui.menu_open("main") {
            let items = vec![
                MenuItem::new("New window").shortcut(""),
                MenuItem::new("Save as…")
                    .glyph(Glyph::Save)
                    .shortcut("Shift+Ctrl+S"),
                MenuItem::new("Print")
                    .glyph(Glyph::Printer)
                    .shortcut("Ctrl+P"),
                MenuItem::new("Find and replace")
                    .glyph(Glyph::Search)
                    .shortcut("Ctrl+H")
                    .separator(),
                MenuItem::new("Go to line…").shortcut("Ctrl+G"),
                MenuItem::new(if self.style.line_numbers {
                    "Hide line numbers"
                } else {
                    "Show line numbers"
                })
                .separator(),
                MenuItem::new("Bigger text")
                    .glyph(Glyph::ZoomIn)
                    .shortcut("Ctrl+="),
                MenuItem::new("Smaller text")
                    .glyph(Glyph::ZoomOut)
                    .shortcut("Ctrl+-"),
                MenuItem::new("Close tab").shortcut("Ctrl+W").separator(),
            ];
            match ui.menu("main", &items) {
                Some(0) => {
                    let _ = std::process::Command::new(
                        std::env::current_exe().unwrap_or_else(|_| "ferrite-text".into()),
                    )
                    .spawn();
                }
                Some(1) => self.save_as(self.cur, None),
                Some(2) => self.print(),
                Some(3) => {
                    self.find_open = true;
                    self.replace_open = true;
                    self.focus_find = true;
                }
                Some(4) => {
                    self.pending = Some(Pending::GoToLine {
                        value: String::new(),
                        first: true,
                    })
                }
                Some(5) => self.style.line_numbers = !self.style.line_numbers,
                Some(6) => self.style.font_size = (self.style.font_size + 1.0).min(32.0),
                Some(7) => self.style.font_size = (self.style.font_size - 1.0).max(9.0),
                Some(_) => self.close(self.cur, false),
                None => {}
            }
        }

        self.pending_ui(ui);
        if let Some((m, err, _)) = &self.message {
            ui.banner(m, *err);
        }
    }
}

fn count_matches(lines: &[String], needle: &str) -> usize {
    if needle.is_empty() {
        return 0;
    }
    let n = needle.to_lowercase();
    lines
        .iter()
        .map(|l| l.to_lowercase().matches(&n).count())
        .sum()
}

impl Editor {
    fn pending_ui(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let Some(mut p) = self.pending.take() else {
            return;
        };
        let mut keep = true;
        match &mut p {
            Pending::CloseDoc { doc, quit } => {
                let (doc, quit) = (*doc, *quit);
                let name = self.docs[doc].title();
                match ui.alert(
                    &format!("Save changes to “{name}”?"),
                    "If you don't save, your changes are lost.",
                    &[
                        ("Don't save", ButtonKind::Danger),
                        ("Cancel", ButtonKind::Secondary),
                        ("Save", ButtonKind::Primary),
                    ],
                    1,
                ) {
                    Some(0) => {
                        keep = false;
                        self.docs[doc].edit.modified = false;
                        self.close(doc, quit);
                    }
                    Some(1) => keep = false,
                    Some(_) => {
                        keep = false;
                        if self.save(doc) {
                            self.close(doc, quit);
                        } else if self.docs[doc].path.is_none() {
                            self.save_as(doc, Some(quit));
                        }
                    }
                    None => {}
                }
            }
            Pending::Picker {
                picker,
                save_doc,
                then_close,
            } => match ui.file_picker(picker) {
                Picked::Cancel => keep = false,
                Picked::Path(path) => {
                    keep = false;
                    match *save_doc {
                        Some(i) => {
                            self.docs[i].path = Some(path.clone());
                            self.docs[i].edit.lang = Lang::from_path(&path);
                            if self.save(i)
                                && let Some(quit) = *then_close
                            {
                                self.close(i, quit);
                            }
                        }
                        None => self.open(&path),
                    }
                }
                Picked::Nothing => {}
            },
            Pending::GoToLine { value, first } => {
                let total = self.docs[self.cur].edit.lines.len();
                let res = ui.dialog(340.0, 170.0, |ui, r| {
                    ui.draw_text(
                        "Go to line",
                        r.x,
                        r.y,
                        text::TITLE3,
                        FontWeight::Semibold,
                        t.text,
                    );
                    if *first {
                        ui.mem.focus = Some(ferrite_ui::ui::id("goto"));
                        *first = false;
                    }
                    ui.text_field_at(
                        "goto",
                        Rect::new(r.x, r.y + 40.0, r.w, size::CONTROL),
                        value,
                        &format!("1 – {total}"),
                        false,
                    );
                    value.retain(|c| c.is_ascii_digit());
                    let ok = value.parse::<usize>().is_ok_and(|n| n >= 1);
                    let mut c = ui.buttons_at(
                        Rect::new(r.x, r.bottom() - size::CONTROL, r.w, size::CONTROL),
                        &[
                            ("Cancel", ButtonKind::Secondary, true),
                            ("Go", ButtonKind::Primary, ok),
                        ],
                    );
                    if ui.input.key(Key::Escape) {
                        c = Some(0);
                    }
                    if ui.input.key(Key::Enter) && ok {
                        c = Some(1);
                    }
                    c
                });
                match res {
                    Some(0) => keep = false,
                    Some(_) => {
                        let n = value.parse::<usize>().unwrap_or(1).clamp(1, total);
                        self.doc().edit.move_to(
                            Pos {
                                line: n - 1,
                                col: 0,
                            },
                            false,
                        );
                        keep = false;
                    }
                    None => {}
                }
            }
        }
        if keep {
            self.pending = Some(p);
        }
    }
}

const DEMO: &str = r#"//! Ferrite's text editor, editing itself.

use std::path::PathBuf;

/// A document in a tab.
struct Doc {
    path: Option<PathBuf>,
    modified: bool,
}

fn main() {
    let docs: Vec<Doc> = Vec::new();
    // Tabs appear when there is more than one document.
    for (i, d) in docs.iter().enumerate() {
        println!("{i}: {:?} {}", d.path, d.modified);
    }
    let answer = 42;
    assert_eq!(answer * 2, 84, "maths still works");
}
"#;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--screenshot") {
        let dir = PathBuf::from(args.get(i + 1).cloned().unwrap_or_else(|| ".".into()));
        let _ = std::fs::create_dir_all(&dir);
        let mut app = Editor::new(&[]);
        let mut edit = TextEdit::new(DEMO.trim_end());
        edit.lang = Lang::Rust;
        edit.move_to(Pos { line: 11, col: 14 }, false);
        edit.move_to(Pos { line: 11, col: 18 }, true);
        app.docs[0] = Doc {
            path: Some(ferrite_ui::picker::home().join("Projects/editor/src/main.rs")),
            edit,
            n: 0,
            trailing_newline: true,
            crlf: false,
        };
        app.docs[0].edit.modified = true;
        app.untitled = 1;
        app.docs.push(Doc {
            path: Some(ferrite_ui::picker::home().join("Projects/editor/README.md")),
            edit: TextEdit::new("# Editor"),
            n: 0,
            trailing_newline: true,
            crlf: false,
        });
        app.find_open = true;
        app.find = "docs".into();
        let _ = ferrite_ui::render_png(&mut app, 1000, 680, &dir.join("text-editor.png"));
        return;
    }
    let files: Vec<PathBuf> = args
        .iter()
        .filter(|a| !a.starts_with('-'))
        .map(|a| PathBuf::from(a.strip_prefix("file://").unwrap_or(a)))
        .map(|p| std::path::absolute(&p).unwrap_or(p))
        .collect();
    let app = Editor::new(&files);
    let options = WindowOptions {
        title: "Text Editor".into(),
        app_id: "org.ferrite.TextEditor".into(),
        size: (1000, 680),
        fullscreen: false,
    };
    if let Err(e) = ferrite_ui::run(Box::new(app), options) {
        eprintln!("ferrite-text: {e}");
        std::process::exit(1);
    }
}
