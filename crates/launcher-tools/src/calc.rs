//! Ported from Tinycast (owner's own project): the calculator of search.go and the calculator
//! and unit rows of palette.go `search`.

use std::sync::Arc;

use crate::item::{Action, Item, Provider};
use crate::rates::Rates;
use crate::text::fmt_num;
use crate::units::{format_conv, try_convert};

/// Evaluates `raw` when it is an arithmetic expression (`+ - * / ^ ( )`, `×`, `÷`).
pub fn calc(raw: &str) -> Option<f64> {
    let s: String = raw
        .chars()
        .filter(|c| *c != ' ')
        .map(|c| match c {
            '×' => '*',
            '÷' => '/',
            c => c,
        })
        .collect();
    if !s.contains(|c: char| c.is_ascii_digit()) || !s.contains(['+', '-', '*', '/', '^']) {
        return None;
    }
    let mut p = Parser { s: s.chars().collect(), i: 0 };
    let v = p.expr()?;
    (p.i == p.s.len() && v.is_finite()).then_some(v)
}

struct Parser {
    s: Vec<char>,
    i: usize,
}

impl Parser {
    fn c(&self) -> Option<char> {
        self.s.get(self.i).copied()
    }

    fn expr(&mut self) -> Option<f64> {
        let mut v = self.term()?;
        while let Some(op @ ('+' | '-')) = self.c() {
            self.i += 1;
            let r = self.term()?;
            if op == '+' {
                v += r;
            } else {
                v -= r;
            }
        }
        Some(v)
    }

    fn term(&mut self) -> Option<f64> {
        let mut v = self.unary()?;
        while let Some(op @ ('*' | '/')) = self.c() {
            self.i += 1;
            let r = self.unary()?;
            if op == '*' {
                v *= r;
            } else {
                v /= r;
            }
        }
        Some(v)
    }

    fn unary(&mut self) -> Option<f64> {
        match self.c() {
            Some('-') => {
                self.i += 1;
                Some(-self.unary()?)
            }
            Some('+') => {
                self.i += 1;
                self.unary()
            }
            _ => self.pow(),
        }
    }

    // Right associative, and binds tighter than unary minus: -2^2 = -4, 2^3^2 = 512.
    fn pow(&mut self) -> Option<f64> {
        let b = self.atom()?;
        if self.c() != Some('^') {
            return Some(b);
        }
        self.i += 1;
        Some(b.powf(self.unary()?))
    }

    fn atom(&mut self) -> Option<f64> {
        if self.c() == Some('(') {
            self.i += 1;
            let v = self.expr()?;
            if self.c() != Some(')') {
                return None;
            }
            self.i += 1;
            return Some(v);
        }
        let st = self.i;
        while matches!(self.c(), Some(c) if c.is_ascii_digit() || c == '.') {
            self.i += 1;
        }
        self.s[st..self.i].iter().collect::<String>().parse().ok()
    }
}

/// Calculator and converter rows: "= 588", "= 98.6 °F", "= 2,500,000 VND".
pub struct CalcProvider {
    rates: Arc<Rates>,
}

impl CalcProvider {
    /// `rates` is the (shared) currency table; it is only touched by money conversions.
    pub fn new(rates: Arc<Rates>) -> Self {
        Self { rates }
    }
}

const GROUP: &str = "Calculator";
const TOP: i32 = 10_000;

fn answer(title: &str, kind: &str, copy: String) -> Item {
    let mut it = Item::new(title, kind, Action::Copy(copy), "");
    it.tracked = false;
    it.group = GROUP.into();
    it.action_label = "Copy result".into();
    it.score = TOP;
    it
}

impl Provider for CalcProvider {
    fn id(&self) -> &'static str {
        "calc"
    }

    fn search(&self, raw: &str) -> Vec<Item> {
        let q = raw.trim();
        if q.is_empty() {
            return Vec::new();
        }
        let mut res = Vec::new();

        let (mut cur, mut updated_at, mut failed) = self.rates.snapshot();
        let (mut conv, mut needs) = try_convert(raw, cur.as_deref());
        if needs || conv.as_ref().is_some_and(|c| c.is_currency) {
            self.rates.ensure_fresh(); // loads the cache / fetches the first time / refreshes after 12h
        }
        if needs {
            (cur, updated_at, failed) = self.rates.snapshot(); // maybe just loaded from the cache
            if cur.is_some() {
                (conv, needs) = try_convert(raw, cur.as_deref());
            }
        }
        if let Some(c) = &conv {
            let kind = if c.is_currency {
                format!("Rates as of {}", crate::rates::day_month(updated_at))
            } else {
                "Unit conversion".into()
            };
            res.push(answer(
                &format!("= {}", format_conv(c)),
                &kind,
                fmt_num(c.value, 0, 10, false),
            ));
        } else if needs {
            let t = if failed {
                "Couldn't load exchange rates (check your connection)"
            } else {
                "Loading exchange rates…"
            };
            let mut it = Item::new(t, "", Action::None, "");
            it.fill = Some(raw.to_owned());
            it.tracked = false;
            it.group = GROUP.into();
            it.score = TOP;
            res.push(it);
        }

        if let Some(v) = calc(raw) {
            let mut it = answer(
                &format!("= {}", fmt_num(v, 0, 10, true)),
                "Calculation",
                fmt_num(v, 0, 10, false),
            );
            it.score = TOP - 1;
            res.push(it);
        }
        res
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn calc_expressions() {
        for (s, want) in [("1+2*3", 7.0), ("(1+2)*3", 9.0), ("-2^2", -4.0), ("2^3^2", 512.0), ("10/4", 2.5)] {
            let v = calc(s);
            assert!(v.is_some_and(|v| (v - want).abs() < 1e-9), "{s} = {v:?}");
        }
        for s in ["chrome", "1+", "42", "1/0", "(1+2"] {
            assert!(calc(s).is_none(), "{s}");
        }
        assert_eq!(calc("6 × 7"), Some(42.0));
        assert_eq!(calc("84 ÷ 2"), Some(42.0));
    }

    #[test]
    fn palette_calculator_row() {
        let p = CalcProvider::new(Arc::new(Rates::offline()));
        let rows = p.search("12*(3+4)^2");
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].title, "= 588");
        assert_eq!(rows[0].group, "Calculator");
        assert_eq!(rows[0].action_label, "Copy result");
        assert_eq!(rows[0].run, Action::Copy("588".into()));
        assert!(p.search("chrome").is_empty());
    }

    #[test]
    fn unit_row_and_loading_row() {
        let rates = Arc::new(Rates::offline());
        rates.load_json(r#"{"result":"success","rates":{"USD":1,"VND":25000},"time_last_update_unix":1767225600}"#);
        let p = CalcProvider::new(rates);
        let r = p.search("5 km to mi");
        assert_eq!(r[0].title, "= 3.106856 mi");
        assert_eq!(r[0].kind, "Unit conversion");
        let r = p.search("100 usd sang vnd");
        assert_eq!(r[0].title, "= 2,500,000 VND");
        assert_eq!(r[0].kind, "Rates as of 01/01");

        let p = CalcProvider::new(Arc::new(Rates::offline()));
        let r = p.search("100 usd to vnd");
        assert_eq!(r[0].title, "Loading exchange rates…");
        assert_eq!(r[0].fill.as_deref(), Some("100 usd to vnd"));
    }
}
