# Clip: API của phần lõi (cho phần UI và native)

Nhánh `hd/clip-core`. `panel.rs` và `native.rs` hiện chỉ là file rỗng giữ chỗ: phần UI/native thay bằng file của mình.

## Cách ghép

```rust
let dir = model::data_dir()?;                       // %APPDATA%\Arke\clip (ARKE_CLIP_DIR để test)
let mut settings = model::Settings::load(&dir);
let mut store = store::ClipStore::open(&dir);       // lần đầu tự nhập %APPDATA%\edge-drop-desktop
model::clean_temp(&dir);
store.set_limit(settings.limit());
if settings.clear_unpinned_on_restart { store.clear_unpinned(); }
store.prune_expired(settings.auto_delete_hours);    // gọi lại mỗi phút và trước mỗi add
// luồng nền: images::backfill_thumbs(&store.images_dir())

let (tx, rx) = flume::unbounded();
let watcher = clipboard::watch(tx)?;                // thread riêng, đã debounce 250 ms
watcher.set_paused(settings.incognito);
// foreground executor: while let Ok(data) = rx.recv_async().await {
//     store.prune_expired(h); store.add(data); /* hiện chỉ báo */ }
```

- Copy một thẻ: `clipboard::write(&item)?; store.add(item.data.clone());` (watcher không báo lại thứ Clip tự ghi, không cần tạm dừng).
- Paste (native): `clipboard::write(&item)?`, đóng panel, chờ 60 ms, gửi Ctrl+V.
- Xoá: `if let Some(it) = store.remove(id) { if clipboard::matches(&it.data) { clipboard::clear() } }`.
- Đang lọc theo chip mà bấm "xoá hết": `remove` từng mục khớp `Filter`; không lọc: `clear_unpinned(); clipboard::clear()`.
- Gộp lỗi: `if let Err(e) = store.merge(a, b) { if let Some(msg) = e.message() { toast(msg) } }`.
- `capture`, `write_image*`, `stage*`, `thumb_of_file` đọc/giải mã ảnh: đừng gọi trên luồng UI nếu tránh được.

## model

```rust
struct ImageRef { image_id: String, width: u32, height: u32, bytes: u64, ext: String }
enum ItemData { Text { text: String, html: Option<String>, is_url: bool, is_color: bool },
                Image(ImageRef), ImageCollection { images: Vec<ImageRef> }, Files { paths: Vec<String> } }
ItemData::text(impl Into<String>, Option<String>) -> ItemData
ItemData::files(impl IntoIterator<Item = impl Into<String>>) -> ItemData
fn kind(&self) -> ClipKind;  fn image_refs(&self) -> &[ImageRef];  fn signature(&self) -> String;  fn is_image_like(&self) -> bool
enum ClipKind { Text, Image, ImageCollection, Files }
struct ClipItem { id: String, kind: ClipKind, created: i64 /* unix ms */, pinned: bool, data: ItemData, hits: u32 }
ClipItem::new(ItemData);  fn set_data(&mut self, ItemData)
struct DragRequest { id: String, paths: Vec<String>, image_id: Option<String>, before: bool };  fn is_subitem(&self) -> bool
enum Filter { All, Text, Links, Images, Files };  Filter::ALL;  fn key(self) -> &'static str;  fn matches(self, &ItemData) -> bool
struct RectI { x, y, width, height: i32 }
struct Settings { hot_zone_height: f64, hot_zone_width: i32, history_limit: i64, panel_height: f64, incognito, launch_at_login, reduce_motion,
  clear_unpinned_on_restart: bool, auto_delete_hours: f64, ui_style: String, tutorial_completed: bool, stick_position: String,
  stick_display_id: Option<i64>, stick_display_work_area: Option<RectI>, stick_display_scale_factor: Option<f64>, bounce_animation,
  suppress_in_fullscreen, show_copy_indicator: bool, copy_indicator_style: String, vertical_offset: f64, trigger_alignment: String,
  show_edge_location_hint, sound_effects: bool, last_seen_changelog_version: Option<String>, hover_activation: bool,
  font_size_scale: f64, auto_updates: bool, language: String, background_color: String, custom_colors: Vec<String> }
Settings::default();  Settings::load(&Path);  fn save(&self, &Path) -> io::Result<()>;  fn clamp(&mut self);  fn is_right(&self) -> bool;  fn limit(&self) -> usize
const MAX_CUSTOM_COLORS: usize
fn normalize_hex(&str) -> Option<String>
fn now_ms() -> i64;  fn new_id() -> String;  fn content_id(&[u8]) -> String;  fn to_base36(u64) -> String
fn data_dir() -> Option<PathBuf>;  fn edgedrop_dir() -> Option<PathBuf>;  fn images_dir(&Path) -> PathBuf;  fn temp_dir(&Path) -> PathBuf
fn clean_temp(&Path);  fn is_internal_path(&str) -> bool
```

## store

```rust
const MAX_STACK: usize = 10;  const MAX_HTML_BYTES: usize = 65536;  const DEFAULT_LIMIT: usize = 500;
ClipStore::open(impl Into<PathBuf>) -> ClipStore
ClipStore::open_default() -> Option<ClipStore>
ClipStore::open_with(impl Into<PathBuf>, Option<Codec>) -> ClipStore      // None = JSON thường (test)
fn items(&self) -> &[ClipItem]                                             // mới nhất trước
fn get(&self, &str) -> Option<&ClipItem>
fn search(&self, &str, Option<ClipKind>) -> Vec<&ClipItem>
fn add(&mut self, ItemData) -> String /* id */
fn remove(&mut self, &str) -> Option<ClipItem>
fn pin(&mut self, &str, bool)
fn clear_unpinned(&mut self)
fn prune_expired(&mut self, hours: f64) -> bool
fn set_limit(&mut self, usize) -> bool;  fn limit(&self) -> usize
fn merge(&mut self, source: &str, target: &str) -> Result<(), MergeError>   // MergeError::message() -> Option<&str>
fn split(&mut self, &DragRequest) -> bool
fn add_files(&mut self, &[String]) -> usize /* số chồng; > 1 thì toast */
fn dir(&self) -> &Path;  fn images_dir(&self) -> PathBuf;  fn image_path(&self, id: &str, ext: &str) -> PathBuf;  fn persist(&self)
fn import_edgedrop(old: &Path, new: &Path)
fn dpapi(&[u8], encrypt: bool) -> Option<Vec<u8>>
```

## clipboard

```rust
fn watch(flume::Sender<ItemData>) -> io::Result<Watcher>
fn watch_in(images_dir: PathBuf, flume::Sender<ItemData>) -> io::Result<Watcher>
Watcher: Clone;  fn set_paused(&self, bool);  fn is_paused(&self) -> bool;  fn stop(self)
fn capture(images_dir: &Path) -> Result<Option<ItemData>, Busy>
fn matches(&ItemData) -> bool
fn clear()
fn write(&ClipItem) -> Result<(), WriteError>
fn write_data(&ItemData, images_dir: &Path) -> Result<(), WriteError>
fn write_text(&str, html: Option<&str>) -> Result<(), WriteError>
fn write_files(&[String]) / write_paths(&[String]) / write_image_files(&[String]) -> Result<(), WriteError>
fn write_image(&Path) -> Result<(), WriteError>
```

Một thẻ con (1 tệp trong nhóm / 1 ảnh trong bộ): `write_paths(&[path])` / `write_image(&store.image_path(id, ext))`.

## images

```rust
const THUMB_SIZE: u32 = 240;  const THUMB_CACHE_MAX: usize = 64;
fn image_path(dir, id, ext) -> PathBuf;  fn thumb_path(dir, id) -> PathBuf       // <images>/<id>.thumb.png
fn stage(dir, id, bytes, ext) -> io::Result<()>;  fn stage_pixels(dir, &RgbaImage) -> io::Result<ImageRef>;  fn remove(dir, id)
fn dims(&[u8]) -> Option<(u32, u32)>;  fn decode_fit(&[u8], max: u32) -> Option<RgbaImage>;  fn encode_png(&RgbaImage) -> Option<Vec<u8>>
fn write_thumb(&[u8], dest: &Path) -> bool;  fn thumb_of_file(&Path) -> Option<RgbaImage>;  fn backfill_thumbs(dir) -> usize
fn dib_bytes(&RgbaImage) -> Vec<u8>;  fn file_to_dib(&Path) -> Option<Vec<u8>>;  fn dib_to_image(&[u8]) -> Option<RgbaImage>
Lru<V: Clone>::default() / new(max);  fn get_or_load(&mut self, key, FnOnce() -> Option<V>) -> Option<V>;  invalidate(prefix);  clear();  len()
```

## format

```rust
fn preview_text(&str, max: usize) -> String;  fn format_bytes(u64) -> String;  fn relative_time(then_ms, now_ms) -> String   // tiếng Việt
fn basename(&str) -> &str;  fn ext_of(&str) -> String;  fn is_image_path(&str) -> bool;  fn is_internal_hash_path(&str) -> bool
fn image_display_name(path: &str, created_ms: i64) -> String
enum FileKind { Pdf, Word, Excel, Powerpoint, Archive, Text, Code, Audio, Video, Image, File }
FileKind::of(&str);  fn color(self) -> u32;  fn label(self) -> &'static str;  fn icon(self) -> &'static str   // tên lucide
fn is_url_text(&str) -> bool;  fn is_color_hex(&str) -> bool
struct Monitor { id: i64, bounds: RectI, work_area: RectI, scale: f64, is_primary: bool, friendly: String }
fn resolve_display(&[Monitor], id: Option<i64>, saved_work_area: Option<RectI>, saved_scale: Option<f64>, current: Option<(i32, i32)>) -> Option<&Monitor>
struct Blade { panel_h, mid_y, panel_top, panel_bottom, trigger_h, trigger_top, trigger_bottom: f64 }
fn blade_layout(window_h, panel_fraction, vertical_offset, hot_zone: f64, alignment: &str) -> Blade
```
