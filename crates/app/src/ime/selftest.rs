//! `arke.exe --ime-selftest <folder>`: types into real apps through the real keyboard hook and
//! reads the text back. For CI runners only: it takes the desktop's keyboard for minutes, so it
//! refuses to run without `CI` (or `ARKE_IME_SELFTEST=1`) in the environment.
//!
//! Targets (`targets.rs`): a Win32 EDIT and a RichEdit in a host process, Notepad, a Chromium
//! page (a plain input and one that completes inline like the address bar), cmd in conhost. Keys
//! (`typist.rs`) go in with `SendInput` at 120 ms a key, at 15 ms a key, and at 15 ms with
//! rollover. The words (`corpus.rs`) are rustkey's bench corpora and the owner's hard cases.
//!
//! What is graded: the app must hold exactly what the engine gives for the same keys
//! (`engine::simulate`), so a miss here is a lost, doubled or misplaced letter between the hook
//! and the app, not a spelling rule. The engine against the corpora is checked apart, without
//! typing. The Win32 controls must reach 100% at 120 ms and 99% at 15 ms; the others are
//! reported. `report.txt`, `results.tsv` and `misses.tsv` go into the folder.

use std::process::ExitCode;

use super::engine::{self, Session};
use super::settings::ImeOpts;

pub(crate) mod corpus;
pub(crate) mod stress;
#[cfg(windows)]
mod targets;
#[cfg(windows)]
mod typist;

use corpus::{Case, Group};

pub(crate) const ARG: &str = "--ime-selftest";
pub(crate) const HOST_ARG: &str = "--ime-selftest-host";
/// `arke.exe --ime-stress <folder>`: fast typing at every speed into every target (`stress.rs`).
pub(crate) const STRESS_ARG: &str = "--ime-stress";

/// `arke.exe --ime-selftest-host <file>`: the test's own EDIT and RichEdit windows.
pub(crate) fn run_host(file: Option<String>) -> ExitCode {
    #[cfg(windows)]
    return targets::run_host(file);
    #[cfg(not(windows))]
    {
        let _ = file;
        ExitCode::FAILURE
    }
}

/// The settings typed with: Telex, English words restored, nothing remembered per app.
fn opts() -> ImeOpts {
    ImeOpts {
        enabled: true,
        vietnamese: true,
        quick_telex: false,
        restore_english: true,
        escape_restores: true,
        per_app: false,
        abbreviations_on: false,
        ..ImeOpts::default()
    }
}

/// A corpus key string as `engine::simulate` takes it: Backspace and Escape as control
/// characters, letters between two `{caps}` with their case swapped.
fn sim_keys(keys: &str) -> String {
    let mut out = String::new();
    let mut caps = false;
    let mut rest = keys;
    while let Some(ch) = rest.chars().next() {
        if ch == '{'
            && let Some(end) = rest.find('}')
        {
            match &rest[1..end] {
                "bs" => out.push('\u{8}'),
                "esc" => out.push('\u{1b}'),
                "caps" => caps = !caps,
                _ => {}
            }
            rest = &rest[end + 1..];
            continue;
        }
        rest = &rest[ch.len_utf8()..];
        out.push(match ch {
            c if caps && c.is_ascii_lowercase() => c.to_ascii_uppercase(),
            c if caps && c.is_ascii_uppercase() => c.to_ascii_lowercase(),
            c => c,
        });
    }
    out
}

/// What the engine leaves in a field for one word typed alone and ended with a space.
fn engine_word(case: &Case) -> String {
    let mut session = Session::new(opts().engine_options());
    engine::simulate(&mut session, &(sim_keys(&case.keys) + " ")).trim_end().to_string()
}

/// What the engine leaves for each word of a batch typed in one go.
fn engine_batch(batch: &[Case]) -> Vec<String> {
    let mut session = Session::new(opts().engine_options());
    let keys: String = batch.iter().map(|c| sim_keys(&c.keys) + " ").collect();
    let text = engine::simulate(&mut session, &keys);
    let words: Vec<String> = text.split(' ').filter(|w| !w.is_empty()).map(str::to_string).collect();
    if words.len() == batch.len() { words } else { batch.iter().map(engine_word).collect() }
}

/// The corpus words the engine itself does not give: (group, keys, corpus, engine).
fn engine_misses(groups: &[Group]) -> Vec<(&'static str, bool, Case, String)> {
    let mut out = Vec::new();
    for group in groups {
        for case in &group.cases {
            let got = engine_word(case);
            if got != case.want {
                out.push((group.name, group.gate, case.clone(), got));
            }
        }
    }
    out
}

#[derive(Default)]
struct Report {
    /// The verdicts, first in the file.
    head: Vec<String>,
    lines: Vec<String>,
    failed: bool,
}

impl Report {
    fn check(&mut self, pass: bool, what: impl std::fmt::Display) {
        self.failed |= !pass;
        self.lines.push(format!("{}: {what}", if pass { "ok" } else { "FAIL" }));
    }
    fn verdict(&mut self, pass: bool, what: impl std::fmt::Display) {
        self.failed |= !pass;
        self.head.push(format!("{}: {what}", if pass { "ok" } else { "FAIL" }));
    }
    fn info(&mut self, what: impl std::fmt::Display) {
        self.head.push(format!("info: {what}"));
    }
    fn note(&mut self, what: impl std::fmt::Display) {
        self.lines.push(format!("note: {what}"));
    }
    fn skip(&mut self, what: impl std::fmt::Display) {
        self.lines.push(format!("skip: {what}"));
    }
}

pub(crate) fn run(dir: Option<String>) -> ExitCode {
    let mut report = Report::default();
    let dir = std::path::PathBuf::from(dir.unwrap_or_else(|| {
        std::env::temp_dir().join("arke-ime-selftest").to_string_lossy().into_owned()
    }));
    let _ = std::fs::create_dir_all(&dir);
    let allowed = std::env::var_os("CI").is_some() || std::env::var_os("ARKE_IME_SELFTEST").is_some();
    if allowed {
        let groups = corpus::groups();
        let misses = engine_misses(&groups);
        for group in &groups {
            let wrong = misses.iter().filter(|m| m.0 == group.name).count();
            let line = format!(
                "engine alone, {}: {}/{} corpus words",
                group.name,
                group.cases.len() - wrong,
                group.cases.len()
            );
            if group.gate { report.verdict(wrong == 0, line) } else { report.info(line) }
        }
        for (group, _, case, got) in &misses {
            report.note(format!("engine alone, {group}: keys {:?} give {got:?}, the corpus wants {:?}", case.keys, case.want));
        }
        #[cfg(windows)]
        desktop::run(&dir, &groups, &mut report);
        #[cfg(not(windows))]
        report.skip("typing into apps: Windows only");
    } else {
        report.check(false, "refused: this test types into the desktop for minutes; it runs on CI only (set ARKE_IME_SELFTEST=1 to force it)");
    }
    let mut text = report.head.join("\n");
    text.push('\n');
    text.push_str(&report.lines.join("\n"));
    let _ = std::fs::write(dir.join("report.txt"), &text);
    // Not println!: after the console target stdout may be gone, and println! panics then.
    let _ = std::io::Write::write_all(&mut std::io::stdout(), (text + "
").as_bytes());
    let report_only = std::env::var_os("ARKE_IME_SELFTEST_REPORT_ONLY").is_some();
    if report.failed && !report_only { ExitCode::FAILURE } else { ExitCode::SUCCESS }
}

#[cfg(windows)]
mod desktop {
    use std::path::Path;
    use std::time::{Duration, Instant};

    use super::corpus::{self, Case, Group};
    use super::targets::{self, Kind, Stage, Target};
    use super::typist::{self, BURST, Cadence, HUMAN, ROLL, Stroke};
    use super::{Report, engine_batch};
    use crate::ime::ImeService;

    /// A word that did not arrive as the engine made it.
    struct Miss {
        target: &'static str,
        cadence: &'static str,
        group: &'static str,
        keys: String,
        want: String,
        got: String,
        /// What the same word gives typed alone into the emptied target.
        alone: Option<String>,
    }

    /// One target at one cadence.
    #[derive(Default)]
    struct Tally {
        words: usize,
        ok: usize,
        gate_words: usize,
        gate_ok: usize,
        keys: usize,
        typing: Duration,
        /// From the last key up to the final text, worst batch.
        settle_max: Duration,
        settle_sum: Duration,
        batches: u32,
        /// Batches that could not be typed (focus lost, target gone).
        broken: usize,
        /// Stopped early: out of time.
        cut: bool,
        error: Option<String>,
    }

    struct Typed {
        got: String,
        keys: usize,
        typing: Duration,
        settle: Duration,
    }

    fn sleep(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    /// Types a batch (each word followed by a space) into the emptied target and reads it back
    /// once the text stands still. `want` ends the wait early.
    fn type_batch(target: &Target, cadence: Cadence, batch: &[Case], want: &str) -> Result<Typed, String> {
        let mut strokes: Vec<Stroke> = Vec::new();
        for case in batch {
            strokes.extend(typist::strokes(&case.keys)?);
            strokes.push(Stroke { vk: typist::VK_SPACE, shift: false });
        }
        let mut why = "the target did not come to the front";
        for _ in 0..3 {
            if !target.focus() {
                continue;
            }
            if !target.clear() {
                why = "the target could not be emptied";
                continue;
            }
            sleep(120);
            let typing = typist::type_strokes(&strokes, cadence);
            let end = Instant::now();
            let still = Duration::from_millis(target.still_ms);
            let mut last: Option<String> = None;
            let mut changed = Instant::now();
            let mut settle = Duration::ZERO;
            let got = loop {
                let Some(text) = target.read() else {
                    return Err("the target cannot be read any more".into());
                };
                if text == want {
                    settle = end.elapsed();
                    // Something late (a stray letter after the right text) would show now.
                    sleep(70);
                    if target.read().as_deref() == Some(want) {
                        break text;
                    }
                }
                if last.as_deref() != Some(text.as_str()) {
                    last = Some(text);
                    changed = Instant::now();
                } else if changed.elapsed() >= still || end.elapsed() > Duration::from_secs(4) {
                    settle = end.elapsed();
                    break text;
                }
                sleep(12);
            };
            if typist::caps_lock_on() {
                typist::calm();
            }
            if targets::front() != target.top() {
                why = "another window took the keyboard while typing";
                continue;
            }
            return Ok(Typed { got, keys: strokes.len(), typing, settle });
        }
        Err(why.into())
    }

    /// The words of each group typed into `target` at `cadence`: (group index, how many).
    fn plan(target: &Target, cadence: Cadence, groups: &[Group], quick: bool) -> Vec<(usize, usize)> {
        const ALL: usize = usize::MAX;
        let limits: &[(&str, usize)] = if quick {
            &[("hard", ALL)]
        } else {
            match (cadence.name, target.kind) {
                ("120ms", Kind::Edit) => &[("hard", ALL), ("w", ALL), ("telex", ALL), ("prose", 40), ("english", 12), ("extra", ALL)],
                ("120ms", Kind::Rich) => &[("hard", ALL), ("w", ALL), ("telex", 30)],
                // The address bars type `w` first and end on the same words as before it.
                ("120ms", Kind::Bar) => &[("w", ALL), ("hard", ALL)],
                ("120ms", _) => &[("hard", ALL), ("w", ALL)],
                ("15ms", Kind::Edit | Kind::Rich | Kind::Notepad) => {
                    &[("hard", ALL), ("w", ALL), ("telex", ALL), ("prose", ALL), ("english", ALL), ("extra", ALL)]
                }
                ("15ms", Kind::Bar) => &[("w", ALL), ("hard", ALL)],
                ("15ms", _) => &[("hard", ALL), ("w", ALL), ("telex", ALL), ("english", 12), ("extra", ALL)],
                (_, Kind::Edit | Kind::Rich) => {
                    &[("hard", ALL), ("w", ALL), ("telex", ALL), ("prose", ALL), ("english", ALL), ("extra", ALL)]
                }
                (_, Kind::Web(1)) => &[("hard", ALL), ("w", ALL)],
                _ => &[],
            }
        };
        limits
            .iter()
            .filter_map(|(name, n)| {
                let index = groups.iter().position(|g| g.name == *name)?;
                Some((index, (*n).min(groups[index].cases.len())))
            })
            .collect()
    }

    fn run_plan(
        target: &Target,
        cadence: Cadence,
        groups: &[Group],
        quick: bool,
        deadline: Instant,
        misses: &mut Vec<Miss>,
    ) -> Tally {
        let mut tally = Tally::default();
        let mut reruns = 0;
        'groups: for (index, count) in plan(target, cadence, groups, quick) {
            let group = &groups[index];
            // Escape empties cmd's whole input line: no Escape cases there.
            let cases: Vec<Case> = group.cases[..count]
                .iter()
                .filter(|c| !matches!(target.kind, Kind::Console | Kind::Terminal) || !c.keys.contains("{esc}"))
                .cloned()
                .collect();
            for chunk in cases.chunks(target.batch) {
                if Instant::now() > deadline {
                    tally.cut = true;
                    break 'groups;
                }
                // Graded against the engine: the text the hook was told to make.
                let says = engine_batch(chunk);
                let wanted: Vec<Case> =
                    chunk.iter().zip(says).map(|(c, want)| Case { keys: c.keys.clone(), want }).collect();
                let want_text = wanted.iter().map(|c| c.want.as_str()).collect::<Vec<_>>().join(" ") + " ";
                let typed = match type_batch(target, cadence, &wanted, &want_text) {
                    Ok(typed) => typed,
                    Err(err) => {
                        tally.broken += 1;
                        tally.error = Some(err);
                        if tally.broken >= 3 {
                            break 'groups;
                        }
                        continue;
                    }
                };
                tally.keys += typed.keys;
                tally.typing += typed.typing;
                tally.settle_max = tally.settle_max.max(typed.settle);
                tally.settle_sum += typed.settle;
                tally.batches += 1;
                for (case, wrong) in wanted.iter().zip(corpus::grade(&wanted, &typed.got)) {
                    tally.words += 1;
                    tally.gate_words += usize::from(group.gate);
                    let Some(got) = wrong else {
                        tally.ok += 1;
                        tally.gate_ok += usize::from(group.gate);
                        continue;
                    };
                    let mut alone = None;
                    if reruns < 6 && Instant::now() < deadline {
                        reruns += 1;
                        let one = std::slice::from_ref(case);
                        alone = type_batch(target, cadence, one, &format!("{} ", case.want)).ok().map(|t| t.got);
                    }
                    misses.push(Miss {
                        target: target.name,
                        cadence: cadence.name,
                        group: group.name,
                        keys: case.keys.clone(),
                        want: case.want.clone(),
                        got,
                        alone,
                    });
                }
            }
        }
        tally
    }

    fn percent(ok: usize, of: usize) -> f64 {
        if of == 0 { 100.0 } else { ok as f64 * 100.0 / of as f64 }
    }

    /// Raw keys must arrive untouched: with the IME not started, in English mode, and stopped.
    fn plain_typing(target: &Target, cadence: Cadence, keys: &[&str]) -> Result<bool, String> {
        let batch: Vec<Case> = keys.iter().map(|k| Case { keys: (*k).into(), want: (*k).into() }).collect();
        let want = keys.join(" ") + " ";
        let typed = type_batch(target, cadence, &batch, &want)?;
        if typed.got == want { Ok(true) } else { Err(format!("typed {want:?}, arrived as {:?}", typed.got)) }
    }

    /// One press of two modifiers as a hand does it: `first` down, `second` down, both held for
    /// `hold` ms, then let go (`first` first, or `second` first). With `repeats` the keyboard's
    /// auto-repeat is sent too: the key last pressed goes down again and again while held.
    fn chord(first: u16, second: u16, first_up_first: bool, hold: u64, repeats: bool) {
        typist::down(first);
        sleep(40);
        if repeats {
            for _ in 0..3 {
                typist::down(first);
                sleep(30);
            }
        }
        typist::down(second);
        if repeats {
            for _ in 0..3 {
                sleep(30);
                typist::down(second);
            }
        }
        sleep(hold);
        let (a, b) = if first_up_first { (first, second) } else { (second, first) };
        typist::up(a);
        sleep(30);
        typist::up(b);
        sleep(250);
    }

    /// The switch shortcut, pressed as a keyboard sends it, must flip Vietnamese/English every
    /// time: both orders of pressing and of letting go, left and right keys, a relaxed hold,
    /// auto-repeat. Then a shortcut with a key (Alt+Z), set as the page's Change button sets it.
    fn switch_taps(service: &ImeService, report: &mut Report) {
        const CTRL: u16 = typist::VK_CONTROL;
        const SHIFT: u16 = typist::VK_SHIFT;
        const L_CTRL: u16 = 0xA2;
        const R_CTRL: u16 = 0xA3;
        const L_SHIFT: u16 = 0xA0;
        const R_SHIFT: u16 = 0xA1;
        let cases: [(&str, u16, u16, bool, u64, bool); 9] = [
            ("Ctrl, Shift, Shift up, Ctrl up", CTRL, SHIFT, false, 60, false),
            ("Ctrl, Shift, Ctrl up, Shift up", CTRL, SHIFT, true, 60, false),
            ("Shift, Ctrl, Ctrl up, Shift up", SHIFT, CTRL, false, 60, false),
            ("Shift, Ctrl, Shift up, Ctrl up", SHIFT, CTRL, true, 60, false),
            ("left Ctrl, left Shift", L_CTRL, L_SHIFT, false, 60, false),
            ("right Ctrl, right Shift", R_CTRL, R_SHIFT, false, 60, false),
            ("left Shift, right Ctrl", L_SHIFT, R_CTRL, true, 60, false),
            ("Ctrl, Shift held 600 ms", CTRL, SHIFT, false, 600, false),
            ("Ctrl, Shift with auto-repeat", CTRL, SHIFT, false, 100, true),
        ];
        for (name, first, second, first_up_first, hold, repeats) in cases {
            let before = service.is_vietnamese();
            chord(first, second, first_up_first, hold, repeats);
            let after = service.is_vietnamese();
            report.verdict(after != before, format!("switch: {name} flips the mode (Vietnamese {before} -> {after})"));
        }
        // Ctrl and Shift held for long (selecting with the keyboard, waiting) is not the switch.
        let before = service.is_vietnamese();
        chord(CTRL, SHIFT, false, 1500, false);
        let after = service.is_vietnamese();
        report.verdict(after == before, format!("switch: Ctrl+Shift held 1.5 s does not flip the mode ({before} -> {after})"));

        // A shortcut with a key, as "Change" records it.
        let alt_z = crate::ime::settings::Shortcut { ctrl: false, shift: false, alt: true, win: false, vk: 0x5A };
        service.set_opts(&crate::ime::ImeOpts { shortcut: alt_z, ..super::opts() });
        sleep(700);
        for round in 1..=2 {
            let before = service.is_vietnamese();
            typist::down(typist::VK_MENU);
            sleep(40);
            typist::tap(0x5A);
            typist::up(typist::VK_MENU);
            sleep(250);
            let after = service.is_vietnamese();
            report.verdict(after != before, format!("switch: Alt+Z, press {round}, flips the mode ({before} -> {after})"));
        }
        // With Alt+Z as the shortcut a Ctrl+Shift tap is no longer one.
        let before = service.is_vietnamese();
        chord(CTRL, SHIFT, false, 60, false);
        report.verdict(service.is_vietnamese() == before, "switch: with Alt+Z set, Ctrl+Shift does not flip the mode");
        service.set_opts(&super::opts());
        sleep(700);
        // Esc ends the menu mode a lone Alt may have started in the target.
        typist::tap(typist::VK_ESCAPE);
        if !service.is_vietnamese() {
            service.set_vietnamese(true);
            sleep(200);
        }
    }

    pub(super) fn run(dir: &Path, groups: &[Group], report: &mut Report) {
        let minutes: u64 = std::env::var("ARKE_IME_SELFTEST_MINUTES").ok().and_then(|m| m.parse().ok()).unwrap_or(24);
        let deadline = Instant::now() + Duration::from_secs(minutes * 60);
        let quick = std::env::var_os("ARKE_IME_SELFTEST_QUICK").is_some();
        let mut stage = Stage::open(dir);
        for missing in std::mem::take(&mut stage.missing) {
            let gated = missing.starts_with("EDIT") || missing.starts_with("RichEdit");
            if gated { report.check(false, format!("target {missing}")) } else { report.skip(format!("target {missing}")) }
        }
        for note in std::mem::take(&mut stage.notes) {
            report.info(note);
        }
        typist::calm();

        // Without the IME: what is typed must be what arrives, or the target tells nothing.
        let mut usable: Vec<Target> = Vec::new();
        for target in std::mem::take(&mut stage.targets) {
            let plain = plain_typing(&target, BURST, &["the", "quick", "brown", "fox", "123"]);
            let line = format!("{} without the IME: plain keys at 15 ms arrive as typed ({plain:?})", target.name);
            match plain {
                Ok(true) => {
                    report.check(true, line);
                    usable.push(target);
                }
                _ if target.gate => report.check(false, line),
                _ => report.skip(format!("target {line}")),
            }
        }

        let service = ImeService::global();
        let started = service.start(&super::opts());
        report.check(started.is_ok(), format!("ImeService starts ({started:?})"));
        // The hook is installed by a watch that looks every 500 ms.
        sleep(1500);
        switch_taps(service, report);
        let mut results: Vec<String> = vec!["target\tcadence\twords\tright\tpercent\tgraded\tgraded right\tkeys per s\tsettle ms avg\tsettle ms max".into()];
        let mut misses: Vec<Miss> = Vec::new();
        let alive = usable.first().is_some_and(|first| {
            let says = engine_batch(&corpus::parse("vieetj\t-\n"));
            let batch = [Case { keys: "vieetj".into(), want: says[0].clone() }];
            let got = type_batch(first, HUMAN, &batch, &format!("{} ", says[0])).map(|t| t.got);
            let alive = got.as_deref().is_ok_and(|g| g != "vieetj ");
            report.verdict(alive, format!("the IME is typing: keys \"vieetj\" into {} give {got:?}", first.name));
            alive
        });
        if alive {
            // The graded targets first, so a slow run is cut in the reported ones.
            let order = [true, false];
            for gated in order {
                for cadence in [HUMAN, BURST, ROLL] {
                    for target in usable.iter().filter(|t| t.gate == gated) {
                        if plan(target, cadence, groups, quick).is_empty() {
                            continue;
                        }
                        let before = misses.len();
                        let tally = run_plan(target, cadence, groups, quick, deadline, &mut misses);
                        if tally.batches == 0 && tally.broken == 0 {
                            report.skip(format!("{} at {}: out of time", target.name, cadence.name));
                            continue;
                        }
                        let all = percent(tally.ok, tally.words);
                        let graded = percent(tally.gate_ok, tally.gate_words);
                        let speed = tally.keys as f64 / tally.typing.as_secs_f64().max(0.001);
                        let settle_avg = tally.settle_sum.as_millis() / u128::from(tally.batches.max(1));
                        results.push(format!(
                            "{}\t{}\t{}\t{}\t{all:.2}\t{}\t{}\t{speed:.1}\t{settle_avg}\t{}",
                            target.name, cadence.name, tally.words, tally.ok, tally.gate_words, tally.gate_ok,
                            tally.settle_max.as_millis()
                        ));
                        let mut line = format!(
                            "{} at {}: {}/{} graded words ({graded:.2}%), all groups {}/{} ({all:.2}%), {speed:.1} keys/s, text final {settle_avg} ms after the last key (worst {} ms)",
                            target.name, cadence.name, tally.gate_ok, tally.gate_words, tally.ok, tally.words,
                            tally.settle_max.as_millis()
                        );
                        if tally.broken > 0 {
                            line.push_str(&format!(", {} batches not typed ({})", tally.broken, tally.error.clone().unwrap_or_default()));
                        }
                        if tally.cut {
                            line.push_str(", cut short: out of time");
                        }
                        let complete = tally.broken == 0 && !tally.cut && tally.gate_words > 0;
                        // The Win32 controls: 100% at 120 ms, 99% at 15 ms. The address bars,
                        // Firefox and Windows Terminal: 100% at 120 ms.
                        let need = match cadence.name {
                            "120ms" if target.gate || target.must_120 => Some(100.0),
                            "15ms" if target.gate => Some(99.0),
                            _ => None,
                        };
                        match need {
                            Some(need) => report.verdict(complete && graded >= need, format!("{line}; needs {need}%")),
                            None => report.info(line),
                        }
                        for miss in misses[before..].iter().take(12) {
                            report.note(format!(
                                "miss, {} at {}, {}: keys {:?} want {:?} got {:?}{}",
                                miss.target,
                                miss.cadence,
                                miss.group,
                                miss.keys,
                                miss.want,
                                miss.got,
                                miss.alone.as_ref().map(|a| format!(" (typed alone: {a:?})")).unwrap_or_default()
                            ));
                        }
                        if misses.len() - before > 12 {
                            report.note(format!("… and {} more misses in misses.tsv", misses.len() - before - 12));
                        }
                    }
                }
            }
        } else {
            report.skip("typing the corpora: the IME is not typing");
        }

        // English mode and a stopped service leave the keys alone.
        if let Some(first) = usable.first() {
            if alive {
                service.set_vietnamese(false);
                sleep(200);
                let plain = plain_typing(first, BURST, &["vieetj", "dduwowcj", "gox"]);
                report.verdict(plain == Ok(true), format!("English mode: keys arrive untouched in {} ({plain:?})", first.name));
                service.set_vietnamese(true);
                sleep(200);
            }
            service.stop();
            sleep(300);
            let plain = plain_typing(first, BURST, &["vieetj", "dduwowcj", "gox"]);
            report.verdict(plain == Ok(true), format!("after stop(): keys arrive untouched in {} ({plain:?})", first.name));
        } else {
            service.stop();
        }
        typist::calm();
        stage.close();

        let _ = std::fs::write(dir.join("results.tsv"), results.join("\n") + "\n");
        let mut table = String::from("target\tcadence\tgroup\tkeys\twant\tgot\ttyped alone\n");
        for miss in &misses {
            table.push_str(&format!(
                "{}\t{}\t{}\t{}\t{}\t{}\t{}\n",
                miss.target,
                miss.cadence,
                miss.group,
                miss.keys,
                miss.want,
                miss.got,
                miss.alone.as_deref().unwrap_or("")
            ));
        }
        let _ = std::fs::write(dir.join("misses.tsv"), table);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corpus_keys_become_engine_keys() {
        assert_eq!(sim_keys("tas{bs}af"), "tas\u{8}af");
        assert_eq!(sim_keys("vieetj{esc}"), "vieetj\u{1b}");
        assert_eq!(sim_keys("{caps}nguyeenx{caps}a"), "NGUYEENXa");
    }

    /// The graded words are words the engine gets right by itself; a miss while typing is then
    /// the hook's or the sender's.
    #[test]
    fn the_engine_gives_the_graded_corpora() {
        let groups = corpus::groups();
        let wrong: Vec<String> = engine_misses(&groups)
            .into_iter()
            .filter(|m| m.1)
            .map(|(group, _, case, got)| format!("{group}: {} -> {got} (corpus: {})", case.keys, case.want))
            .collect();
        assert!(wrong.is_empty(), "{wrong:#?}");
    }

    #[test]
    fn a_batch_is_split_into_the_engines_words() {
        let batch = corpus::parse("gox\t-\nwindow\t-\nvieetj\t-\n");
        assert_eq!(engine_batch(&batch), ["gõ", "window", "việt"]);
    }
}
