use super::*;
use std::path::PathBuf;

fn entry(name: &str) -> AppEntry {
    AppEntry { name: name.into(), id: format!("id.{name}") }
}

fn catalog(names: &[&str]) -> Vec<AppItem> {
    build_catalog(names.iter().map(|n| entry(n)).collect(), &[])
}

fn titles(apps: &[AppItem], r: &[Ranked]) -> Vec<String> {
    r.iter().map(|x| apps[x.index].title.clone()).collect()
}

#[test]
fn catalog_drops_noise_and_duplicates() {
    let list = vec![
        entry("Notepad"),
        entry("Notepad"),
        entry("Uninstall nvm"),
        entry("IObit Uninstaller"),
        AppEntry { name: "Web".into(), id: "https://x".into() },
        entry("  "),
    ];
    let c = build_catalog(list, &[]);
    let names: Vec<_> = c.iter().map(|a| a.title.as_str()).collect();
    assert_eq!(names, ["Notepad", "IObit Uninstaller"]);
}

#[test]
fn catalog_keeps_loaded_icons() {
    let mut old = catalog(&["Notepad"]);
    old[0].icon = Some(PathBuf::from("a.png"));
    let c = build_catalog(vec![entry("Notepad"), entry("Paint")], &old);
    assert!(c[0].icon.is_some());
    assert!(c[1].icon.is_none());
}

#[test]
fn prefix_beats_word_start_beats_contains() {
    let apps = catalog(&["Microsoft Edge", "Edge Tools", "Knowledge"]);
    let r = rank("edge", &apps, &Usage::in_memory());
    assert_eq!(titles(&apps, &r), ["Edge Tools", "Microsoft Edge", "Knowledge"]);
}

#[test]
fn vietnamese_without_diacritics() {
    let apps = catalog(&["Nửa Trái", "Notepad"]);
    let r = rank("nua", &apps, &Usage::in_memory());
    assert_eq!(titles(&apps, &r), ["Nửa Trái"]);
    let r = rank("Nửa", &apps, &Usage::in_memory());
    assert_eq!(titles(&apps, &r), ["Nửa Trái"]);
}

#[test]
fn scattered_dropped_when_real_match_exists() {
    let apps = catalog(&["Internet Download Manager", "Edge"]);
    let r = rank("edge", &apps, &Usage::in_memory());
    assert_eq!(titles(&apps, &r), ["Edge"]);
    // typo: only scattered matches → kept, flagged weak
    let r = rank("idgr", &apps, &Usage::in_memory());
    assert_eq!(titles(&apps, &r), ["Internet Download Manager"]);
    assert!(r[0].weak);
}

#[test]
fn usage_lifts_within_tier_not_across() {
    let apps = catalog(&["Code One", "Code Two", "Xcode"]);
    let usage = Usage::in_memory();
    for _ in 0..20 {
        usage.hit_title("Code Two");
        usage.hit_title("Xcode");
    }
    let r = rank("code", &apps, &usage);
    // both prefix matches stay above the contains match despite Xcode's usage
    assert_eq!(titles(&apps, &r), ["Code Two", "Code One", "Xcode"]);
}

#[test]
fn empty_query_is_most_used() {
    let apps = catalog(&["A app", "B app", "C app"]);
    let usage = Usage::in_memory();
    usage.hit_title("B app");
    usage.hit_title("C app");
    usage.hit_title("C app");
    let r = rank("  ", &apps, &usage);
    assert_eq!(titles(&apps, &r), ["C app", "B app"]);
}

#[test]
fn provider_scans_and_searches() {
    fn scan() -> Vec<AppEntry> {
        vec![entry("Notepad"), entry("Paint")]
    }
    fn icon(_: &str, _: u32) -> Option<IconImage> {
        Some(IconImage { width: 2, height: 2, rgba: vec![9; 16] })
    }
    fn open(_: &str) {}
    let dir = tempfile::tempdir().unwrap();
    let p = AppsProvider::with(Arc::new(Usage::in_memory()), scan, icon, open, 2, Some(dir.path().to_path_buf()));
    assert!(p.is_empty());
    p.scan_blocking();
    assert_eq!(p.len(), 2);
    let rows = p.search("note");
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].title, "Notepad");
    assert_eq!(rows[0].action, "Mở ứng dụng");
    let Icon::File(png) = &rows[0].icon else { panic!("no icon file") };
    assert!(png.exists());
    assert!(image::open(png).is_ok());
    // a fresh catalog is not rescanned
    p.refresh_if_stale();
}

#[test]
fn ranking_a_big_catalog_is_fast() {
    let names: Vec<String> = (0..3000).map(|i| format!("Ứng dụng số {i} Editor")).collect();
    let apps = build_catalog(names.iter().map(|n| entry(n)).collect(), &[]);
    let usage = Usage::in_memory();
    let started = std::time::Instant::now();
    let r = rank("edi", &apps, &usage);
    let took = started.elapsed();
    assert!(!r.is_empty());
    eprintln!("rank over 3000 apps: {took:?}");
    assert!(took < std::time::Duration::from_millis(50), "{took:?}");
}
