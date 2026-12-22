# rustkey-engine (vendored)

The Vietnamese input engine of [Rustkey](https://github.com/bigin-guild/rustkey), copied from
`rust/engine` at commit `c8bfea8` ("Site: Rustkey 0.5.12 (#157)"). GNU General Public License
v3.0, see `LICENSE`.

Arke's Typing feature (`crates/app/src/ime`) calls it from Rust.

Differences from upstream:

- `src/bin/rustkey.rs` (the command line tool) and its test `tests/cli.rs` are not included.
- `tests/performance.rs` (timing limits meant for the author's machine) is not included.
- `Cargo.toml` adds `license`, `publish = false` and `doctest = false`.

- `src/buffer.rs` (`end_word_with`), changed by Arke on 2026-12-22: a doubled `w` that took its
  own horn or breve off counts as an undo key, like a doubled tone key, so `dowwnload` (the
  screen shows `download`) ends as `download` instead of the keys. Rows for it were added to
  `tests/corpus/undo_english.tsv`.

Nothing else is changed: the rest of `src`, `data` and the other tests and corpora are byte for
byte upstream's. To update, copy the same folders from a newer commit, carry the change above
over if upstream lacks it, and change the commit here and in `THIRD_PARTY_NOTICES.md`.
