# CLAUDE.md

Engineering guide for contributors, human or AI. See [README.md](README.md) for
what the app does and how to use it.

## Architecture

Rust + Slint, Linux only, Wayland first with X11 fallback. Single binary
`koon-notes`.

```
src/main.rs      CLI parsing (FOLDER | FILE.md | --help | --version), starts the window
src/app.rs       All app state in one struct, changed by messages (koon-m3's
                 message → state → window loop). Slint callbacks only send messages.
src/store.rs     Plain-Markdown storage: Note, Store (in-memory, no disk I/O except
                 exists() checks), Job and Worker (the writer thread)
src/settings.rs  config.toml, directories, theme mode and accent
src/strings.rs   Every user-visible sentence, per language (EN, TR)
ui/main.slint    The UI; ui/icons/ has the SVG icons
build.rs         Compiles ui/main.slint and locates koon-m3's `@koon` Slint library
assets/          .desktop file and SVG icon (packaged by the release workflow)
```

* **Single writer thread.** The UI thread never waits for the disk. `Store`
  returns changes as `Job`s and hands them to one `Worker` thread that runs them
  in order, so a late save can never overtake a delete. Closing the window waits
  for the worker to drain.
* **450 ms debounce.** `app::DEBOUNCE`. Each edit starts a timer tagged with a
  generation number; only the timer of the newest edit writes. Switching notes,
  `Ctrl+S` and closing write immediately. A failed write is retried after 5 s.
* **Atomic writes.** Write to a temporary file, then rename. Deleted notes move
  to `.trash/`, which is never emptied automatically.
* **Frontmatter rules.** A note is `<id>.md` directly in the notes folder; the
  id (a timestamp) is permanent and the file is never renamed when the title
  changes. `title` and `pinned` are the only keys the app owns; every other
  frontmatter key must be preserved verbatim on save. "Updated" is the file's
  mtime, never a key. Files that are not valid UTF-8 are skipped and never
  touched. No sidecar index files.
* **koon-m3 is a git dependency.** `koon-m3`, `koon-i18n` and `koon-ipc` come
  from `https://github.com/egehansimarikk/koon-apps` at one tag (currently
  `v0.2.1`); keep all three on the same tag. `build.rs` locates koon-m3's `ui`
  folder through `cargo metadata`, so it follows a `[patch]` automatically. For a
  different copy, set `KOON_M3_UI=/path/to/crates/koon-m3/ui`. For local
  koon-m3 development use an uncommitted `.cargo/config.toml` (git-ignored) with
  `[patch."https://github.com/egehansimarikk/koon-apps"]` path entries; see the
  README.

## Strict rules

1. **Version bumps are patch-only** (0.1.0 → 0.1.1) unless the maintainer says
   otherwise. A bump touches `Cargo.toml`, `Cargo.lock` and `CHANGELOG.md`
   together. Releases are cut by pushing a `vX.Y.Z` tag, which must match
   `Cargo.toml`.
2. **Keep EN and TR in sync in `src/strings.rs`.** Every key added, renamed or
   removed in one table must be changed in the other in the same commit.
3. **No heavy dependencies.** The app is meant to start fast and stay small.
   Think twice before adding a crate; prefer `std`. Do not add async runtimes,
   web stacks, or databases. Keep Slint's feature set aligned with koon-apps so
   Slint is built only once.
4. Do not add `unsafe` (`unsafe_code = "deny"`) and do not leave clippy
   warnings.
5. Never make the UI thread wait for the disk, and never write note files
   non-atomically.
6. User-facing docs live in `README.md`; update it when behavior or shortcuts
   change.

## Verify before you commit

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

CI (`.github/workflows/ci.yml`) runs the same three commands on Ubuntu 24.04.
