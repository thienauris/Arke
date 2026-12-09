//! File names from a pattern: FlameSharp's `strftime`, `parsedPattern` and `properPath`
//! (Flameshot's FileNameHandler), with the `Stamp` a local time is read into.

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

/// The default file name pattern.
pub(crate) const DEFAULT_PATTERN: &str = "%F_%H-%M";

const DAYS: [&str; 7] = [
    "Sunday",
    "Monday",
    "Tuesday",
    "Wednesday",
    "Thursday",
    "Friday",
    "Saturday",
];
const MONTHS: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// A calendar time. `weekday` is 0 for Sunday.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Stamp {
    pub(crate) year: i32,
    pub(crate) month: u32,
    pub(crate) day: u32,
    pub(crate) hour: u32,
    pub(crate) minute: u32,
    pub(crate) second: u32,
    pub(crate) weekday: u32,
}

impl Stamp {
    /// The local time now.
    #[cfg(windows)]
    pub(crate) fn now() -> Self {
        use windows::Win32::System::SystemInformation::GetLocalTime;
        // SAFETY: GetLocalTime has no preconditions and returns the value.
        let t = unsafe { GetLocalTime() };
        Self {
            year: i32::from(t.wYear),
            month: u32::from(t.wMonth),
            day: u32::from(t.wDay),
            hour: u32::from(t.wHour),
            minute: u32::from(t.wMinute),
            second: u32::from(t.wSecond),
            weekday: u32::from(t.wDayOfWeek),
        }
    }

    /// The local time now (this tool only runs on Windows; a fixed stamp elsewhere).
    #[cfg(not(windows))]
    pub(crate) fn now() -> Self {
        Self {
            year: 2000,
            month: 1,
            day: 1,
            hour: 0,
            minute: 0,
            second: 0,
            weekday: 6,
        }
    }

    fn year_day(&self) -> u32 {
        const CUM: [u32; 12] = [0, 31, 59, 90, 120, 151, 181, 212, 243, 273, 304, 334];
        let leap = u32::from(is_leap(self.year) && self.month > 2);
        CUM[(self.month.clamp(1, 12) - 1) as usize] + self.day + leap
    }

    fn iso_weekday(&self) -> u32 {
        if self.weekday == 0 { 7 } else { self.weekday }
    }

    /// The ISO 8601 week number and the year it belongs to.
    fn iso_week(&self) -> (i32, u32) {
        let week = (self.year_day() as i32 - self.iso_weekday() as i32 + 10) / 7;
        if week < 1 {
            let y = self.year - 1;
            return (y, weeks_in(y));
        }
        if week as u32 > weeks_in(self.year) {
            return (self.year + 1, 1);
        }
        (self.year, week as u32)
    }
}

fn is_leap(y: i32) -> bool {
    (y % 4 == 0 && y % 100 != 0) || y % 400 == 0
}

/// 52 or 53: the years that start on a Thursday, or leap years that start on a Wednesday.
fn weeks_in(y: i32) -> u32 {
    let p = |y: i32| (y + y / 4 - y / 100 + y / 400) % 7;
    if p(y) == 4 || p(y - 1) == 3 { 53 } else { 52 }
}

/// Replaces the specifiers Flameshot allows in file name patterns.
pub(crate) fn strftime(pattern: &str, t: Stamp) -> String {
    let mut out = String::new();
    let h12 = if t.hour % 12 == 0 { 12 } else { t.hour % 12 };
    let (iso_year, week) = t.iso_week();
    let am = if t.hour < 12 { "AM" } else { "PM" };
    let day = DAYS[(t.weekday % 7) as usize];
    let month = MONTHS[(t.month.clamp(1, 12) - 1) as usize];
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c != '%' {
            out.push(c);
            continue;
        }
        let Some(spec) = chars.next() else {
            out.push('%');
            break;
        };
        let _ = match spec {
            'Y' => write!(out, "{}", t.year),
            'y' => write!(out, "{:02}", t.year.rem_euclid(100)),
            'C' => write!(out, "{:02}", t.year / 100),
            'm' => write!(out, "{:02}", t.month),
            'd' => write!(out, "{:02}", t.day),
            'e' => write!(out, "{:2}", t.day),
            'H' => write!(out, "{:02}", t.hour),
            'I' => write!(out, "{h12:02}"),
            'M' => write!(out, "{:02}", t.minute),
            'S' => write!(out, "{:02}", t.second),
            'j' => write!(out, "{:03}", t.year_day()),
            'F' => write!(out, "{}-{:02}-{:02}", t.year, t.month, t.day),
            'D' | 'x' => write!(
                out,
                "{:02}/{:02}/{:02}",
                t.month,
                t.day,
                t.year.rem_euclid(100)
            ),
            'T' | 'X' => write!(out, "{:02}:{:02}:{:02}", t.hour, t.minute, t.second),
            'R' => write!(out, "{:02}:{:02}", t.hour, t.minute),
            'r' => write!(out, "{h12:02}:{:02}:{:02} {am}", t.minute, t.second),
            'p' => write!(out, "{am}"),
            'a' => write!(out, "{}", &day[..3]),
            'A' => write!(out, "{day}"),
            'b' | 'h' => write!(out, "{}", &month[..3]),
            'B' => write!(out, "{month}"),
            'c' => write!(
                out,
                "{} {} {} {:02}:{:02}:{:02} {}",
                &day[..3],
                &month[..3],
                t.day,
                t.hour,
                t.minute,
                t.second,
                t.year
            ),
            'u' => write!(out, "{}", t.iso_weekday()),
            'w' => write!(out, "{}", t.weekday),
            'V' | 'U' | 'W' => write!(out, "{week:02}"),
            'G' => write!(out, "{iso_year}"),
            'g' => write!(out, "{:02}", iso_year.rem_euclid(100)),
            'n' => write!(out, "{}", '\n'),
            't' => write!(out, "{}", '\t'),
            other => write!(out, "%{other}"),
        };
    }
    out
}

/// The file name (no extension) for a pattern: the default one when it is empty, and nothing in
/// it that Windows refuses in a name.
pub(crate) fn parsed_pattern(pattern: &str, t: Stamp) -> String {
    let pattern = if pattern.is_empty() {
        DEFAULT_PATTERN
    } else {
        pattern
    };
    let s = strftime(pattern.trim_end_matches('%'), t);
    s.chars()
        .map(|c| match c {
            '/' => '\u{2044}',
            ':' => '-',
            '<' | '>' | '"' | '\\' | '|' | '?' | '*' => '_',
            c => c,
        })
        .collect()
}

/// Completes a directory or a file path with the pattern and the extension, numbering a name that
/// is taken (`name_1.png`, `name_2.png`, ...): Flameshot's `properScreenshotPath`. `exists` is
/// asked about each candidate.
pub(crate) fn proper_path_with(
    path: &Path,
    pattern: &str,
    ext: &str,
    t: Stamp,
    exists: impl Fn(&Path) -> bool,
) -> PathBuf {
    let is_dir = path.as_os_str().is_empty() || path.is_dir();
    let base = if is_dir {
        let dir = if path.as_os_str().is_empty() {
            std::env::current_dir().unwrap_or_default()
        } else {
            path.to_path_buf()
        };
        dir.join(parsed_pattern(pattern, t))
    } else {
        path.with_extension("")
    };
    let with_ext = |suffix: &str| {
        let mut name = base.as_os_str().to_os_string();
        name.push(format!("{suffix}.{ext}"));
        PathBuf::from(name)
    };
    let mut full = with_ext("");
    let mut i = 1;
    while exists(&full) {
        full = with_ext(&format!("_{i}"));
        i += 1;
    }
    full
}

/// [`proper_path_with`] for the real disk and the time now.
pub(crate) fn proper_path(path: &Path, pattern: &str, ext: &str) -> PathBuf {
    proper_path_with(path, pattern, ext, Stamp::now(), Path::exists)
}

#[cfg(test)]
mod tests {
    use super::*;

    const T: Stamp = Stamp {
        year: 2026,
        month: 12,
        day: 9,
        hour: 15,
        minute: 4,
        second: 7,
        weekday: 3,
    };

    #[test]
    fn default_pattern() {
        assert_eq!(strftime("%F_%H-%M", T), "2026-12-09_15-04");
        assert_eq!(parsed_pattern("", T), "2026-12-09_15-04");
    }

    #[test]
    fn specifiers() {
        assert_eq!(strftime("%d/%m/%y %I:%M %p %a %b %j", T), "09/12/26 03:04 PM Wed Dec 343");
        assert_eq!(strftime("%Q%", T), "%Q%");
    }

    #[test]
    fn iso_weeks() {
        let s = |year, month, day, weekday| Stamp { year, month, day, weekday, ..T };
        assert_eq!(s(2021, 1, 1, 5).iso_week(), (2020, 53));
        assert_eq!(s(2024, 12, 30, 1).iso_week(), (2025, 1));
        assert_eq!(s(2026, 12, 9, 3).iso_week(), (2026, 50));
    }

    #[test]
    fn forbidden_characters_are_replaced() {
        assert_eq!(parsed_pattern("a:b?c", T), "a-b_c");
    }

    #[test]
    fn taken_names_are_numbered() {
        let taken = |p: &Path| {
            let n = p.file_name().unwrap().to_string_lossy().into_owned();
            n == "x.png" || n == "x_1.png"
        };
        let p = proper_path_with(Path::new("C:\\no\\such\\x.jpg"), "", "png", T, taken);
        assert_eq!(p, PathBuf::from("C:\\no\\such\\x_2.png"));
    }
}
