//! Tests of a drive whose watcher was closed for a moment (`catch_up.rs`), and of the refresh that
//! waits for the computer to be idle: no change may be missing from search afterwards.

use super::*;
use crate::fs::WatchEvent;

const D: &str = r"D:\";

fn file(name: &str, size: u64) -> Entry {
    Entry::new(name, EntryKind::File, size, None, 0)
}

/// Two drives, and a saved index that isn't too old for a day.
fn two_drives() -> IndexOptions {
    IndexOptions {
        roots: vec![PathBuf::from(r"C:\"), PathBuf::from(D)],
        refresh_after: Duration::from_hours(24),
        ..opts(None)
    }
}

fn two_drives_fs() -> Arc<FakeFs> {
    let fs = FakeFs::new();
    fs.insert_dir(r"C:\Users\me", vec![file("home-note.txt", 1)]);
    fs.insert_dir(
        r"D:\work",
        vec![
            file("kept.txt", 1),
            file("renamed-before.txt", 2),
            file("deleted.txt", 3),
            file("grown.txt", 4),
            file("lettercase.txt", 5),
        ],
    );
    fs.insert_dir(r"D:\work\oldname", vec![file("inside-moved.txt", 6)]);
    fs.insert_dir(r"D:\work\gonefolder", vec![file("inside-gone.txt", 7)]);
    fs
}

fn size_of_hit(svc: &IndexService, query: &str) -> Option<u64> {
    svc.search(query, Clock::default(), 10, false)
        .first()
        .map(|h| h.size)
}

/// What happens to `D:\work` without the watcher seeing any of it.
fn change_unseen(fs: &FakeFs) {
    let work = Path::new(r"D:\work");
    fs.add_file(work, "created.txt", 10);
    fs.remove(work, "renamed-before.txt");
    fs.add_file(work, "renamed-after.txt", 2);
    fs.remove(work, "deleted.txt");
    fs.add_file(work, "grown.txt", 4000);
    fs.remove(work, "lettercase.txt");
    fs.add_file(work, "LetterCase.txt", 5);
    fs.remove_dir(&work.join("oldname"));
    fs.insert_dir(work.join("newname"), vec![file("inside-moved.txt", 6)]);
    fs.remove_dir(&work.join("gonefolder"));
    fs.insert_dir(
        work.join("newfolder").join("deeper"),
        vec![file("inside-new.txt", 8)],
    );
}

/// Search answers as `D:\work` is after [`change_unseen`].
fn wait_for_unseen(svc: &IndexService) {
    let is = |query: &'static str, paths: &'static [&'static str]| {
        wait(query, || found(svc, query) == paths);
    };
    is("created", &[r"D:\work\created.txt"]);
    is("renamed-after", &[r"D:\work\renamed-after.txt"]);
    is("renamed-before", &[]);
    is("deleted", &[]);
    is("lettercase", &[r"D:\work\LetterCase.txt"]);
    is("inside-moved", &[r"D:\work\newname\inside-moved.txt"]);
    is("oldname", &[]);
    is("gonefolder", &[]);
    is("inside-gone", &[]);
    is("inside-new", &[r"D:\work\newfolder\deeper\inside-new.txt"]);
    is("kept", &[r"D:\work\kept.txt"]);
    wait("the new size", || size_of_hit(svc, "grown") == Some(4000));
}

/// Something asked for D: again and again and was refused (31 times in the owner's log). What was
/// created, renamed, deleted or written meanwhile is found; nothing is built again and the other
/// drive isn't touched.
#[test]
fn a_drive_asked_for_and_refused_is_caught_up_alone() {
    let fs = two_drives_fs();
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, two_drives(), || {});
    wait("index built", || ready(&svc));
    assert_eq!(svc.rebuilds(), 1);
    // Listing the other drive would hang here for good.
    fs.hang(r"C:\");
    fs.hang(r"C:\Users");

    let before = fs.read_dir_calls();
    change_unseen(&fs);
    for _ in 0..31 {
        fs.reopen(Path::new(D));
    }
    wait_for_unseen(&svc);
    wait("caught up", || svc.shared.catch_ups.lock().is_done());

    assert_eq!(svc.rebuilds(), 1, "nothing is built again");
    assert!(svc.shared.scheduled.lock().is_none(), "nor later");
    assert!(
        (1..=3).contains(&svc.catch_ups()),
        "31 requests looked at together, not {} times",
        svc.catch_ups()
    );
    // 6 folders on D: now, each listed once per look, and a new folder's once more to record it.
    let listed = fs.read_dir_calls() - before;
    assert!(listed <= 40, "{listed} folders listed");
    assert_eq!(found(&svc, "home-note"), [r"C:\Users\me\home-note.txt"]);
    fs.release_all();
}

/// Changes the watcher did see are in the overlay, not in the index: comparing keeps them right,
/// and what was undone while it was closed goes.
#[test]
fn changes_seen_before_are_compared_too() {
    let fs = two_drives_fs();
    let work = Path::new(r"D:\work");
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, two_drives(), || {});
    wait("index built", || ready(&svc));
    let emit = |names: &[&str]| {
        fs.emit(
            Path::new(D),
            &WatchEvent::Changed(names.iter().map(|n| work.join(n)).collect()),
        );
    };
    fs.add_file(work, "seen-stays.txt", 1);
    fs.add_file(work, "seen-goes.txt", 1);
    fs.remove(work, "deleted.txt");
    emit(&["seen-stays.txt", "seen-goes.txt", "deleted.txt"]);
    wait("seen", || {
        found(&svc, "seen-").len() == 2 && found(&svc, "deleted").is_empty()
    });

    fs.remove(work, "seen-goes.txt");
    fs.add_file(work, "deleted.txt", 3);
    fs.reopen(Path::new(D));
    wait("the seen one gone again", || {
        found(&svc, "seen-") == [r"D:\work\seen-stays.txt"]
    });
    wait("the deleted one back", || {
        found(&svc, "deleted") == [r"D:\work\deleted.txt"]
    });
    assert_eq!(svc.rebuilds(), 1);
}

/// The watcher was closed while a rebuild ran and had already listed the folder: its result
/// lacks the change, so the drive is looked at after it.
#[test]
fn a_drive_reopened_during_a_rebuild_is_caught_up_after_it() {
    let fs = two_drives_fs();
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, two_drives(), || {});
    wait("index built", || ready(&svc));
    // The walk gets through D: and hangs on C:.
    fs.hang(r"C:\Users\me");
    let before = fs.read_dir_calls();
    svc.rebuild();
    // C:\, C:\Users, C:\Users\me (hung) and the 4 folders of D:.
    wait("D: walked", || fs.read_dir_calls() >= before + 7);
    std::thread::sleep(Duration::from_millis(50));
    change_unseen(&fs);
    fs.reopen(Path::new(D));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(svc.catch_ups(), 0, "not while the walk runs");
    fs.release_all();
    wait("rebuilt", || svc.rebuilds() == 2 && ready(&svc));
    wait_for_unseen(&svc);
}

/// The drive is still locked when its turn comes: asked again until it can be listed.
#[test]
fn a_drive_that_cannot_be_listed_yet_is_tried_again() {
    let fs = two_drives_fs();
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, two_drives(), || {});
    wait("index built", || ready(&svc));
    let root = PathBuf::from(D);
    // As if locked: listing it fails, though what is below is there.
    fs.remove_dir(&root);
    fs.reopen(&root);
    std::thread::sleep(Duration::from_millis(150));
    assert_eq!(svc.catch_ups(), 0);
    assert_eq!(
        found(&svc, "kept"),
        [r"D:\work\kept.txt"],
        "a locked drive loses nothing"
    );

    fs.insert_dir(r"D:\work", vec![file("created.txt", 10), file("kept.txt", 1)]);
    wait("found once it can be listed", || {
        found(&svc, "created") == [r"D:\work\created.txt"]
    });
    wait("the others gone", || found(&svc, "grown").is_empty());
    assert_eq!(found(&svc, "kept"), [r"D:\work\kept.txt"]);
    assert_eq!(svc.rebuilds(), 1);
}

/// A saved index and a computer in use, for the refresh tests below.
struct Aged {
    fs: Arc<FakeFs>,
    svc: IndexService,
    idle: Arc<AtomicBool>,
    _tmp: tempfile::TempDir,
}

/// The index was saved by an earlier run and is too old at once (`refresh_after` zero).
fn aged(tag: &str) -> Aged {
    let (_, cache, tmp) = temp_cache(tag);
    let fs = two_drives_fs();
    let aged = || IndexOptions {
        refresh_after: Duration::ZERO,
        cache: Some(cache.clone()),
        ..two_drives()
    };
    {
        let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, aged(), || {});
        wait("first build", || ready(&svc));
    }
    let idle = Arc::new(AtomicBool::new(false));
    let asked = Arc::clone(&idle);
    let svc = IndexService::start_when_idle(
        Arc::clone(&fs) as Arc<dyn Fs>,
        aged(),
        Arc::new(move || asked.load(Ordering::Relaxed)),
        || {},
    );
    wait("loaded", || ready(&svc));
    Aged {
        fs,
        svc,
        idle,
        _tmp: tmp,
    }
}

/// The daily refresh doesn't start while the computer is in use. Search keeps following changes
/// meanwhile, and those made before the walk, during it and after it are all found.
#[test]
fn the_refresh_waits_for_an_idle_computer_and_misses_nothing() {
    let Aged {
        fs,
        svc,
        idle,
        _tmp,
    } = aged("idle");
    let work = Path::new(r"D:\work");
    let changed = |names: &[&str]| {
        fs.emit(
            Path::new(D),
            &WatchEvent::Changed(names.iter().map(|n| work.join(n)).collect()),
        );
    };
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(svc.rebuilds(), 0, "in use: not walked");

    // Before the refresh.
    fs.add_file(work, "early-new.txt", 1);
    fs.remove(work, "deleted.txt");
    changed(&["early-new.txt", "deleted.txt"]);
    wait("followed while waiting", || {
        found(&svc, "early-new").len() == 1 && found(&svc, "deleted").is_empty()
    });
    assert_eq!(svc.rebuilds(), 0);

    // The walk lists D: and hangs on C:; then D: changes.
    fs.hang(r"C:\Users\me");
    let before = fs.read_dir_calls();
    idle.store(true, Ordering::Relaxed);
    wait("D: walked", || fs.read_dir_calls() >= before + 7);
    std::thread::sleep(Duration::from_millis(50));
    fs.add_file(work, "during-new.txt", 1);
    fs.remove(work, "renamed-before.txt");
    fs.add_file(work, "renamed-after.txt", 2);
    fs.remove(work, "kept.txt");
    changed(&[
        "during-new.txt",
        "renamed-before.txt",
        "renamed-after.txt",
        "kept.txt",
    ]);
    // In use again: a walk that started goes on.
    idle.store(false, Ordering::Relaxed);
    fs.release_all();
    wait("refreshed", || svc.rebuilds() == 1 && ready(&svc));
    assert_eq!(svc.last_rebuild(), Some(Rebuild::Stale));

    fs.add_file(work, "late-new.txt", 1);
    changed(&["late-new.txt"]);
    let is = |query: &'static str, paths: &'static [&'static str]| {
        wait(query, || found(&svc, query) == paths);
    };
    is("early-new", &[r"D:\work\early-new.txt"]);
    is("deleted", &[]);
    is("during-new", &[r"D:\work\during-new.txt"]);
    is("renamed-before", &[]);
    is("renamed-after", &[r"D:\work\renamed-after.txt"]);
    is("kept", &[]);
    is("late-new", &[r"D:\work\late-new.txt"]);
}

/// A computer that is never idle still gets its refresh, `REFRESH_LATEST` after it was due.
#[test]
fn the_refresh_does_not_wait_forever() {
    let aged = aged("latest");
    std::thread::sleep(Duration::from_millis(200));
    assert_eq!(aged.svc.rebuilds(), 0);
    wait("refreshed though in use", || aged.svc.rebuilds() >= 1);
    assert_eq!(aged.svc.last_rebuild(), Some(Rebuild::Stale));
}

/// A watcher that loses events in a burst schedules one rebuild, whatever their number.
#[test]
fn lost_events_schedule_one_rebuild() {
    let fs = two_drives_fs();
    let svc = IndexService::start(Arc::clone(&fs) as Arc<dyn Fs>, two_drives(), || {});
    wait("index built", || ready(&svc));
    for _ in 0..31 {
        fs.emit(Path::new(D), &WatchEvent::Rescan);
    }
    wait("rebuilt once", || svc.rebuilds() == 2 && ready(&svc));
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(svc.rebuilds(), 2);
}
