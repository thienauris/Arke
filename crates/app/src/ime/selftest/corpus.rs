//! What the typing test types: rustkey's bench corpora (standard Telex key order, so any Telex
//! IME is graded on the same keys) and the hard cases of Arke's own list.
//!
//! Key notation: a character is the key that types it on a US keyboard (a capital letter is
//! typed with Shift held); `{bs}` Backspace, `{esc}` Escape, `{caps}` a tap of Caps Lock.

/// One word: the keys a person presses and what must stand in the app afterwards.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Case {
    pub(crate) keys: String,
    pub(crate) want: String,
}

/// A set of words graded together.
#[derive(Clone, Debug)]
pub(crate) struct Group {
    pub(crate) name: &'static str,
    /// Counts towards the pass mark; the others are reported only.
    pub(crate) gate: bool,
    pub(crate) cases: Vec<Case>,
}

/// `keys<TAB>want` lines; `#` lines and empty lines are skipped.
pub(crate) fn parse(tsv: &str) -> Vec<Case> {
    tsv.lines()
        .map(|line| line.trim_end_matches('\r'))
        .filter(|line| !line.trim().is_empty() && !line.starts_with('#'))
        .filter_map(|line| {
            let (keys, want) = line.split_once('\t')?;
            Some(Case { keys: keys.to_string(), want: want.trim_end().to_string() })
        })
        .collect()
}

/// The owner's list: words UniKey users trip over, capitals, edits inside a word, English.
const HARD: &str = "\
Vieetj\tViệt
Nam\tNam
NGUYEENX\tNGUYỄN
VIEETJ\tVIỆT
{caps}nguyeenx{caps}\tNGUYỄN
{caps}dduwowngf{caps}\tĐƯỜNG
Ddaf\tĐà
Nawngx\tNẵng
gox\tgõ
nguyeenx\tnguyễn
dduwowcj\tđược
khuyeens\tkhuyến
thuowr\tthuở
nguwowif\tngười
truwowngf\ttrường
quyeets\tquyết
nghieeng\tnghiêng
giuwx\tgiữ
tuooir\ttuổi
tas{bs}af\ttà
vieets{bs}{bs}eetj\tviệt
maf{bs}{bs}mas\tmá
ddi{bs}{bs}ddeens\tđến
window\twindow
address\taddress
cover\tcover
express\texpress
123\t123
2026,\t2026,
ddi.\tđi.
tooi,\ttôi,
khoong?\tkhông?
10.5\t10.5
(vieetj)\t(việt)
";

/// English words a `w` turns Vietnamese while they are typed (`dow` → dơ), typed where an
/// address bar completes them inline: the owner got `dowwnload` in Thorium's bar. And the Telex
/// `w` words they must not break.
const W_WORDS: &str = "\
download\tdownload
window\twindow
show\tshow
power\tpower
follow\tfollow
awesome\tawesome
away\taway
new\tnew
www\twww
two\ttwo
towwn\ttown
dowwnload\tdownload
showw\tshow
dduowcj\tđược
nguowif\tngười
ddaays\tđấy
thuowr\tthuở
uw\tư
";

/// Reported, not graded: what the engine does here is its own choice.
const EXTRA: &str = "\
vieetj{esc}\tvieetj
dduwowcj{esc}\tdduwowcj
chaof{bs}o\tchào
hoas{bs}{bs}af\thoà
text\ttext
user\tuser
flow\tflow
error\terror
success\tsuccess
offline\toffline
a1\ta1
v2.0\tv2.0
ok!\tok!
";

/// Every group, in the order typed.
pub(crate) fn groups() -> Vec<Group> {
    vec![
        Group { name: "hard", gate: true, cases: parse(HARD) },
        Group { name: "w", gate: true, cases: parse(W_WORDS) },
        Group { name: "telex", gate: true, cases: parse(include_str!("corpus/telex.tsv")) },
        Group { name: "prose", gate: true, cases: parse(include_str!("corpus/prose.tsv")) },
        Group { name: "english", gate: false, cases: parse(include_str!("corpus/english.tsv")) },
        Group { name: "extra", gate: false, cases: parse(EXTRA) },
    ]
}

/// How many of `want`'s words stand in `got` in the same order (longest common subsequence),
/// and which of `want`'s words are missing from it.
pub(crate) fn align(want: &[&str], got: &[&str]) -> Vec<bool> {
    let (n, m) = (want.len(), got.len());
    let mut table = vec![vec![0u32; m + 1]; n + 1];
    for i in (0..n).rev() {
        for j in (0..m).rev() {
            table[i][j] = if want[i] == got[j] {
                table[i + 1][j + 1] + 1
            } else {
                table[i + 1][j].max(table[i][j + 1])
            };
        }
    }
    let mut hit = vec![false; n];
    let (mut i, mut j) = (0, 0);
    while i < n && j < m {
        if want[i] == got[j] {
            hit[i] = true;
            i += 1;
            j += 1;
        } else if table[i + 1][j] >= table[i][j + 1] {
            i += 1;
        } else {
            j += 1;
        }
    }
    hit
}

/// Per word of a batch: what the app holds for it. With the same number of words, word by word;
/// otherwise the words found in order are right and the rest get the whole text as evidence.
pub(crate) fn grade(batch: &[Case], got: &str) -> Vec<Option<String>> {
    let want: Vec<&str> = batch.iter().map(|c| c.want.as_str()).collect();
    let text = want.join(" ") + " ";
    if got == text {
        return vec![None; batch.len()];
    }
    let words: Vec<&str> = got.split(' ').filter(|w| !w.is_empty()).collect();
    if words.len() == want.len() {
        return want
            .iter()
            .zip(&words)
            .map(|(w, g)| if w == g { None } else { Some((*g).to_string()) })
            .collect();
    }
    align(&want, &words)
        .into_iter()
        .map(|hit| if hit { None } else { Some(format!("(in) {got}")) })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corpora_parse_and_hold_the_owners_words() {
        let all = groups();
        let count = |name: &str| all.iter().find(|g| g.name == name).map_or(0, |g| g.cases.len());
        assert!(count("telex") >= 50, "telex has {}", count("telex"));
        assert!(count("prose") >= 100, "prose has {}", count("prose"));
        assert!(count("english") >= 30, "english has {}", count("english"));
        let hard = &all[0].cases;
        for (keys, want) in [("gox", "gõ"), ("NGUYEENX", "NGUYỄN"), ("dduwowcj", "được"), ("window", "window")] {
            assert!(hard.iter().any(|c| c.keys == keys && c.want == want), "{keys}");
        }
        for group in &all {
            for case in &group.cases {
                assert!(!case.keys.contains(' ') && !case.want.contains(' '), "{case:?}");
                assert!(case.keys.is_ascii(), "{case:?}");
            }
        }
    }

    #[test]
    fn grading_finds_the_wrong_word() {
        let batch = parse("gox\tgõ\nvieetj\tviệt\nddi\tđi\n");
        assert_eq!(grade(&batch, "gõ việt đi "), vec![None, None, None]);
        assert_eq!(grade(&batch, "gõ viêtj đi "), vec![None, Some("viêtj".to_string()), None]);
        // A lost space joins two words: the third is still found.
        let joined = grade(&batch, "gõviệt đi ");
        assert!(joined[0].is_some() && joined[1].is_some() && joined[2].is_none(), "{joined:?}");
        // A lost trailing space fails nothing but is seen by the whole-text compare first.
        assert_eq!(grade(&batch, "gõ việt đi"), vec![None, None, None]);
    }
}
