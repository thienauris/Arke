//! Launcher providers ported from Tinycast (owner's own project): calculator, unit and currency
//! conversion, emoji, snippets and quicklinks.
//!
//! Everything but `host_win` is pure: a provider turns the typed text into [`Item`]s whose
//! [`Action`] is plain data, and the host runs it. A different palette shell only needs a thin
//! adapter from [`Provider`] to its own trait.

mod calc;
mod emoji;
mod item;
mod quicklinks;
mod rates;
mod snippets;
mod text;
mod units;
mod usage;

#[cfg(windows)]
pub mod host_win;

pub use calc::{CalcProvider, calc};
pub use emoji::{EMOJI_PREFIX, EmojiProvider};
pub use item::{Action, Item, Provider};
pub use quicklinks::{Quicklink, QuicklinkProvider, default_quicklinks, split_quicklink};
pub use rates::{RATES_URL, Rates};
pub use snippets::{LocalTime, Snippet, SnippetProvider, default_snippets};
pub use text::{fmt_num, match_item, norm, score};
pub use units::{ConvResult, format_conv, try_convert};
pub use usage::Usage;
