//! A small expression evaluator: + − × ÷ ^ %, parentheses, functions,
//! constants, and the previous answer (`ans`).

use std::f64::consts::{E, PI};

#[derive(Debug, Clone, PartialEq)]
enum Tok {
    Num(f64),
    Ident(String),
    Op(char),
    LParen,
    RParen,
}

fn lex(s: &str) -> Result<Vec<Tok>, String> {
    let mut out = Vec::new();
    let cs: Vec<char> = s.chars().collect();
    let mut i = 0;
    while i < cs.len() {
        let c = cs[i];
        match c {
            ' ' | '_' | ',' => i += 1,
            '0'..='9' | '.' => {
                let st = i;
                while i < cs.len() && (cs[i].is_ascii_digit() || cs[i] == '.' || cs[i] == '_') {
                    i += 1;
                }
                // Exponent: 1e5, 2.5E-3
                if i < cs.len()
                    && (cs[i] == 'e' || cs[i] == 'E')
                    && i + 1 < cs.len()
                    && (cs[i + 1].is_ascii_digit()
                        || ((cs[i + 1] == '-' || cs[i + 1] == '+')
                            && i + 2 < cs.len()
                            && cs[i + 2].is_ascii_digit()))
                {
                    i += 2;
                    while i < cs.len() && cs[i].is_ascii_digit() {
                        i += 1;
                    }
                }
                let t: String = cs[st..i].iter().filter(|c| **c != '_').collect();
                out.push(Tok::Num(
                    t.parse().map_err(|_| format!("“{t}” isn't a number"))?,
                ));
            }
            'a'..='z' | 'A'..='Z' | 'π' => {
                let st = i;
                while i < cs.len() && (cs[i].is_alphanumeric() || cs[i] == 'π') {
                    i += 1;
                }
                out.push(Tok::Ident(
                    cs[st..i].iter().collect::<String>().to_lowercase(),
                ));
            }
            '√' => {
                out.push(Tok::Ident("sqrt".into()));
                i += 1;
            }
            '+' | '-' | '−' | '*' | '×' | '/' | '÷' | '^' | '%' | '!' => {
                out.push(Tok::Op(match c {
                    '−' => '-',
                    '×' => '*',
                    '÷' => '/',
                    o => o,
                }));
                i += 1;
            }
            '(' => {
                out.push(Tok::LParen);
                i += 1;
            }
            ')' => {
                out.push(Tok::RParen);
                i += 1;
            }
            _ => return Err(format!("“{c}” isn't something I can calculate with")),
        }
    }
    Ok(out)
}

struct P<'a> {
    t: &'a [Tok],
    i: usize,
    ans: f64,
    degrees: bool,
}

impl P<'_> {
    fn peek(&self) -> Option<&Tok> {
        self.t.get(self.i)
    }
    fn next(&mut self) -> Option<Tok> {
        let t = self.t.get(self.i).cloned();
        self.i += 1;
        t
    }
    fn expr(&mut self) -> Result<f64, String> {
        let mut v = self.term()?;
        while let Some(Tok::Op(o @ ('+' | '-'))) = self.peek().cloned() {
            self.i += 1;
            let r = self.term()?;
            // 50 + 10% = 55
            let r = if self.prev_was_percent() { v * r } else { r };
            v = if o == '+' { v + r } else { v - r };
        }
        Ok(v)
    }
    fn prev_was_percent(&self) -> bool {
        self.i > 0 && self.t.get(self.i - 1) == Some(&Tok::Op('%'))
    }
    fn term(&mut self) -> Result<f64, String> {
        let mut v = self.unary()?;
        loop {
            match self.peek().cloned() {
                Some(Tok::Op(o @ ('*' | '/'))) => {
                    self.i += 1;
                    let r = self.unary()?;
                    if o == '/' && r == 0.0 {
                        return Err("Can't divide by zero".into());
                    }
                    v = if o == '*' { v * r } else { v / r };
                }
                // Implicit multiplication: 2π, 3(4+1), 2 sqrt 9
                Some(Tok::LParen | Tok::Ident(_) | Tok::Num(_)) => {
                    let r = self.unary()?;
                    v *= r;
                }
                _ => return Ok(v),
            }
        }
    }
    fn unary(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(Tok::Op('-')) => {
                self.i += 1;
                Ok(-self.unary()?)
            }
            Some(Tok::Op('+')) => {
                self.i += 1;
                self.unary()
            }
            _ => self.power(),
        }
    }
    fn power(&mut self) -> Result<f64, String> {
        let b = self.postfix()?;
        if let Some(Tok::Op('^')) = self.peek() {
            self.i += 1;
            let e = self.unary()?;
            return Ok(b.powf(e));
        }
        Ok(b)
    }
    fn postfix(&mut self) -> Result<f64, String> {
        let mut v = self.atom()?;
        loop {
            match self.peek() {
                Some(Tok::Op('%')) => {
                    self.i += 1;
                    v /= 100.0;
                }
                Some(Tok::Op('!')) => {
                    self.i += 1;
                    if v < 0.0 || v.fract() != 0.0 || v > 170.0 {
                        return Err("Factorial needs a whole number from 0 to 170".into());
                    }
                    v = (1..=v as u64).map(|x| x as f64).product();
                }
                _ => return Ok(v),
            }
        }
    }
    fn atom(&mut self) -> Result<f64, String> {
        match self.next() {
            Some(Tok::Num(n)) => Ok(n),
            Some(Tok::LParen) => {
                let v = self.expr()?;
                match self.next() {
                    Some(Tok::RParen) | None => Ok(v),
                    _ => Err("A bracket is missing".into()),
                }
            }
            Some(Tok::Ident(name)) => {
                match name.as_str() {
                    "pi" | "π" => return Ok(PI),
                    "e" => return Ok(E),
                    "tau" => return Ok(2.0 * PI),
                    "ans" => return Ok(self.ans),
                    _ => {}
                }
                let arg = self.postfix_arg()?;
                let ang = |x: f64| if self.degrees { x.to_radians() } else { x };
                let inv = |x: f64| if self.degrees { x.to_degrees() } else { x };
                let v = match name.as_str() {
                    "sqrt" => {
                        if arg < 0.0 {
                            return Err("No square root of a negative number".into());
                        }
                        arg.sqrt()
                    }
                    "cbrt" => arg.cbrt(),
                    "sin" => ang(arg).sin(),
                    "cos" => ang(arg).cos(),
                    "tan" => ang(arg).tan(),
                    "asin" => inv(arg.asin()),
                    "acos" => inv(arg.acos()),
                    "atan" => inv(arg.atan()),
                    "ln" => {
                        if arg <= 0.0 {
                            return Err("Logarithms need a positive number".into());
                        }
                        arg.ln()
                    }
                    "log" => {
                        if arg <= 0.0 {
                            return Err("Logarithms need a positive number".into());
                        }
                        arg.log10()
                    }
                    "abs" => arg.abs(),
                    "exp" => arg.exp(),
                    "round" => arg.round(),
                    "floor" => arg.floor(),
                    "ceil" => arg.ceil(),
                    _ => return Err(format!("I don't know “{name}”")),
                };
                Ok(v)
            }
            Some(Tok::Op(o)) => Err(format!("“{o}” needs a number before it")),
            Some(Tok::RParen) => Err("There's a closing bracket too many".into()),
            None => Err("Unfinished".into()),
        }
    }
    /// A function's argument: `sin 30`, `sin(30)`, `√2`.
    fn postfix_arg(&mut self) -> Result<f64, String> {
        match self.peek() {
            Some(Tok::LParen) => self.postfix(),
            _ => self.power(),
        }
    }
}

pub fn eval(s: &str, ans: f64, degrees: bool) -> Result<f64, String> {
    let t = lex(s)?;
    if t.is_empty() {
        return Err(String::new());
    }
    let mut p = P {
        t: &t,
        i: 0,
        ans,
        degrees,
    };
    let v = p.expr()?;
    if p.i < t.len() {
        return Err(match &t[p.i] {
            Tok::RParen => "There's a closing bracket too many".into(),
            _ => "That doesn't add up".into(),
        });
    }
    if v.is_nan() {
        return Err("Not a number".into());
    }
    if v.is_infinite() {
        return Err("Too big".into());
    }
    Ok(v)
}

/// "1 234 567.89" style, up to 12 significant digits, scientific when huge or tiny.
pub fn format(v: f64) -> String {
    if v == 0.0 {
        return "0".into();
    }
    let a = v.abs();
    if !(1e-9..1e15).contains(&a) {
        let s = format!("{v:.9e}");
        let (m, e) = s.split_once('e').unwrap_or((&s, "0"));
        let m = m.trim_end_matches('0').trim_end_matches('.');
        return format!("{m}×10^{e}");
    }
    let digits = 12i32 - (a.log10().floor() as i32 + 1);
    let s = format!("{:.*}", digits.clamp(0, 12) as usize, v);
    let s = if s.contains('.') {
        s.trim_end_matches('0').trim_end_matches('.').to_string()
    } else {
        s
    };
    let (neg, s) = s
        .strip_prefix('-')
        .map(|r| (true, r))
        .unwrap_or((false, &s));
    let (int, frac) = s
        .split_once('.')
        .map(|(i, f)| (i, Some(f)))
        .unwrap_or((s, None));
    let mut grouped = String::new();
    for (i, c) in int.chars().enumerate() {
        if i > 0 && (int.len() - i).is_multiple_of(3) {
            grouped.push(' ');
        }
        grouped.push(c);
    }
    format!(
        "{}{}{}",
        if neg { "−" } else { "" },
        grouped,
        frac.map(|f| format!(".{f}")).unwrap_or_default()
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    fn e(s: &str) -> f64 {
        eval(s, 0.0, true).unwrap()
    }
    #[test]
    fn basics() {
        assert_eq!(e("1+2*3"), 7.0);
        assert_eq!(e("(1+2)*3"), 9.0);
        assert_eq!(e("2^3^2"), 512.0);
        assert_eq!(e("-2^2"), -4.0);
        assert_eq!(e("10÷4"), 2.5);
        assert_eq!(e("50+10%"), 55.0);
        assert_eq!(e("20%"), 0.2);
        assert_eq!(e("5!"), 120.0);
        assert_eq!(e("2(3+4)"), 14.0);
        assert!((e("sin 30") - 0.5).abs() < 1e-12);
        assert!((e("√2") - 2f64.sqrt()).abs() < 1e-12);
        assert!((e("2π") - 2.0 * PI).abs() < 1e-12);
        assert_eq!(e("1e3"), 1000.0);
        assert!(eval("1/0", 0.0, true).is_err());
        assert!(eval("2+", 0.0, true).is_err());
    }
    #[test]
    fn formatting() {
        assert_eq!(format(1234567.0), "1 234 567");
        assert_eq!(format(0.1 + 0.2), "0.3");
        assert_eq!(format(-2.5), "−2.5");
        assert_eq!(format(1.0 / 3.0), "0.333333333333");
    }
}
