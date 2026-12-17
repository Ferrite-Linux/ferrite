//! A multi-line text editor widget: monospace, selection, undo/redo,
//! clipboard, search, auto-indent, line numbers and light syntax colouring.

use crate::canvas::{FontWeight, Rect};
use crate::theme::{Color, radius, space};
use crate::ui::{Clip, Key, Ui};

/// A position: line and column, counted in characters.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord)]
pub struct Pos {
    pub line: usize,
    pub col: usize,
}

#[derive(Clone)]
struct Snapshot {
    lines: Vec<String>,
    cursor: Pos,
}

/// Languages the editor colours.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Lang {
    Plain,
    Rust,
    C,
    Python,
    Shell,
    JavaScript,
    Json,
    Toml,
    Markdown,
    Html,
}

impl Lang {
    /// Guess from a file name.
    pub fn from_path(path: &std::path::Path) -> Lang {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        match ext.as_str() {
            "rs" => Lang::Rust,
            "c" | "h" | "cpp" | "cc" | "hpp" | "cxx" | "java" | "go" | "cs" | "swift" | "kt" => {
                Lang::C
            }
            "py" | "pyw" => Lang::Python,
            "sh" | "bash" | "zsh" | "fish" => Lang::Shell,
            "js" | "mjs" | "cjs" | "ts" | "tsx" | "jsx" => Lang::JavaScript,
            "json" => Lang::Json,
            "toml" | "ini" | "conf" | "cfg" | "desktop" | "service" | "yaml" | "yml" => Lang::Toml,
            "md" | "markdown" => Lang::Markdown,
            "html" | "htm" | "xml" | "svg" => Lang::Html,
            _ if name == "Containerfile"
                || name == "Dockerfile"
                || name == "justfile"
                || name.starts_with(".bash") =>
            {
                Lang::Shell
            }
            _ => Lang::Plain,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Lang::Plain => "Plain text",
            Lang::Rust => "Rust",
            Lang::C => "C-like",
            Lang::Python => "Python",
            Lang::Shell => "Shell",
            Lang::JavaScript => "JavaScript",
            Lang::Json => "JSON",
            Lang::Toml => "Config",
            Lang::Markdown => "Markdown",
            Lang::Html => "HTML/XML",
        }
    }

    fn line_comment(self) -> Option<&'static str> {
        match self {
            Lang::Rust | Lang::C | Lang::JavaScript => Some("//"),
            Lang::Python | Lang::Shell | Lang::Toml => Some("#"),
            _ => None,
        }
    }

    fn keywords(self) -> &'static [&'static str] {
        match self {
            Lang::Rust => &[
                "as", "async", "await", "break", "const", "continue", "crate", "dyn", "else",
                "enum", "extern", "false", "fn", "for", "if", "impl", "in", "let", "loop", "match",
                "mod", "move", "mut", "pub", "ref", "return", "self", "Self", "static", "struct",
                "super", "trait", "true", "type", "unsafe", "use", "where", "while",
            ],
            Lang::C => &[
                "auto",
                "break",
                "case",
                "char",
                "class",
                "const",
                "continue",
                "default",
                "do",
                "double",
                "else",
                "enum",
                "extern",
                "float",
                "for",
                "func",
                "goto",
                "if",
                "import",
                "int",
                "long",
                "namespace",
                "new",
                "nullptr",
                "package",
                "private",
                "public",
                "return",
                "short",
                "signed",
                "sizeof",
                "static",
                "struct",
                "switch",
                "template",
                "this",
                "typedef",
                "union",
                "unsigned",
                "using",
                "void",
                "volatile",
                "while",
                "true",
                "false",
                "#include",
                "#define",
            ],
            Lang::Python => &[
                "and", "as", "assert", "async", "await", "break", "class", "continue", "def",
                "del", "elif", "else", "except", "False", "finally", "for", "from", "global", "if",
                "import", "in", "is", "lambda", "None", "nonlocal", "not", "or", "pass", "raise",
                "return", "True", "try", "while", "with", "yield", "self",
            ],
            Lang::Shell => &[
                "if", "then", "else", "elif", "fi", "for", "in", "do", "done", "while", "until",
                "case", "esac", "function", "return", "export", "local", "readonly", "set",
                "unset", "echo", "exit", "source", "RUN", "FROM", "COPY", "ARG", "ENV", "WORKDIR",
            ],
            Lang::JavaScript => &[
                "async",
                "await",
                "break",
                "case",
                "catch",
                "class",
                "const",
                "continue",
                "default",
                "delete",
                "do",
                "else",
                "export",
                "extends",
                "false",
                "finally",
                "for",
                "from",
                "function",
                "if",
                "import",
                "in",
                "instanceof",
                "interface",
                "let",
                "new",
                "null",
                "of",
                "return",
                "static",
                "super",
                "switch",
                "this",
                "throw",
                "true",
                "try",
                "type",
                "typeof",
                "undefined",
                "var",
                "void",
                "while",
                "yield",
            ],
            Lang::Json => &["true", "false", "null"],
            Lang::Toml => &["true", "false"],
            _ => &[],
        }
    }
}

/// Token kinds for colouring.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Tok {
    Text,
    Keyword,
    Str,
    Num,
    Comment,
    Type,
    Punct,
}

/// The editor's state; keep one per open document.
pub struct TextEdit {
    pub lines: Vec<String>,
    pub cursor: Pos,
    /// The other end of the selection, if any.
    pub anchor: Option<Pos>,
    pub lang: Lang,
    /// Text changed since the last [`TextEdit::mark_saved`].
    pub modified: bool,
    /// Text to highlight (search).
    pub search: String,
    undo: Vec<Snapshot>,
    redo: Vec<Snapshot>,
    /// The last edit was typing (consecutive typing is one undo step).
    typing: bool,
    /// Column the cursor wants when moving up/down through short lines.
    want_col: Option<usize>,
    dragging: bool,
    scroll_x: f32,
    /// The cursor moved: scroll it into view on the next draw.
    reveal: bool,
}

impl Default for TextEdit {
    fn default() -> Self {
        Self::new("")
    }
}

const TAB: usize = 4;

impl TextEdit {
    pub fn new(text: &str) -> Self {
        let mut lines: Vec<String> = text
            .split('\n')
            .map(|l| l.trim_end_matches('\r').to_string())
            .collect();
        if lines.is_empty() {
            lines.push(String::new());
        }
        Self {
            lines,
            cursor: Pos::default(),
            anchor: None,
            lang: Lang::Plain,
            modified: false,
            search: String::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            typing: false,
            want_col: None,
            dragging: false,
            scroll_x: 0.0,
            reveal: true,
        }
    }

    pub fn text(&self) -> String {
        self.lines.join("\n")
    }

    pub fn mark_saved(&mut self) {
        self.modified = false;
    }

    fn len(&self, line: usize) -> usize {
        self.lines[line].chars().count()
    }

    fn byte(&self, p: Pos) -> usize {
        let l = &self.lines[p.line];
        l.char_indices()
            .nth(p.col)
            .map(|(b, _)| b)
            .unwrap_or(l.len())
    }

    fn clamp(&self, p: Pos) -> Pos {
        let line = p.line.min(self.lines.len() - 1);
        Pos {
            line,
            col: p.col.min(self.len(line)),
        }
    }

    /// The selection as (start, end), if it is not empty.
    pub fn selection(&self) -> Option<(Pos, Pos)> {
        let a = self.anchor?;
        if a == self.cursor {
            return None;
        }
        Some(if a < self.cursor {
            (a, self.cursor)
        } else {
            (self.cursor, a)
        })
    }

    pub fn selected_text(&self) -> Option<String> {
        let (a, b) = self.selection()?;
        Some(self.range_text(a, b))
    }

    fn range_text(&self, a: Pos, b: Pos) -> String {
        if a.line == b.line {
            return self.lines[a.line][self.byte(a)..self.byte(b)].to_string();
        }
        let mut s = self.lines[a.line][self.byte(a)..].to_string();
        for l in &self.lines[a.line + 1..b.line] {
            s.push('\n');
            s.push_str(l);
        }
        s.push('\n');
        s.push_str(&self.lines[b.line][..self.byte(b)]);
        s
    }

    fn snapshot(&mut self, typing: bool) {
        if typing && self.typing {
            return;
        }
        self.undo.push(Snapshot {
            lines: self.lines.clone(),
            cursor: self.cursor,
        });
        if self.undo.len() > 300 {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.typing = typing;
    }

    pub fn undo(&mut self) {
        if let Some(s) = self.undo.pop() {
            self.redo.push(Snapshot {
                lines: std::mem::replace(&mut self.lines, s.lines),
                cursor: self.cursor,
            });
            self.cursor = self.clamp(s.cursor);
            self.anchor = None;
            self.modified = true;
            self.typing = false;
            self.reveal = true;
        }
    }

    pub fn redo(&mut self) {
        if let Some(s) = self.redo.pop() {
            self.undo.push(Snapshot {
                lines: std::mem::replace(&mut self.lines, s.lines),
                cursor: self.cursor,
            });
            self.cursor = self.clamp(s.cursor);
            self.anchor = None;
            self.modified = true;
            self.typing = false;
            self.reveal = true;
        }
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }
    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Remove the selection; returns true if there was one.
    fn delete_selection(&mut self) -> bool {
        let Some((a, b)) = self.selection() else {
            self.anchor = None;
            return false;
        };
        let tail = self.lines[b.line][self.byte(b)..].to_string();
        let ab = self.byte(a);
        self.lines[a.line].truncate(ab);
        self.lines[a.line].push_str(&tail);
        self.lines.drain(a.line + 1..=b.line);
        self.cursor = a;
        self.anchor = None;
        true
    }

    /// Insert `text` at the cursor, replacing the selection.
    pub fn insert(&mut self, text: &str) {
        self.snapshot(!text.contains('\n') && text.chars().count() == 1);
        self.delete_selection();
        let at = self.byte(self.cursor);
        let tail = self.lines[self.cursor.line].split_off(at);
        let mut parts = text.split('\n');
        let first = parts.next().unwrap_or("");
        self.lines[self.cursor.line].push_str(first);
        let mut line = self.cursor.line;
        let mut col = self.cursor.col + first.chars().count();
        for p in parts {
            line += 1;
            self.lines
                .insert(line, p.trim_end_matches('\r').to_string());
            col = self.lines[line].chars().count();
        }
        self.lines[line].push_str(&tail);
        self.cursor = Pos { line, col };
        self.modified = true;
        self.want_col = None;
        self.reveal = true;
    }

    fn newline(&mut self) {
        let indent: String = self.lines[self.cursor.line]
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let before: String = self.lines[self.cursor.line]
            .chars()
            .take(self.cursor.col)
            .collect();
        let extra = if matches!(
            before.trim_end().chars().last(),
            Some('{' | '(' | '[' | ':')
        ) && self.lang != Lang::Plain
        {
            " ".repeat(TAB)
        } else {
            String::new()
        };
        self.typing = false;
        self.insert(&format!("\n{indent}{extra}"));
    }

    fn backspace(&mut self) {
        self.snapshot(true);
        if self.delete_selection() {
            self.modified = true;
            return;
        }
        let c = self.cursor;
        if c.col > 0 {
            // Inside leading spaces, remove back to the previous tab stop.
            let line = &self.lines[c.line];
            let lead = line.chars().take(c.col).all(|ch| ch == ' ');
            let n = if lead && c.col >= TAB {
                (c.col - 1) % TAB + 1
            } else {
                1
            };
            let from = Pos {
                line: c.line,
                col: c.col - n,
            };
            let (a, b) = (self.byte(from), self.byte(c));
            self.lines[c.line].replace_range(a..b, "");
            self.cursor = from;
        } else if c.line > 0 {
            let l = self.lines.remove(c.line);
            let col = self.len(c.line - 1);
            self.lines[c.line - 1].push_str(&l);
            self.cursor = Pos {
                line: c.line - 1,
                col,
            };
        }
        self.modified = true;
        self.reveal = true;
    }

    fn delete(&mut self) {
        self.snapshot(true);
        if self.delete_selection() {
            self.modified = true;
            return;
        }
        let c = self.cursor;
        if c.col < self.len(c.line) {
            let (a, b) = (
                self.byte(c),
                self.byte(Pos {
                    line: c.line,
                    col: c.col + 1,
                }),
            );
            self.lines[c.line].replace_range(a..b, "");
        } else if c.line + 1 < self.lines.len() {
            let l = self.lines.remove(c.line + 1);
            self.lines[c.line].push_str(&l);
        }
        self.modified = true;
    }

    /// Indent (or with `out`, unindent) the selected lines.
    fn indent(&mut self, out: bool) {
        self.snapshot(false);
        let (a, b) = self.selection().unwrap_or((self.cursor, self.cursor));
        for line in &mut self.lines[a.line..=b.line] {
            if out {
                let n = line.chars().take(TAB).take_while(|c| *c == ' ').count();
                line.replace_range(0..n, "");
            } else {
                line.insert_str(0, &" ".repeat(TAB));
            }
        }
        let shift = |p: Pos, s: &Self| Pos {
            line: p.line,
            col: if out {
                p.col.min(s.len(p.line))
            } else {
                p.col + TAB
            },
        };
        self.cursor = self.clamp(shift(self.cursor, self));
        self.anchor = self.anchor.map(|p| self.clamp(shift(p, self)));
        self.modified = true;
    }

    pub fn select_all(&mut self) {
        self.anchor = Some(Pos::default());
        let last = self.lines.len() - 1;
        self.cursor = Pos {
            line: last,
            col: self.len(last),
        };
    }

    /// Move to `p`, extending the selection if `extend`.
    pub fn move_to(&mut self, p: Pos, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = self.clamp(p);
        self.typing = false;
        self.reveal = true;
    }

    fn word_bounds(&self, p: Pos) -> (usize, usize) {
        let chars: Vec<char> = self.lines[p.line].chars().collect();
        let is_word = |c: char| c.is_alphanumeric() || c == '_';
        let mut a = p.col.min(chars.len());
        let mut b = a;
        while a > 0 && is_word(chars[a - 1]) {
            a -= 1;
        }
        while b < chars.len() && is_word(chars[b]) {
            b += 1;
        }
        (a, b)
    }

    fn word_left(&self, p: Pos) -> Pos {
        if p.col == 0 {
            return if p.line > 0 {
                Pos {
                    line: p.line - 1,
                    col: self.len(p.line - 1),
                }
            } else {
                p
            };
        }
        let chars: Vec<char> = self.lines[p.line].chars().collect();
        let mut c = p.col;
        while c > 0 && chars[c - 1].is_whitespace() {
            c -= 1;
        }
        let word = c > 0 && (chars[c - 1].is_alphanumeric() || chars[c - 1] == '_');
        while c > 0
            && !chars[c - 1].is_whitespace()
            && (chars[c - 1].is_alphanumeric() || chars[c - 1] == '_') == word
        {
            c -= 1;
        }
        Pos {
            line: p.line,
            col: c,
        }
    }

    fn word_right(&self, p: Pos) -> Pos {
        let chars: Vec<char> = self.lines[p.line].chars().collect();
        if p.col >= chars.len() {
            return if p.line + 1 < self.lines.len() {
                Pos {
                    line: p.line + 1,
                    col: 0,
                }
            } else {
                p
            };
        }
        let mut c = p.col;
        let word = chars[c].is_alphanumeric() || chars[c] == '_';
        while c < chars.len()
            && !chars[c].is_whitespace()
            && (chars[c].is_alphanumeric() || chars[c] == '_') == word
        {
            c += 1;
        }
        while c < chars.len() && chars[c].is_whitespace() {
            c += 1;
        }
        Pos {
            line: p.line,
            col: c,
        }
    }

    /// Find `needle` after (or with `back`, before) the cursor and select
    /// it. Case-insensitive. Returns false if there is none.
    pub fn find(&mut self, needle: &str, back: bool) -> bool {
        if needle.is_empty() {
            return false;
        }
        let n = needle.to_lowercase();
        let nlen = n.chars().count();
        let total = self.lines.len();
        let start = if back {
            self.selection().map(|s| s.0).unwrap_or(self.cursor)
        } else {
            self.cursor
        };
        for step in 0..=total {
            let li = if back {
                (start.line + total * 2 - step) % total
            } else {
                (start.line + step) % total
            };
            let hay = self.lines[li].to_lowercase();
            let cols: Vec<usize> = hay
                .match_indices(&n)
                .map(|(b, _)| hay[..b].chars().count())
                .collect();
            let hit = if back {
                cols.into_iter().rev().find(|&c| step > 0 || c < start.col)
            } else {
                cols.into_iter().find(|&c| step > 0 || c >= start.col)
            };
            if let Some(c) = hit {
                self.anchor = Some(Pos { line: li, col: c });
                self.cursor = Pos {
                    line: li,
                    col: c + nlen,
                };
                self.reveal = true;
                return true;
            }
        }
        false
    }

    /// Replace every match of `needle` with `with`; returns how many.
    pub fn replace_all(&mut self, needle: &str, with: &str) -> usize {
        if needle.is_empty() {
            return 0;
        }
        let count: usize = self.lines.iter().map(|l| l.matches(needle).count()).sum();
        if count > 0 {
            self.snapshot(false);
            for l in &mut self.lines {
                *l = l.replace(needle, with);
            }
            self.cursor = self.clamp(self.cursor);
            self.anchor = None;
            self.modified = true;
        }
        count
    }

    /// Visual column of `col` on `line` (tabs to the next stop).
    fn vcol(&self, line: usize, col: usize) -> usize {
        let mut v = 0;
        for ch in self.lines[line].chars().take(col) {
            v = if ch == '\t' {
                (v / TAB + 1) * TAB
            } else {
                v + 1
            };
        }
        v
    }

    /// Character column at visual column `v`.
    fn col_at(&self, line: usize, v: usize) -> usize {
        let mut vc = 0;
        for (i, ch) in self.lines[line].chars().enumerate() {
            let next = if ch == '\t' {
                (vc / TAB + 1) * TAB
            } else {
                vc + 1
            };
            if v < (vc + next).div_ceil(2) {
                return i;
            }
            vc = next;
        }
        self.len(line)
    }
}

/// Options for [`Ui::text_editor`].
#[derive(Clone, Copy)]
pub struct EditorStyle {
    pub font_size: f32,
    pub line_numbers: bool,
    pub highlight_line: bool,
}

impl Default for EditorStyle {
    fn default() -> Self {
        Self {
            font_size: 13.5,
            line_numbers: true,
            highlight_line: true,
        }
    }
}

fn tok_color(t: &crate::theme::Theme, k: Tok) -> Color {
    match k {
        Tok::Text => t.text,
        Tok::Keyword if t.dark => Color::hex(0xe8925f),
        Tok::Keyword => Color::hex(0xb5481a),
        Tok::Str if t.dark => Color::hex(0xa7c483),
        Tok::Str => Color::hex(0x3f7a2c),
        Tok::Num if t.dark => Color::hex(0xdcae6a),
        Tok::Num => Color::hex(0x9a6a10),
        Tok::Comment => t.text_faint,
        Tok::Type if t.dark => Color::hex(0x86b4c9),
        Tok::Type => Color::hex(0x2b6a8f),
        Tok::Punct => t.text_dim,
    }
}

/// Split one line into coloured spans. `block` carries an open `/* */`
/// comment from line to line.
fn spans(line: &str, lang: Lang, block: &mut bool) -> Vec<(Tok, String)> {
    let mut out: Vec<(Tok, String)> = Vec::new();
    let push = |out: &mut Vec<(Tok, String)>, k: Tok, s: &str| {
        if s.is_empty() {
            return;
        }
        if let Some(last) = out.last_mut()
            && last.0 == k
        {
            last.1.push_str(s);
            return;
        }
        out.push((k, s.to_string()));
    };
    if lang == Lang::Plain {
        push(&mut out, Tok::Text, line);
        return out;
    }
    if lang == Lang::Markdown {
        let k = if line.starts_with('#') {
            Tok::Keyword
        } else if line.starts_with("```") || line.starts_with("    ") {
            Tok::Str
        } else if line.trim_start().starts_with(['-', '*', '>']) {
            Tok::Type
        } else {
            Tok::Text
        };
        push(&mut out, k, line);
        return out;
    }
    let chars: Vec<char> = line.chars().collect();
    let s = |a: usize, b: usize| chars[a..b].iter().collect::<String>();
    let block_ok = matches!(lang, Lang::Rust | Lang::C | Lang::JavaScript);
    let mut i = 0;
    while i < chars.len() {
        if *block {
            let start = i;
            while i < chars.len() && !(chars[i] == '*' && chars.get(i + 1) == Some(&'/')) {
                i += 1;
            }
            if i < chars.len() {
                i += 2;
                *block = false;
            }
            push(&mut out, Tok::Comment, &s(start, i));
            continue;
        }
        let c = chars[i];
        let rest: String = chars[i..].iter().take(4).collect();
        if let Some(lc) = lang.line_comment()
            && rest.starts_with(lc)
            && (lc != "#" || i == 0 || chars[i - 1].is_whitespace())
        {
            push(&mut out, Tok::Comment, &s(i, chars.len()));
            break;
        }
        if block_ok && rest.starts_with("/*") {
            *block = true;
            push(&mut out, Tok::Comment, "/*");
            i += 2;
            continue;
        }
        if lang == Lang::Html {
            if c == '<' {
                let start = i;
                while i < chars.len() && chars[i] != '>' && !chars[i].is_whitespace() {
                    i += 1;
                }
                push(&mut out, Tok::Keyword, &s(start, i));
                continue;
            }
            if c == '>' || c == '/' && chars.get(i + 1) == Some(&'>') {
                push(&mut out, Tok::Keyword, &c.to_string());
                i += 1;
                continue;
            }
        }
        if c == '"' || c == '\'' || c == '`' {
            // A Rust lifetime ('a) is not a string.
            if c == '\''
                && lang == Lang::Rust
                && chars.get(i + 2) != Some(&'\'')
                && chars.get(i + 1) != Some(&'\\')
            {
                push(&mut out, Tok::Punct, "'");
                i += 1;
                continue;
            }
            let start = i;
            i += 1;
            while i < chars.len() && chars[i] != c {
                if chars[i] == '\\' {
                    i += 1;
                }
                i += 1;
            }
            i = (i + 1).min(chars.len());
            push(&mut out, Tok::Str, &s(start, i));
            continue;
        }
        if c.is_ascii_digit() {
            let start = i;
            while i < chars.len()
                && (chars[i].is_ascii_alphanumeric() || chars[i] == '.' || chars[i] == '_')
            {
                i += 1;
            }
            push(&mut out, Tok::Num, &s(start, i));
            continue;
        }
        if c.is_alphabetic()
            || c == '_'
            || (c == '#' && lang == Lang::C)
            || (c == '$' && lang == Lang::Shell)
        {
            let start = i;
            i += 1;
            while i < chars.len() && (chars[i].is_alphanumeric() || chars[i] == '_') {
                i += 1;
            }
            let w = s(start, i);
            let k = if lang.keywords().contains(&w.as_str()) {
                Tok::Keyword
            } else if c == '$'
                || (lang == Lang::Toml
                    && start == chars.iter().position(|c| !c.is_whitespace()).unwrap_or(0))
                || (c.is_uppercase()
                    && matches!(lang, Lang::Rust | Lang::C | Lang::JavaScript | Lang::Python))
            {
                Tok::Type
            } else {
                Tok::Text
            };
            push(&mut out, k, &w);
            continue;
        }
        let k = if c.is_whitespace() || c.is_alphanumeric() {
            Tok::Text
        } else {
            Tok::Punct
        };
        if lang == Lang::Toml && c == '[' && i == 0 {
            push(&mut out, Tok::Keyword, line);
            break;
        }
        push(&mut out, k, &c.to_string());
        i += 1;
    }
    out
}

fn expand_tabs(s: &str, start_v: usize) -> String {
    let mut out = String::new();
    let mut v = start_v;
    for ch in s.chars() {
        if ch == '\t' {
            let n = (v / TAB + 1) * TAB - v;
            out.push_str(&" ".repeat(n));
            v += n;
        } else {
            out.push(ch);
            v += 1;
        }
    }
    out
}

impl<'a, 'p> Ui<'a, 'p> {
    /// Draw and run a text editor in `r`. Returns true if the text changed.
    pub fn text_editor(
        &mut self,
        key: &str,
        r: Rect,
        ed: &mut TextEdit,
        style: EditorStyle,
    ) -> bool {
        let t = self.theme;
        let wid = self.wid(key);
        let fs = style.font_size;
        self.text.mono = true;
        let cw = self
            .text
            .measure("0000000000", fs, FontWeight::Regular, None)
            .0
            / 10.0;
        let lh = (fs * 1.5).round();
        self.text.mono = false;
        let digits = ed.lines.len().to_string().len().max(3);
        let gutter = if style.line_numbers {
            digits as f32 * cw + 2.0 * space::M
        } else {
            space::S
        };
        let text_x = r.x + gutter + space::S;
        let text_w = r.w - gutter - space::S - 10.0;
        let content_h = ed.lines.len() as f32 * lh + r.h * 0.5;

        let hovered = self.hovered(r);
        if self.input.pressed && hovered {
            self.mem.focus = Some(wid);
        }
        let focused = self.mem.focus == Some(wid);
        let before = ed.modified;
        let mut changed = false;

        // ---- keyboard ----
        if focused && !self.blocked() {
            let m = self.input.mods;
            for ch in self.input.text.chars() {
                if !ch.is_control() {
                    ed.insert(&ch.to_string());
                    changed = true;
                }
            }
            if let Some(p) = self.input.paste.as_ref().and_then(|p| p.text.clone()) {
                ed.typing = false;
                ed.insert(&p.replace("\r\n", "\n"));
                ed.typing = false;
                changed = true;
            }
            let page = ((r.h / lh) as usize).saturating_sub(2).max(1);
            for k in self.input.keys.clone() {
                let c = ed.cursor;
                match k {
                    Key::Left if m.ctrl => ed.move_to(ed.word_left(c), m.shift),
                    Key::Right if m.ctrl => ed.move_to(ed.word_right(c), m.shift),
                    Key::Left => match ed.selection() {
                        Some((a, _)) if !m.shift => ed.move_to(a, false),
                        _ if c.col > 0 => ed.move_to(
                            Pos {
                                col: c.col - 1,
                                ..c
                            },
                            m.shift,
                        ),
                        _ if c.line > 0 => ed.move_to(
                            Pos {
                                line: c.line - 1,
                                col: ed.len(c.line - 1),
                            },
                            m.shift,
                        ),
                        _ => {}
                    },
                    Key::Right => match ed.selection() {
                        Some((_, b)) if !m.shift => ed.move_to(b, false),
                        _ if c.col < ed.len(c.line) => ed.move_to(
                            Pos {
                                col: c.col + 1,
                                ..c
                            },
                            m.shift,
                        ),
                        _ if c.line + 1 < ed.lines.len() => ed.move_to(
                            Pos {
                                line: c.line + 1,
                                col: 0,
                            },
                            m.shift,
                        ),
                        _ => {}
                    },
                    Key::Up | Key::Down | Key::PageUp | Key::PageDown => {
                        let want = *ed.want_col.get_or_insert(ed.vcol(c.line, c.col));
                        let line = match k {
                            Key::Up => c.line.saturating_sub(1),
                            Key::PageUp => c.line.saturating_sub(page),
                            Key::Down => (c.line + 1).min(ed.lines.len() - 1),
                            _ => (c.line + page).min(ed.lines.len() - 1),
                        };
                        let col = ed.col_at(line, want);
                        ed.move_to(Pos { line, col }, m.shift);
                        ed.want_col = Some(want);
                    }
                    Key::Home if m.ctrl => ed.move_to(Pos::default(), m.shift),
                    Key::End if m.ctrl => {
                        let l = ed.lines.len() - 1;
                        ed.move_to(
                            Pos {
                                line: l,
                                col: ed.len(l),
                            },
                            m.shift,
                        )
                    }
                    Key::Home => {
                        // First non-blank, then column 0.
                        let first = ed.lines[c.line]
                            .chars()
                            .take_while(|ch| ch.is_whitespace())
                            .count();
                        let col = if c.col == first { 0 } else { first };
                        ed.move_to(Pos { col, ..c }, m.shift);
                    }
                    Key::End => ed.move_to(
                        Pos {
                            col: ed.len(c.line),
                            ..c
                        },
                        m.shift,
                    ),
                    Key::Enter => {
                        ed.newline();
                        changed = true;
                    }
                    Key::Backspace => {
                        ed.backspace();
                        changed = true;
                    }
                    Key::Delete => {
                        ed.delete();
                        changed = true;
                    }
                    Key::Tab => {
                        if ed.selection().is_some_and(|(a, b)| a.line != b.line) {
                            ed.indent(false);
                        } else {
                            let v = ed.vcol(c.line, c.col);
                            ed.typing = false;
                            ed.insert(&" ".repeat(TAB - v % TAB));
                        }
                        changed = true;
                    }
                    Key::ShiftTab => {
                        ed.indent(true);
                        changed = true;
                    }
                    Key::Ctrl('a') => ed.select_all(),
                    Key::Ctrl('z') if m.shift => {
                        ed.redo();
                        changed = true;
                    }
                    Key::Ctrl('z') => {
                        ed.undo();
                        changed = true;
                    }
                    Key::Ctrl('y') => {
                        ed.redo();
                        changed = true;
                    }
                    Key::Ctrl('c') | Key::Ctrl('x') => {
                        // Nothing selected: the whole line.
                        let (txt, line_mode) = match ed.selected_text() {
                            Some(s) => (s, false),
                            None => (ed.lines[c.line].clone() + "\n", true),
                        };
                        self.mem.clipboard_out = Some(Clip::Text(txt));
                        if k == Key::Ctrl('x') {
                            if line_mode {
                                ed.snapshot(false);
                                if ed.lines.len() > 1 {
                                    ed.lines.remove(c.line);
                                } else {
                                    ed.lines[0].clear();
                                }
                                ed.cursor = ed.clamp(Pos {
                                    line: c.line,
                                    col: 0,
                                });
                                ed.modified = true;
                            } else {
                                ed.snapshot(false);
                                ed.delete_selection();
                                ed.modified = true;
                            }
                            changed = true;
                        }
                    }
                    Key::Ctrl('d') => {
                        // Duplicate the line.
                        ed.snapshot(false);
                        let l = ed.lines[c.line].clone();
                        ed.lines.insert(c.line + 1, l);
                        ed.cursor.line += 1;
                        ed.modified = true;
                        changed = true;
                    }
                    Key::Ctrl('/') => {
                        if let Some(lc) = ed.lang.line_comment() {
                            ed.snapshot(false);
                            let (a, b) = ed.selection().unwrap_or((c, c));
                            let all =
                                (a.line..=b.line).all(|l| ed.lines[l].trim_start().starts_with(lc));
                            for l in a.line..=b.line {
                                let indent = ed.lines[l]
                                    .chars()
                                    .take_while(|ch| ch.is_whitespace())
                                    .count();
                                let bi = ed.byte(Pos {
                                    line: l,
                                    col: indent,
                                });
                                if all {
                                    let rest = ed.lines[l][bi..]
                                        .strip_prefix(lc)
                                        .unwrap_or(&ed.lines[l][bi..]);
                                    let rest = rest.strip_prefix(' ').unwrap_or(rest).to_string();
                                    ed.lines[l].truncate(bi);
                                    ed.lines[l].push_str(&rest);
                                } else {
                                    ed.lines[l].insert_str(bi, &format!("{lc} "));
                                }
                            }
                            ed.cursor = ed.clamp(ed.cursor);
                            ed.modified = true;
                            changed = true;
                        }
                    }
                    Key::Escape => ed.anchor = None,
                    _ => {}
                }
            }
        }

        // ---- scrolling and the pointer ----
        if ed.reveal && focused {
            ed.reveal = false;
            let top = ed.cursor.line as f32 * lh;
            self.scroll_into_view(key, top - lh, lh * 3.0, r.h);
            let cx = ed.vcol(ed.cursor.line, ed.cursor.col) as f32 * cw;
            if cx < ed.scroll_x {
                ed.scroll_x = (cx - text_w / 3.0).max(0.0);
            } else if cx > ed.scroll_x + text_w - cw * 2.0 {
                ed.scroll_x = cx - text_w + text_w / 3.0;
            }
        }
        if hovered && self.input.scroll_x != 0.0 {
            ed.scroll_x = (ed.scroll_x + self.input.scroll_x).max(0.0);
        }
        // Background first; the scroll bar goes on top at the end.
        self.fill(r, 0.0, t.bg);
        let off = self.scroll_update(key, r, content_h);
        let pos_at = |ed: &TextEdit, p: (f32, f32)| {
            let line = (((p.1 - r.y + off) / lh).floor().max(0.0) as usize).min(ed.lines.len() - 1);
            let v = ((p.0 - text_x + ed.scroll_x) / cw).round().max(0.0) as usize;
            Pos {
                line,
                col: ed.col_at(line, v),
            }
        };
        if let Some(p) = self.input.pointer {
            if self.input.pressed && hovered && p.0 >= r.x {
                let at = pos_at(ed, p);
                if self.input.clicks == 2 {
                    let (a, b) = ed.word_bounds(at);
                    ed.anchor = Some(Pos {
                        line: at.line,
                        col: a,
                    });
                    ed.cursor = Pos {
                        line: at.line,
                        col: b,
                    };
                } else if self.input.clicks >= 3 {
                    ed.anchor = Some(Pos {
                        line: at.line,
                        col: 0,
                    });
                    ed.cursor = ed.clamp(Pos {
                        line: at.line + 1,
                        col: 0,
                    });
                    if ed.cursor.line == at.line {
                        ed.cursor.col = ed.len(at.line);
                    }
                } else {
                    ed.move_to(at, self.input.mods.shift);
                    ed.anchor.get_or_insert(at);
                    ed.dragging = true;
                }
                ed.want_col = None;
                ed.typing = false;
            } else if ed.dragging && self.input.down {
                ed.cursor = pos_at(ed, p);
                ed.reveal = true;
            }
        }
        if !self.input.down {
            ed.dragging = false;
        }
        if hovered || ed.dragging {
            self.mem.cursor = crate::CursorIcon::Text;
        }

        // ---- drawing ----
        let first = (off / lh).floor() as usize;
        let last = (((off + r.h) / lh).ceil() as usize + 1).min(ed.lines.len());
        // Carry block-comment state from the top (cheap enough for the
        // files this is meant for).
        let mut block = false;
        if matches!(ed.lang, Lang::Rust | Lang::C | Lang::JavaScript) {
            for l in &ed.lines[..first.min(ed.lines.len())] {
                spans(l, ed.lang, &mut block);
            }
        }
        let sel = ed.selection();
        let needle = ed.search.to_lowercase();
        self.clip_text(Some(Rect::new(text_x - 2.0, r.y, text_w + 4.0, r.h)));
        for li in first..last {
            let y = r.y + li as f32 * lh - off;
            if style.highlight_line && focused && li == ed.cursor.line && sel.is_none() {
                self.fill(
                    Rect::new(r.x + gutter, y, r.w - gutter, lh),
                    0.0,
                    t.surface.with_alpha(160),
                );
            }
            // Search matches.
            if needle.len() > 1 {
                let hay = ed.lines[li].to_lowercase();
                for (b, _) in hay.match_indices(&needle) {
                    let c0 = hay[..b].chars().count();
                    let v0 = ed.vcol(li, c0) as f32;
                    let v1 = ed.vcol(li, c0 + needle.chars().count()) as f32;
                    let x0 = (text_x + v0 * cw - ed.scroll_x).max(text_x - 2.0);
                    let x1 = (text_x + v1 * cw - ed.scroll_x).min(text_x + text_w);
                    if x1 > x0 {
                        self.fill(
                            Rect::new(x0, y + 2.0, x1 - x0, lh - 4.0),
                            3.0,
                            t.warning.with_alpha(70),
                        );
                    }
                }
            }
            // Selection.
            if let Some((a, b)) = sel
                && li >= a.line
                && li <= b.line
            {
                let c0 = if li == a.line { a.col } else { 0 };
                let c1 = if li == b.line { b.col } else { ed.len(li) };
                let x0 = text_x + ed.vcol(li, c0) as f32 * cw - ed.scroll_x;
                let mut x1 = text_x + ed.vcol(li, c1) as f32 * cw - ed.scroll_x;
                if li != b.line {
                    x1 += cw * 0.6;
                }
                let x0 = x0.max(text_x - 2.0);
                let x1 = x1.min(text_x + text_w);
                if x1 > x0 {
                    self.fill(
                        Rect::new(x0, y, x1 - x0, lh),
                        0.0,
                        t.accent.with_alpha(if focused { 80 } else { 45 }),
                    );
                }
            }
            // Text, span by span.
            self.text.mono = true;
            let mut v = 0usize;
            let ty = y + (lh - (fs * 1.5).round()) / 2.0;
            for (k, s) in spans(&ed.lines[li], ed.lang, &mut block) {
                let shown = expand_tabs(&s, v);
                let n = shown.chars().count();
                let x = text_x + v as f32 * cw - ed.scroll_x;
                if x < text_x + text_w && x + n as f32 * cw > text_x - cw {
                    self.text.draw(
                        self.pix,
                        &shown,
                        x,
                        ty,
                        fs,
                        FontWeight::Regular,
                        tok_color(t, k),
                        None,
                    );
                }
                v += n;
            }
            self.text.mono = false;
        }
        self.clip_text(None);
        // Gutter over everything that scrolled left.
        if style.line_numbers {
            self.fill(Rect::new(r.x, r.y, gutter, r.h), 0.0, t.bg);
            self.text.mono = true;
            for li in first..last {
                let y = r.y + li as f32 * lh - off;
                let n = (li + 1).to_string();
                let nw = n.len() as f32 * cw;
                let color = if li == ed.cursor.line {
                    t.text_dim
                } else {
                    t.text_faint.with_alpha(170)
                };
                self.text.draw(
                    self.pix,
                    &n,
                    r.x + gutter - space::M - nw,
                    y + (lh - (fs * 1.5).round()) / 2.0,
                    fs,
                    FontWeight::Regular,
                    color,
                    None,
                );
            }
            self.text.mono = false;
        }
        // Caret.
        if focused {
            self.mem.animating = true;
            let c = ed.cursor;
            let x = text_x + ed.vcol(c.line, c.col) as f32 * cw - ed.scroll_x;
            let y = r.y + c.line as f32 * lh - off;
            self.put_caret(Rect::new(x, y, 2.0, lh), r);
            let on =
                self.input.has_events() || ((self.mem_seconds() * 1.8) as u32).is_multiple_of(2);
            if on && x >= text_x - 1.0 && x <= text_x + text_w && y > r.y - lh && y < r.bottom() {
                self.fill(
                    Rect::new(x - 0.5, y + 3.0, 2.0, lh - 6.0),
                    radius::S / 6.0,
                    t.accent,
                );
            }
        }
        self.scrollbar(key, r, content_h);
        changed || ed.modified != before
    }

    fn mem_seconds(&mut self) -> f32 {
        self.mem.seconds()
    }
}
