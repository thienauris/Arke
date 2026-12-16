//! ported from file-transfer-to-android (MIT, ctbot000): internal/server/files_test.go and the
//! transfer cases of server_test.go. The end-to-end cases (key, listing, downloads, ZIP, upload,
//! confinement) are the selftest's, run here too.

use std::path::PathBuf;

use super::*;

fn temp_dir(tag: &str) -> PathBuf {
    let nanos = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_nanos());
    let dir = std::env::temp_dir().join(format!("arke-phone-{tag}-{}-{nanos}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    dir
}

#[test]
fn sanitize_filename_cases() {
    for (input, want) in [
        ("photo.jpg", "photo.jpg"),
        ("../../etc/passwd", "passwd"),
        (r"C:\Users\me\report.pdf", "report.pdf"),
        ("a:b*c?d<e>f|g\"h.txt", "a_b_c_d_e_f_g_h.txt"),
        (".bashrc", "bashrc"),
        ("trailing. ", "trailing"),
        ("", "file"),
        ("..", "file"),
        ("/", "_"),
        ("tab\there\0.txt", "tabhere.txt"),
        ("CON.txt", "_CON.txt"),
        ("com1", "_com1"),
        ("COM10.txt", "COM10.txt"),
        ("사진 2026.heic", "사진 2026.heic"),
    ] {
        assert_eq!(sanitize_filename(input), want, "sanitize_filename({input:?})");
    }
}

#[test]
fn sanitize_filename_limits_length() {
    let long = "가".repeat(150) + ".jpg"; // 450 bytes of Hangul
    let got = sanitize_filename(&long);
    assert!(got.len() <= MAX_NAME_BYTES, "len = {}", got.len());
    assert!(got.ends_with(".jpg"), "extension lost: {got}");
    assert!(got.starts_with('가'), "truncated inside a character: {got}");
}

#[test]
fn content_disposition_keeps_any_name() {
    assert_eq!(
        content_disposition("attachment", "Ünïcode \"name\".pdf"),
        "attachment; filename=\"_n_code _name_.pdf\"; filename*=UTF-8''%C3%9Cn%C3%AFcode%20%22name%22.pdf"
    );
}

#[test]
fn numbered_names() {
    assert_eq!(numbered("photo.jpg", 0), "photo.jpg");
    assert_eq!(numbered("photo.jpg", 1), "photo (1).jpg");
    assert_eq!(numbered("archive.tar.gz", 2), "archive.tar (2).gz");
    assert_eq!(numbered("README", 3), "README (3)");
}

#[test]
fn reserve_and_commit_never_overwrite() {
    let dir = temp_dir("reserve");
    fs::write(dir.join("a.txt"), "old").unwrap();
    let (in1, mut f1) = reserve_file(&dir, "a.txt").unwrap();
    let (in2, mut f2) = reserve_file(&dir, "a.txt").unwrap();
    assert_eq!(in1.final_path, dir.join("a (1).txt"));
    assert_eq!(in2.final_path, dir.join("a (2).txt"));
    f1.write_all(b"one").unwrap();
    drop(f1);
    f2.write_all(b"two").unwrap();
    drop(f2);
    // Someone else takes "a (1).txt" before the first upload finishes.
    fs::write(&in1.final_path, "intruder").unwrap();
    let got1 = in1.commit().unwrap();
    let got2 = in2.commit().unwrap();
    assert_eq!(got2, dir.join("a (2).txt"));
    assert_eq!(got1, dir.join("a (3).txt"));
    for (path, want) in [
        (dir.join("a.txt"), "old"),
        (dir.join("a (1).txt"), "intruder"),
        (got1, "one"),
        (got2, "two"),
    ] {
        assert_eq!(fs::read_to_string(&path).unwrap(), want, "{}", path.display());
    }
    let parts = fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().ends_with(PART_SUFFIX)).count();
    assert_eq!(parts, 0, "partial files left behind");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn clean_rel_refuses_escapes() {
    assert_eq!(clean_rel(""), Some(""));
    assert_eq!(clean_rel("a/b.txt"), Some("a/b.txt"));
    for bad in ["..", "a/..", "../a", "a//b", "/a", "a/", ".", ".git/config", "a\\..\\b", "C:", "x:stream", "nul", "con.txt", "a/Thumbs.db"] {
        assert_eq!(clean_rel(bad), None, "{bad:?}");
    }
}

#[test]
fn ranges() {
    assert_eq!(parse_range(None, 10), Ok(None));
    assert_eq!(parse_range(Some("bytes=2-5"), 10), Ok(Some((2, 5))));
    assert_eq!(parse_range(Some("bytes=7-"), 10), Ok(Some((7, 9))));
    assert_eq!(parse_range(Some("bytes=-3"), 10), Ok(Some((7, 9))));
    assert_eq!(parse_range(Some("bytes=-30"), 10), Ok(Some((0, 9))));
    assert_eq!(parse_range(Some("bytes=5-100"), 10), Ok(Some((5, 9))));
    assert_eq!(parse_range(Some("bytes=0-1,4-5"), 10), Ok(None));
    assert_eq!(parse_range(Some("bytes=10-"), 10), Err(()));
    assert_eq!(parse_range(Some("bytes=5-2"), 10), Err(()));
    assert_eq!(parse_range(Some("bytes=-0"), 10), Err(()));
    assert_eq!(parse_range(Some("items=1-2"), 10), Err(()));
}

#[test]
fn content_types() {
    assert_eq!(content_type("app.APK"), "application/vnd.android.package-archive");
    assert_eq!(content_type("a.pdf"), "application/pdf");
    assert_eq!(content_type("noext"), "application/octet-stream");
}

#[test]
fn dates() {
    let t = UNIX_EPOCH + Duration::from_secs(1_781_607_600); // 2026-06-16 11:00:00 UTC, a Tuesday
    assert_eq!(http_date(t).as_deref(), Some("Tue, 16 Jun 2026 11:00:00 GMT"));
    assert_eq!(rfc3339(Some(t)), json!("2026-06-16T11:00:00Z"));
    // 2026-06-16 11:00:00: hour 11, minute 0; year 46 since 1980, June, 16th.
    assert_eq!(dos_datetime(1_781_607_600), (11 << 11, (46 << 9) | (6 << 5) | 16));
}

fn new_transfer(key: &str, total: u64, offset: u64) -> NewTransfer {
    NewTransfer {
        key: key.to_owned(),
        name: "f.bin".to_owned(),
        direction: Direction::ToPhone,
        client: "10.0.0.2".to_owned(),
        total: Some(total),
        offset,
        path: None,
    }
}

#[test]
fn resumed_download_joins_the_interrupted_transfer() {
    let hub = Hub::new();
    let t = hub.begin(new_transfer("k", 10, 0));
    t.add(4);
    let failed = hub.end(&t, false, "Stopped").unwrap();
    assert!(matches!(failed.state, TransferState::Failed(_)));
    let resumed = hub.begin(new_transfer("k", 10, 4));
    resumed.add(6);
    let done = hub.end(&resumed, true, "").unwrap();
    assert_eq!(done.state, TransferState::Done);
    assert_eq!(done.done, 10);
    assert_eq!(hub.transfers().len(), 1, "one transfer, not two");
}

#[test]
fn reading_part_of_a_file_is_not_a_transfer() {
    let hub = Hub::new();
    let t = hub.begin(new_transfer("k", 1000, 100));
    t.add(50);
    assert!(hub.end(&t, true, "").is_none());
    assert!(hub.transfers().is_empty());
}

#[test]
fn parallel_range_requests_are_one_transfer() {
    let hub = Hub::new();
    let a = hub.begin(new_transfer("k", 10, 0));
    let b = hub.begin(new_transfer("k", 10, 5));
    a.add(5);
    b.add(5);
    assert!(hub.end(&a, true, "").is_none(), "settles only with the last request");
    let done = hub.end(&b, true, "").unwrap();
    assert_eq!(done.state, TransferState::Done);
    assert_eq!(hub.transfers().len(), 1);
}

#[test]
fn a_second_get_of_the_same_file_is_the_same_row() {
    // Android's Chrome fetches a tapped file, then its download manager fetches it again.
    let hub = Hub::new();
    for _ in 0..3 {
        let t = hub.begin(new_transfer("k", 686, 0));
        t.add(686);
        let done = hub.end(&t, true, "").unwrap();
        assert_eq!(done.state, TransferState::Done);
        assert_eq!(done.done, 686);
    }
    assert_eq!(hub.transfers().len(), 1, "three fetches of one file are one row");
}

#[test]
fn a_broken_first_fetch_then_a_full_one_is_one_done_row() {
    let hub = Hub::new();
    let probe = hub.begin(new_transfer("k", 100, 0));
    probe.add(10);
    assert!(matches!(hub.end(&probe, false, "Stopped").unwrap().state, TransferState::Failed(_)));
    let full = hub.begin(new_transfer("k", 100, 0));
    full.add(100);
    let done = hub.end(&full, true, "").unwrap();
    assert_eq!(done.state, TransferState::Done);
    assert_eq!(done.done, 100, "the progress is the latest request's, not the sum");
    assert_eq!(hub.transfers().len(), 1);
}

#[test]
fn a_broken_repeat_of_a_finished_download_stays_done() {
    let hub = Hub::new();
    let t = hub.begin(new_transfer("k", 100, 0));
    t.add(100);
    hub.end(&t, true, "");
    let again = hub.begin(new_transfer("k", 100, 0));
    again.add(3);
    let row = hub.end(&again, false, "Stopped").unwrap();
    assert_eq!(row.state, TransferState::Done);
    assert_eq!(row.done, 100);
    assert_eq!(hub.transfers().len(), 1);
}

#[test]
fn a_range_resume_after_the_window_opens_is_the_same_row() {
    let hub = Hub::new();
    let t = hub.begin(new_transfer("k", 10, 0));
    t.add(6);
    hub.end(&t, false, "Stopped");
    let resumed = hub.begin(new_transfer("k", 10, 6));
    assert_eq!(hub.transfers()[0].state, TransferState::Running);
    resumed.add(4);
    let done = hub.end(&resumed, true, "").unwrap();
    assert_eq!((done.state, done.done), (TransferState::Done, 10));
    assert_eq!(hub.transfers().len(), 1);
}

#[test]
fn another_phone_or_a_later_fetch_is_a_new_row() {
    let hub = Hub::new();
    let t = hub.begin(new_transfer("phone-a", 5, 0));
    t.add(5);
    hub.end(&t, true, "");
    let other = hub.begin(new_transfer("phone-b", 5, 0));
    other.add(5);
    hub.end(&other, true, "");
    assert_eq!(hub.transfers().len(), 2, "another phone is another row");
    // The first phone's download settled longer ago than the window.
    hub.transfers.lock()[0].ended = Some(Instant::now() - MERGE_WINDOW - Duration::from_secs(1));
    let later = hub.begin(new_transfer("phone-a", 5, 0));
    later.add(5);
    hub.end(&later, true, "");
    assert_eq!(hub.transfers().len(), 3, "a fetch after the window is a new row");
}

#[test]
fn finished_transfers_are_trimmed() {
    let hub = Hub::new();
    for _ in 0..KEEP_FINISHED + 10 {
        let t = hub.begin(new_transfer("", 1, 0));
        hub.end(&t, true, "");
    }
    let _running = hub.begin(new_transfer("", 1, 0));
    assert_eq!(hub.transfers().len(), KEEP_FINISHED + 1);
}

#[test]
fn hub_notifies_subscribers() {
    let hub = Hub::new();
    let rx = hub.subscribe();
    let dir = temp_dir("hub");
    hub.share(vec![dir.clone()]);
    assert!(rx.try_recv().is_ok());
    assert_eq!(hub.shared().len(), 1);
    let _ = fs::remove_dir_all(&dir);
}

/// A Write that is not Seek, like the socket.
struct Sink(Vec<u8>);

impl Write for Sink {
    fn write(&mut self, b: &[u8]) -> io::Result<usize> {
        self.0.extend_from_slice(b);
        Ok(b.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn zip_streams_without_seeking() {
    let dir = temp_dir("zip");
    fs::create_dir_all(dir.join("F").join("in")).unwrap();
    fs::write(dir.join("F").join("x.txt"), "x").unwrap();
    fs::write(dir.join("F").join("in").join("y.txt"), "yy").unwrap();
    let item = SharedItem { id: 1, path: dir.join("F"), name: "F".to_owned(), is_dir: true, size: 0 };
    let mut plan = ZipPlan::default();
    assert_eq!(plan.add_item(&item, "").as_deref(), Some("F"));
    assert_eq!(plan.add_item(&item, "in").as_deref(), Some("in"));
    assert_eq!(plan.add_item(&item, "in").as_deref(), Some("in (2)"), "top-level names stay unique");
    assert_eq!(plan.size(), 1 + 2 + 2 + 2);
    let mut out = Sink(Vec::new());
    plan.write(&mut out).unwrap();
    let mut z = zip::ZipArchive::new(io::Cursor::new(out.0)).unwrap();
    let mut names: Vec<String> = (0..z.len()).map(|i| z.by_index(i).unwrap().name().unwrap().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["F/", "F/in/", "F/in/y.txt", "F/x.txt", "in (2)/", "in (2)/y.txt", "in/", "in/y.txt"]);
    let mut y = String::new();
    z.by_name("F/in/y.txt").unwrap().read_to_string(&mut y).unwrap();
    assert_eq!(y, "yy");
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn selftest_checks_pass() {
    let report = super::super::selftest::run_checks();
    assert!(!report.failed, "{}", report.lines.join("\n"));
}
