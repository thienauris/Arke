//! Rustkey engine: Vietnamese input transforms. Pure `std`, no OS
//! dependencies, so it builds and tests without macOS.

mod abbreviations;
mod auto_restore;
mod buffer;
mod telex;
mod tone;

pub use abbreviations::{AbbreviationError, Abbreviations, BUILTIN_TSV};
pub use buffer::Engine;

/// The engine's version, taken from `Cargo.toml`.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

/// One key the shell (or the CLI) sends to the engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Key {
    /// A printable character as typed on the keyboard.
    Char(char),
    Backspace,
    Escape,
    Space,
    Enter,
}

/// How keys add marks: Telex letters (`aa`, `s`) or VNI digits (`a6`, `a1`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum InputMethod {
    #[default]
    Telex,
    Vni,
}

/// Where the tone mark sits in a diphthong such as `oa`, `oe` or `uy`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ToneStyle {
    /// Old (UniKey default) style: `hòa`, `khỏe`.
    Old,
    /// New style: `hoà`, `khoẻ`.
    New,
}
