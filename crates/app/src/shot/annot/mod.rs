//! The annotation editor of Shot (FlameSharp's panel.go and objects.go): the tools, the objects
//! they draw, undo/redo, and the picture those objects make on a screenshot.
//!
//! * `tool`: Flameshot's tool numbers, names, default shortcuts, shortcut matching, colors.
//! * `object`: one drawn layer and its geometry (bounds, hit test, arrow shape, snapping).
//! * `doc`: the objects, history and the drawing state machine (pointer/keys in, objects out).
//! * `raster`: draws the objects onto an image on the CPU, for Copy / Save / Pin and the self-test.
//! * `text`: GDI text for that picture.
//! * `view`: the GPUI element that shows a capture with its annotations and takes the input.
//! * `selftest`: `arke.exe --shot-annot-selftest`.

pub(crate) mod doc;
pub(crate) mod geom;
pub(crate) mod object;
pub(crate) mod raster;
pub(crate) mod selftest;
pub(crate) mod text;
pub(crate) mod tool;
pub(crate) mod view;
pub(crate) mod window;

pub(crate) use doc::Doc;
pub(crate) use object::Object;
pub(crate) use tool::Tool;

/// `arke.exe --shot-annot-selftest [report-file]`.
pub(crate) const SELFTEST_ARG: &str = "--shot-annot-selftest";
/// `arke.exe --shot-editor-selftest [report-file]`: the editor in a window.
pub(crate) const WINDOW_SELFTEST_ARG: &str = "--shot-editor-selftest";
