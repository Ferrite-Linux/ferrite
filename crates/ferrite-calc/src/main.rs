//! Calculator: type or tap an expression; the answer updates as you go.

mod eval;

use ferrite_ui::theme::text;
use ferrite_ui::{
    App, Clip, Color, FontWeight, Glyph, Key, Rect, Ui, WindowOptions, radius, space,
};

struct Calc {
    expr: String,
    /// Finished calculations, newest last.
    history: Vec<(String, String)>,
    ans: f64,
    degrees: bool,
    scientific: bool,
    /// The last thing shown is a finished result: typing a digit starts over.
    fresh: bool,
}

#[derive(Clone, Copy, PartialEq)]
enum K {
    Digit,
    Op,
    Fn,
    Eq,
    Clear,
}

const BASIC: [[(&str, &str, K); 4]; 5] = [
    [
        ("C", "", K::Clear),
        ("( )", "()", K::Fn),
        ("%", "%", K::Op),
        ("÷", "÷", K::Op),
    ],
    [
        ("7", "7", K::Digit),
        ("8", "8", K::Digit),
        ("9", "9", K::Digit),
        ("×", "×", K::Op),
    ],
    [
        ("4", "4", K::Digit),
        ("5", "5", K::Digit),
        ("6", "6", K::Digit),
        ("−", "−", K::Op),
    ],
    [
        ("1", "1", K::Digit),
        ("2", "2", K::Digit),
        ("3", "3", K::Digit),
        ("+", "+", K::Op),
    ],
    [
        ("0", "0", K::Digit),
        (".", ".", K::Digit),
        ("⌫", "", K::Fn),
        ("=", "", K::Eq),
    ],
];

const SCI: [[(&str, &str); 3]; 5] = [
    [("sin", "sin("), ("cos", "cos("), ("tan", "tan(")],
    [("ln", "ln("), ("log", "log("), ("√", "√(")],
    [("x²", "^2"), ("xʸ", "^"), ("x!", "!")],
    [("π", "π"), ("e", "e"), ("ans", "ans")],
    [("(", "("), (")", ")"), ("1/x", "1/(")],
];

impl Calc {
    fn new() -> Self {
        Self {
            expr: String::new(),
            history: Vec::new(),
            ans: 0.0,
            degrees: true,
            scientific: false,
            fresh: false,
        }
    }

    fn preview(&self) -> Result<f64, String> {
        eval::eval(&self.expr, self.ans, self.degrees)
    }

    fn push(&mut self, s: &str, kind: K) {
        if self.fresh {
            // After a result: an operator continues from it, anything else starts over.
            if kind == K::Op || s.starts_with('^') || s == "!" {
                self.expr = "ans".into();
            } else {
                self.expr.clear();
            }
            self.fresh = false;
        }
        self.expr.push_str(s);
    }

    fn equals(&mut self) {
        if let Ok(v) = self.preview() {
            let shown = eval::format(v);
            self.history.push((self.expr.clone(), shown));
            if self.history.len() > 100 {
                self.history.remove(0);
            }
            self.ans = v;
            self.expr = shown_to_input(&eval::format(v));
            self.fresh = true;
        }
    }

    fn backspace(&mut self) {
        self.fresh = false;
        // Remove whole function names: "sin(" goes in one go.
        for f in ["sin(", "cos(", "tan(", "ln(", "log(", "√(", "ans", "1/("] {
            if self.expr.ends_with(f) {
                self.expr.truncate(self.expr.len() - f.len());
                return;
            }
        }
        self.expr.pop();
    }

    /// "( )": open a bracket, or close one if that makes sense.
    fn bracket(&mut self) {
        let open = self.expr.matches('(').count();
        let close = self.expr.matches(')').count();
        let last = self.expr.chars().last();
        let close_it = open > close
            && last.is_some_and(|c| {
                c.is_ascii_digit() || c == ')' || c == 'π' || c == '%' || c == '!'
            });
        self.push(if close_it { ")" } else { "(" }, K::Fn);
    }
}

/// A formatted result back into something the parser reads.
fn shown_to_input(s: &str) -> String {
    s.replace(' ', "").replace('−', "-").replace("×10^", "e")
}

impl App for Calc {
    fn frame(&mut self, ui: &mut Ui) {
        let t = ui.theme.clone();
        let (w, h) = (ui.width(), ui.area.h);

        // ---- keyboard ----
        for ch in ui.input.text.chars() {
            match ch {
                '0'..='9' | '.' => self.push(&ch.to_string(), K::Digit),
                '+' | '-' | '*' | '/' | '^' | '%' => {
                    let s = match ch {
                        '*' => "×".to_string(),
                        '/' => "÷".to_string(),
                        '-' => "−".to_string(),
                        c => c.to_string(),
                    };
                    self.push(&s, K::Op);
                }
                '(' | ')' | '!' => self.push(&ch.to_string(), K::Fn),
                'a'..='z' => self.push(&ch.to_string(), K::Fn),
                '=' => self.equals(),
                _ => {}
            }
        }
        if ui.input.key(Key::Enter) {
            self.equals();
        }
        if ui.input.key(Key::Backspace) {
            self.backspace();
        }
        if ui.input.key(Key::Escape) || ui.input.key(Key::Delete) {
            self.expr.clear();
            self.fresh = false;
        }
        if ui.input.ctrl('c') {
            let v = self.preview().map(eval::format).unwrap_or_default();
            ui.mem.clipboard_out = Some(Clip::Text(v.replace(' ', "")));
        }
        if let Some(text) = ui.input.paste.clone().and_then(|p| p.text) {
            self.push(text.trim(), K::Fn);
        }

        // ---- layout ----
        let pad = space::L;
        let side = if self.scientific {
            (w * 0.36).min(300.0)
        } else {
            0.0
        };
        let display_h = (h * 0.30).clamp(130.0, 220.0);
        let disp = Rect::new(pad, pad, w - 2.0 * pad, display_h);

        // Mode switches over the display.
        let mw = 120.0;
        let modes = Rect::new(disp.x, disp.y, mw * 2.0, 28.0);
        ui.fill(modes, 14.0, t.surface);
        for (i, label) in ["Basic", "Scientific"].iter().enumerate() {
            let r = Rect::new(modes.x + i as f32 * mw + 2.0, modes.y + 2.0, mw - 4.0, 24.0);
            let on = self.scientific == (i == 1);
            let (_, c) = ui.interact_at(&format!("mode{i}"), r);
            if on {
                ui.fill(r, 12.0, t.surface_active);
            }
            ui.text_center(
                label,
                r,
                text::SMALL,
                FontWeight::Medium,
                if on { t.text } else { t.text_dim },
            );
            if c {
                self.scientific = i == 1;
            }
        }
        if self.scientific {
            let r = Rect::new(disp.right() - 64.0, disp.y, 64.0, 28.0);
            let (hov, c) = ui.interact_at("angle", r);
            ui.fill(r, 14.0, if hov { t.surface_hover } else { t.surface });
            ui.text_center(
                if self.degrees { "DEG" } else { "RAD" },
                r,
                text::SMALL,
                FontWeight::Semibold,
                t.accent,
            );
            if c {
                self.degrees = !self.degrees;
            }
        }

        // History, then the expression, then the live result.
        let result = self.preview();
        let big = if self.fresh { 44.0 } else { 36.0 };
        let small = 20.0;
        let mut y = disp.bottom() - big - 8.0;
        let res_text = match (&result, self.fresh) {
            (Ok(v), false) if !self.expr.is_empty() => format!("= {}", eval::format(*v)),
            _ => String::new(),
        };
        // Bottom line: the expression (or the answer when fresh).
        let shown_expr = if self.fresh {
            self.history.last().map(|h| h.1.clone()).unwrap_or_default()
        } else if self.expr.is_empty() {
            "0".into()
        } else {
            self.expr.clone()
        };
        let fit = |ui: &mut Ui, s: &str, mut size: f32| {
            while size > 14.0 && ui.measure(s, size, FontWeight::Regular).0 > disp.w {
                size -= 2.0;
            }
            size
        };
        if !res_text.is_empty() {
            let fs = fit(ui, &res_text, small + 4.0);
            let (rw, _) = ui.measure(&res_text, fs, FontWeight::Regular);
            ui.draw_text(
                &res_text,
                disp.right() - rw,
                y + 6.0,
                fs,
                FontWeight::Regular,
                t.text_dim,
            );
            y -= big - 4.0;
        }
        let fs = fit(ui, &shown_expr, big);
        let (ew, _) = ui.measure(&shown_expr, fs, FontWeight::Regular);
        let ey = if res_text.is_empty() { y } else { y - 4.0 };
        ui.draw_text(
            &shown_expr,
            disp.right() - ew,
            ey,
            fs,
            FontWeight::Regular,
            t.text,
        );
        if self.fresh
            && let Some((e, _)) = self.history.last()
        {
            let s = format!("{e} =");
            let (sw, _) = ui.measure(&s, small - 4.0, FontWeight::Regular);
            ui.draw_text(
                &s,
                disp.right() - sw,
                ey - 26.0,
                small - 4.0,
                FontWeight::Regular,
                t.text_dim,
            );
        }
        // Older history fades upward.
        let mut hy = ey - if self.fresh { 58.0 } else { 34.0 };
        let skip = usize::from(self.fresh);
        let older: Vec<(String, String)> = self.history.iter().rev().skip(skip).cloned().collect();
        for (i, (e, r)) in older.iter().enumerate() {
            if hy < disp.y + 34.0 {
                break;
            }
            let s = format!("{e} = {r}");
            let (sw, _) = ui.measure(&s, text::SMALL, FontWeight::Regular);
            let rr = Rect::new(disp.right() - sw - 8.0, hy - 2.0, sw + 8.0, 22.0);
            let (hov, c) = ui.interact_at(&format!("hist{i}"), rr);
            if hov {
                ui.fill(rr, radius::S, t.surface_hover);
            }
            ui.draw_text(
                &s,
                disp.right() - sw - 4.0,
                hy,
                text::SMALL,
                FontWeight::Regular,
                t.text_faint,
            );
            if c {
                self.push(&shown_to_input(r), K::Digit);
            }
            hy -= 24.0;
        }
        if let Err(e) = &result
            && !e.is_empty()
            && !self.expr.is_empty()
            && !self.fresh
        {
            // Only once the expression looks finished.
            let last = self.expr.chars().last().unwrap_or(' ');
            if last.is_ascii_digit() || last == ')' {
                let (ew, _) = ui.measure(e, text::SMALL, FontWeight::Regular);
                ui.draw_text(
                    e,
                    disp.right() - ew,
                    disp.bottom() - 2.0,
                    text::SMALL,
                    FontWeight::Regular,
                    t.danger,
                );
            }
        }

        // ---- keys ----
        let gap = 6.0;
        let keys = Rect::new(
            pad,
            disp.bottom() + pad,
            w - 2.0 * pad,
            h - disp.bottom() - 2.0 * pad,
        );
        let kw = (keys.w - side - if side > 0.0 { gap * 2.0 } else { 0.0 } - 3.0 * gap) / 4.0;
        let kh = (keys.h - 4.0 * gap) / 5.0;
        if self.scientific {
            let sw = (side - 2.0 * gap) / 3.0;
            for (ri, row) in SCI.iter().enumerate() {
                for (ci, (label, ins)) in row.iter().enumerate() {
                    let r = Rect::new(
                        keys.x + ci as f32 * (sw + gap),
                        keys.y + ri as f32 * (kh + gap),
                        sw,
                        kh,
                    );
                    if key(ui, &format!("s{ri}{ci}"), label, r, t.surface, t.text_dim) {
                        let kind = if ins.starts_with('^') || *ins == "!" {
                            K::Op
                        } else {
                            K::Fn
                        };
                        self.push(ins, kind);
                    }
                }
            }
        }
        let bx = keys.x + if side > 0.0 { side + 2.0 * gap } else { 0.0 };
        for (ri, row) in BASIC.iter().enumerate() {
            for (ci, (label, ins, kind)) in row.iter().enumerate() {
                let r = Rect::new(
                    bx + ci as f32 * (kw + gap),
                    keys.y + ri as f32 * (kh + gap),
                    kw,
                    kh,
                );
                let (bg, fg) = match kind {
                    K::Digit => (t.surface_active, t.text),
                    K::Op | K::Fn => (t.surface, t.accent),
                    K::Clear => (t.surface, t.danger),
                    K::Eq => (t.accent, t.on_accent),
                };
                let label = if *kind == K::Clear && !self.expr.is_empty() && !self.fresh {
                    "C"
                } else if *kind == K::Clear {
                    "AC"
                } else {
                    label
                };
                if key(ui, &format!("b{ri}{ci}"), label, r, bg, fg) {
                    match kind {
                        K::Clear => {
                            if self.expr.is_empty() || self.fresh {
                                self.history.clear();
                            }
                            self.expr.clear();
                            self.fresh = false;
                        }
                        K::Eq => self.equals(),
                        _ if label == "⌫" => self.backspace(),
                        _ if *ins == "()" => self.bracket(),
                        _ => self.push(ins, *kind),
                    }
                }
            }
        }
        let _ = Glyph::Calculator;
    }
}

/// One calculator key.
fn key(ui: &mut Ui, id: &str, label: &str, r: Rect, bg: Color, fg: Color) -> bool {
    let (hov, clicked) = ui.interact_at(id, r);
    let pressed = hov && ui.input.down;
    let bg = if pressed {
        bg.mix(Color::hex(0x000000), 0.12)
    } else if hov {
        bg.mix(Color::hex(0xffffff), 0.06)
    } else {
        bg
    };
    ui.fill(r, radius::L, bg);
    let size = if label.chars().count() <= 2 {
        22.0
    } else {
        16.0
    };
    ui.text_center(label, r, size, FontWeight::Regular, fg);
    clicked
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if let Some(i) = args.iter().position(|a| a == "--screenshot") {
        let dir = std::path::PathBuf::from(args.get(i + 1).cloned().unwrap_or_else(|| ".".into()));
        let _ = std::fs::create_dir_all(&dir);
        let mut app = Calc::new();
        app.expr = "1280×800".into();
        app.equals();
        app.expr = "(1+√5)÷2".into();
        app.equals();
        app.expr = "ans×12+7%".into();
        app.fresh = false;
        let _ = ferrite_ui::render_png(&mut app, 380, 600, &dir.join("calculator.png"));
        app.scientific = true;
        let _ = ferrite_ui::render_png(&mut app, 680, 600, &dir.join("calculator-scientific.png"));
        return;
    }
    let options = WindowOptions {
        title: "Calculator".into(),
        app_id: "org.ferrite.Calculator".into(),
        size: (380, 600),
        fullscreen: false,
    };
    if let Err(e) = ferrite_ui::run(Box::new(Calc::new()), options) {
        eprintln!("ferrite-calc: {e}");
        std::process::exit(1);
    }
}
