//! Ported from Tinycast (owner's own project): units.go (the conversion part).

use std::collections::HashMap;
use std::sync::OnceLock;

use crate::calc::calc;
use crate::text::{fmt_num, norm};

struct UnitDef {
    group: &'static str,
    factor: f64,
}

fn unit_table() -> &'static HashMap<&'static str, UnitDef> {
    static TABLE: OnceLock<HashMap<&'static str, UnitDef>> = OnceLock::new();
    TABLE.get_or_init(|| {
        const KB: f64 = 1024.0;
        let rows: &[(&'static str, f64, &'static str)] = &[
            ("len", 1e-3, "mm"), ("len", 1e-2, "cm"), ("len", 1.0, "m met"), ("len", 1e3, "km"),
            ("len", 0.0254, "in inch"), ("len", 0.3048, "ft feet"), ("len", 0.9144, "yd"), ("len", 1609.344, "mi mile"),
            ("mass", 1e-6, "mg"), ("mass", 1e-3, "g gram"), ("mass", 1.0, "kg"), ("mass", 1e3, "t tan"),
            ("mass", 0.028349523125, "oz"), ("mass", 0.45359237, "lb lbs"),
            ("data", 1.0, "b byte"), ("data", KB, "kb"), ("data", KB * KB, "mb"), ("data", KB * KB * KB, "gb"), ("data", KB * KB * KB * KB, "tb"),
            ("time", 1e-3, "ms"), ("time", 1.0, "s sec giay"), ("time", 60.0, "min phut"), ("time", 3600.0, "h hr gio"),
            ("time", 86400.0, "day ngay"), ("time", 604800.0, "week tuan"),
            ("vol", 1e-3, "ml"), ("vol", 1.0, "l lit"), ("vol", 3.785411784, "gal"),
            ("speed", 1.0, "m/s"), ("speed", 1.0 / 3.6, "kmh km/h"), ("speed", 0.44704, "mph"), ("speed", 0.514444, "knot"),
            ("area", 1.0, "m2"), ("area", 1e6, "km2"), ("area", 1e4, "ha"), ("area", 0.09290304, "ft2"), ("area", 4046.8564224, "acre"),
        ];
        let mut d = HashMap::new();
        for &(group, factor, names) in rows {
            for n in names.split(' ') {
                d.insert(n, UnitDef { group, factor });
            }
        }
        d
    })
}

const TEMPS: [&str; 5] = ["c", "°c", "f", "°f", "k"];

/// A finished conversion.
#[derive(Clone, Debug, PartialEq)]
pub struct ConvResult {
    /// The converted number.
    pub value: f64,
    /// The target unit as shown.
    pub unit: String,
    /// Money: shown with two decimals.
    pub is_currency: bool,
}

// [a-z°/0-9]: what a unit may be made of (after `norm`).
fn unit_char(c: char) -> bool {
    c.is_ascii_lowercase() || c.is_ascii_digit() || c == '°' || c == '/'
}

// A unit must start with a letter, else "100usd" splits into "1" + "00usd".
fn unit_start(c: char) -> bool {
    c.is_ascii_lowercase() || c == '°'
}

/// Splits off the last whitespace separated word: ("a b  c") -> ("a b", "c").
fn rsplit_word(s: &str) -> Option<(&str, &str)> {
    let s = s.trim_end();
    let (i, ws) = s.char_indices().rev().find(|(_, c)| c.is_whitespace())?;
    Some((s[..i].trim_end(), &s[i + ws.len_utf8()..]))
}

/// "5 km to mi" -> (number text, "km", "mi"). The number may be an expression: "2*5 km to m".
fn split_query(raw: &str) -> Option<(String, String, String)> {
    let n = norm(raw);
    let (rest, to) = rsplit_word(&n)?;
    let (lhs, sep) = rsplit_word(rest)?;
    if !matches!(sep, "to" | "sang" | "in" | "->" | "=") {
        return None;
    }
    let ok_unit = |u: &str| u.chars().next().is_some_and(unit_start) && u.chars().all(unit_char);
    if !ok_unit(to) {
        return None;
    }
    // Longest unit at the end of the left side that is not the whole of it.
    let chars: Vec<(usize, char)> = lhs.trim_start().char_indices().collect();
    let lhs = lhs.trim_start();
    let mut run = chars.len();
    while run > 0 && unit_char(chars[run - 1].1) {
        run -= 1;
    }
    let start = (run.max(1)..chars.len()).find(|i| unit_start(chars[*i].1))?;
    let at = chars[start].0;
    Some((lhs[..at].trim().to_owned(), lhs[at..].to_owned(), to.to_owned()))
}

fn is_code(s: &str) -> bool {
    s.len() == 3 && s.bytes().all(|b| b.is_ascii_lowercase())
}

/// Pure: `rates` (per USD) are passed in. The flag is "looks like a currency conversion but there
/// are no rates yet".
pub fn try_convert(raw: &str, rates: Option<&HashMap<String, f64>>) -> (Option<ConvResult>, bool) {
    let Some((num, from, to)) = split_query(raw) else {
        return (None, false);
    };
    let plain = num.trim_start_matches(['+', '-']).starts_with(|c: char| c.is_ascii_digit() || c == '.');
    let x = match num.parse::<f64>() {
        Ok(v) if plain && v.is_finite() => v,
        _ => match calc(&num) {
            Some(v) => v,
            None => return (None, false),
        },
    };

    let table = unit_table();
    if let (Some(a), Some(b)) = (table.get(from.as_str()), table.get(to.as_str())) {
        if a.group != b.group {
            return (None, false);
        }
        return (Some(ConvResult { value: x * a.factor / b.factor, unit: to, is_currency: false }), false);
    }

    if TEMPS.contains(&from.as_str()) && TEMPS.contains(&to.as_str()) {
        let c = match from.trim_start_matches('°') {
            "c" => x,
            "f" => (x - 32.0) * 5.0 / 9.0,
            _ => x - 273.15,
        };
        let (value, unit) = match to.trim_start_matches('°') {
            "c" => (c, "°C"),
            "f" => (c * 9.0 / 5.0 + 32.0, "°F"),
            _ => (c + 273.15, "K"), // Kelvin has no °
        };
        return (Some(ConvResult { value, unit: unit.into(), is_currency: false }), false);
    }

    // Currency: 3-letter codes (USD, VND, EUR…)
    if !is_code(&from) || !is_code(&to) {
        return (None, false);
    }
    let (f, u) = (from.to_uppercase(), to.to_uppercase());
    let Some(rates) = rates else {
        return (None, true);
    };
    let (Some(rf), Some(rt)) = (rates.get(&f), rates.get(&u)) else {
        return (None, false);
    };
    (Some(ConvResult { value: x / rf * rt, unit: u, is_currency: true }), false)
}

/// "2,500,000 VND", "3.106856 mi".
pub fn format_conv(r: &ConvResult) -> String {
    let abs = r.value.abs();
    let s = if r.is_currency && abs >= 1000.0 {
        fmt_num(r.value, 0, 0, true)
    } else if r.is_currency {
        fmt_num(r.value, 2, 2, true)
    } else if abs >= 1000.0 {
        fmt_num(r.value, 0, 2, true)
    } else {
        fmt_num(r.value, 0, 6, true)
    };
    format!("{s} {}", r.unit)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rt() -> HashMap<String, f64> {
        [("USD", 1.0), ("VND", 25000.0), ("EUR", 0.9)].iter().map(|(k, v)| ((*k).to_owned(), *v)).collect()
    }

    fn near(q: &str, v: f64, unit: &str) {
        let (r, _) = try_convert(q, Some(&rt()));
        let r = r.unwrap_or_else(|| panic!("{q}: no result"));
        assert!((r.value - v).abs() <= 1e-6 * v.abs().max(1.0), "{q}: {r:?}");
        assert_eq!(r.unit, unit, "{q}");
    }

    #[test]
    fn units() {
        near("5 km to mi", 3.10685596118667, "mi");
        near("2*5 km sang m", 10000.0, "m");
        near("37 c to f", 98.6, "°F");
        near("0 °f in k", 255.372222222222, "K");
        near("1 gb to mb", 1024.0, "mb");
        near("100 usd to vnd", 2_500_000.0, "VND");
        near("100usd sang vnđ", 2_500_000.0, "VND");
        near("90 eur -> usd", 100.0, "USD");
        near("1.5 kg to lb", 3.30693393277, "lb");
        near("5 in to cm", 12.7, "cm");
        near("10 km/h to m/s", 2.7777777777, "m/s");
    }

    #[test]
    fn no_false_positives() {
        for q in ["5 km to kg", "5 xyz to abc", "chrome to km", "km to m", "to", "5 km"] {
            assert!(try_convert(q, Some(&rt())).0.is_none(), "{q}");
        }
    }

    #[test]
    fn needs_rates_and_format() {
        assert!(try_convert("100 usd to vnd", None).1);
        let a = try_convert("100 usd to vnd", Some(&rt())).0.unwrap();
        let b = try_convert("5 km to mi", Some(&rt())).0.unwrap();
        assert_eq!(format_conv(&a), "2,500,000 VND");
        assert_eq!(format_conv(&b), "3.106856 mi");
        let c = try_convert("1 usd to eur", Some(&rt())).0.unwrap();
        assert_eq!(format_conv(&c), "0.90 EUR");
    }
}
