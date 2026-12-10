//! `arke.exe --clip-selftest-import <folder>`: the real EdgeDrop history taken over into
//! `folder\data`, as Clip's first run does it. EdgeDrop's files are only read. The report
//! holds counts, never what was copied.

use std::path::Path;
use std::process::ExitCode;

use crate::clip::model::{self, ClipKind};
use crate::clip::store::{ClipStore, dpapi, import_edgedrop};

pub(super) fn run(dir: &Path) -> ExitCode {
    let data = dir.join("data");
    let _ = std::fs::remove_dir_all(&data);
    let Some(old) = model::edgedrop_dir().filter(|d| d.join("items.json").is_file()) else {
        return finish(dir, false, "no EdgeDrop history on this PC".into());
    };
    let before = std::fs::read(old.join("items.json")).unwrap_or_default();
    import_edgedrop(&old, &data);
    let store = ClipStore::open_with(&data, Some(dpapi));
    let count = |kind| store.items().iter().filter(|i| i.kind == kind).count();
    let pinned = store.items().iter().filter(|i| i.pinned).count();
    let missing_pictures = store
        .items()
        .iter()
        .flat_map(|i| i.data.image_refs())
        .filter(|r| {
            !crate::clip::images::image_path(&store.images_dir(), &r.image_id, &r.ext).is_file()
        })
        .count();
    let text = format!(
        "imported {} items ({} text, {} picture, {} picture sets, {} files), {pinned} pinned, \
         {missing_pictures} pictures missing",
        store.items().len(),
        count(ClipKind::Text),
        count(ClipKind::Image),
        count(ClipKind::ImageCollection),
        count(ClipKind::Files),
    );
    // EdgeDrop may be running and saving; Clip itself never writes there.
    let same = std::fs::read(old.join("items.json")).unwrap_or_default() == before;
    let text = format!("{text}\nEdgeDrop's index unchanged meanwhile: {same}");
    finish(dir, !store.items().is_empty(), text)
}

fn finish(dir: &Path, ok: bool, what: String) -> ExitCode {
    let text = format!("clip import: {}\n{what}\n", if ok { "PASS" } else { "FAIL" });
    println!("{text}");
    if let Err(err) = std::fs::write(dir.join("report.txt"), &text) {
        eprintln!("clip selftest: {err}");
    }
    if ok {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    }
}
