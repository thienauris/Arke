//! What Arke's memory goes to, in `arke.log`: the process's private bytes and working set, the
//! heap Rust allocated, the GPU memory the driver gives this process, and what the big parts hold
//! (the search indexes, the Launcher's content index, the thumbnail caches). Written 5 minutes
//! after the start, then every 30 minutes, and when asked (`{"v":1,"cmd":"memory"}`).
//!
//! The heap is counted by [`Counting`], the global allocator: it passes everything to the system
//! allocator and keeps one running total. Private bytes minus the heap is what the system and the
//! drivers hold for Arke (GPU buffers on a computer whose graphics share the main memory, thread
//! stacks, loaded DLLs' data).

use std::alloc::{GlobalAlloc, Layout, System};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use serde_json::{Value, json};

/// The system allocator, counting the bytes it holds for Rust.
pub(crate) struct Counting;

static HEAP: AtomicUsize = AtomicUsize::new(0);

// SAFETY: every call goes to the system allocator unchanged; only a counter is kept beside it.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's guarantees, passed on.
        let p = unsafe { System.alloc(layout) };
        if !p.is_null() {
            HEAP.fetch_add(layout.size(), Ordering::Relaxed);
        }
        p
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: the caller's guarantees, passed on.
        let p = unsafe { System.alloc_zeroed(layout) };
        if !p.is_null() {
            HEAP.fetch_add(layout.size(), Ordering::Relaxed);
        }
        p
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        // SAFETY: the caller's guarantees, passed on.
        unsafe { System.dealloc(ptr, layout) };
        HEAP.fetch_sub(layout.size(), Ordering::Relaxed);
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        // SAFETY: the caller's guarantees, passed on.
        let p = unsafe { System.realloc(ptr, layout, new_size) };
        if !p.is_null() {
            HEAP.fetch_add(new_size, Ordering::Relaxed);
            HEAP.fetch_sub(layout.size(), Ordering::Relaxed);
        }
        p
    }
}

/// Bytes the heap holds for Rust now.
pub(crate) fn heap_bytes() -> usize {
    HEAP.load(Ordering::Relaxed)
}

fn mb(bytes: u64) -> f64 {
    (bytes as f64 / 1e5).round() / 10.0
}

/// The numbers any thread can read, in MB.
pub(crate) fn snapshot() -> Value {
    let (peak_working, working, peak_private, private) =
        crate::platform::sys::memory_use().unwrap_or_default();
    let (gpu_local, gpu_shared) = crate::platform::sys::gpu_memory().unwrap_or_default();
    let (index_heap, index_items) = crate::global_search::memory_use();
    json!({
        "private_mb": mb(private),
        "peak_private_mb": mb(peak_private),
        "working_set_mb": mb(working),
        "peak_working_set_mb": mb(peak_working),
        "heap_mb": mb(heap_bytes() as u64),
        "gpu_dedicated_mb": mb(gpu_local),
        "gpu_shared_mb": mb(gpu_shared),
        "search_index_heap_mb": mb(index_heap as u64),
        "search_index_items": index_items,
        "launcher_content_mb": mb(crate::launcher::content_memory() as u64),
        "thumbnails_compressed_mb": mb(crate::media::thumb_cache().memory_bytes() as u64),
    })
}

/// [`snapshot`] with what only the UI thread knows, as one log line.
pub(crate) fn log(cx: &gpui::App, why: &str) -> Value {
    let mut report = snapshot();
    if let Some(store) = crate::media::MediaStore::existing(cx) {
        let store = store.read(cx);
        report["images_decoded_mb"] = json!(mb(store.decoded_bytes() as u64));
        report["images_decoded"] = json!(store.loaded_count());
    }
    report["path_images_mb"] = json!(mb(crate::path_image::bytes(cx) as u64));
    report["windows"] = json!(cx.windows().len());
    log::info!("memory ({why}): {report}");
    report
}

/// The report 5 minutes after the start, then every 30 minutes.
pub(crate) fn watch(cx: &mut gpui::App) {
    cx.spawn(async move |cx| {
        let mut wait = Duration::from_secs(5 * 60);
        loop {
            cx.background_executor().timer(wait).await;
            cx.update(|cx| {
                log(cx, "every 30 minutes");
            });
            wait = Duration::from_secs(30 * 60);
        }
    })
    .detach();
}
