# Kōon Notes

[![CI](https://github.com/egehansimarikk/Koon_Notes/actions/workflows/ci.yml/badge.svg)](https://github.com/egehansimarikk/Koon_Notes/actions/workflows/ci.yml)
[![License: GPL v3](https://img.shields.io/badge/license-GPL--3.0-blue.svg)](LICENSE)

Fast, lightweight Markdown notes for Kōon OS and other Linux desktops.
Rust + [Slint](https://slint.dev), styled with the shared Material You 3
library `koon-m3`.

Notes are plain `.md` files in a folder. No database, no cloud, no accounts.

> **Türkçe özet:** Kōon Notes, Kōon OS ve diğer Linux masaüstleri için hızlı ve
> hafif bir Markdown not uygulamasıdır. Notlar bir klasördeki sade `.md`
> dosyalarıdır; veritabanı, bulut veya hesap yoktur. Arayüz İngilizce ve
> Türkçe olarak gelir. Kurulum ve derleme adımları aşağıda İngilizce
> anlatılmıştır.

## Features

* **Local-first Markdown.** One note is one `.md` file with a small YAML
  frontmatter (`title`, `pinned`). Obsidian, Kate or Syncthing can handle the
  folder without any index.
* **Atomic auto-save.** Typing is saved 450 ms after the last key, through a
  temporary file and a rename, so a crash never leaves a half-written note.
  A failed write is retried.
* **Trash and undo.** Deleted notes go to `.trash/` inside the notes folder and
  can be restored right away from the undo toast. The trash is only emptied by
  you.
* **Material You 3 theming.** Multiple accent colors, with system, light and
  dark modes.
* **English and Turkish** interface.
* Search, pinning, word count and export to your Documents folder.
* Wayland first (KDE Plasma, Wayfire), with an X11 fallback.

## Screenshots

<!-- Replace these placeholders with real screenshots (e.g. docs/screenshots/*.png). -->

| Light | Dark |
| --- | --- |
| _screenshot coming soon_ | _screenshot coming soon_ |

## Installation

Download the package for your system from the
[latest release](https://github.com/egehansimarikk/Koon_Notes/releases/latest).
Every release ships a `SHA256SUMS.txt`; check your download with
`sha256sum -c --ignore-missing SHA256SUMS.txt`.

Releases are built for x86_64 Linux. Replace `X.Y.Z` with the version number.

### Debian, Ubuntu and derivatives (`.deb`)

```sh
sudo apt install ./koon-notes_X.Y.Z_amd64.deb
```

### Fedora, openSUSE and derivatives (`.rpm`)

```sh
sudo dnf install ./koon-notes-X.Y.Z-1.x86_64.rpm
```

### Portable (`.tar.gz`)

```sh
tar xf koon-notes-X.Y.Z-x86_64-linux.tar.gz
cd koon-notes-X.Y.Z-x86_64-linux
./koon-notes
```

The archive also holds the desktop entry and icon. To add the app to your
launcher:

```sh
install -Dm755 koon-notes ~/.local/bin/koon-notes
install -Dm644 assets/koon-notes.desktop ~/.local/share/applications/koon-notes.desktop
install -Dm644 assets/koon-notes.svg ~/.local/share/icons/hicolor/scalable/apps/koon-notes.svg
```

## Building from source

You need Rust 1.95 or newer (the Slint 1.19 requirement) and the usual Slint
build libraries. On Debian or Ubuntu:

```sh
sudo apt install build-essential pkg-config libfontconfig1-dev libfreetype-dev \
    libwayland-dev libxkbcommon-dev libxkbcommon-x11-dev libx11-dev libxcb1-dev \
    libxcursor-dev libxrandr-dev libxi-dev libegl1-mesa-dev libgl1-mesa-dev
```

`koon-m3` and `koon-i18n` are fetched by Cargo from the
[`koon-apps`](https://github.com/egehansimarikk/koon-apps) repository at a fixed
tag, so nothing else has to be checked out:

```sh
cargo run --release          # build and start
cargo test                   # unit tests and headless UI tests
cargo clippy --all-targets
```

`build.rs` finds `koon-m3`'s Slint files (`@koon`) in the checkout Cargo
resolved. To use a different copy of that folder, set
`KOON_M3_UI=/path/to/crates/koon-m3/ui`.

### Developing `koon-m3` alongside

Contributors who change `koon-m3` locally can point Cargo at their checkout
without touching this repository's `Cargo.toml`. Create `.cargo/config.toml`
(it is git-ignored; do not commit it) next to `Cargo.toml`:

```toml
[patch."https://github.com/egehansimarikk/koon-apps"]
koon-m3 = { path = "../koon-apps/crates/koon-m3" }
koon-i18n = { path = "../koon-apps/crates/koon-i18n" }
```

`build.rs` follows the patch automatically. Remove the file to go back to the
tagged release.

## Usage

```sh
koon-notes                    # your notes folder
koon-notes ~/Obsidian/Vault   # use a folder for this session
koon-notes ~/notes/todo.md    # that folder, with todo.md opened
```

The window's Wayland app ID is `koon-notes`, matching `StartupWMClass` in the
desktop entry.

### Keyboard shortcuts

| Keys | Action |
| --- | --- |
| `Ctrl+N` | New note, cursor in the title |
| `Ctrl+F`, `Ctrl+K` | Search |
| `Ctrl+S` | Save now (it also saves by itself 450 ms after you stop typing) |
| `Ctrl+Shift+P` | Pin or unpin the open note |
| `Esc` | Clear the search and return to the note |

### Where things are

| What | Where |
| --- | --- |
| Notes | `$XDG_DATA_HOME/koon-notes/` (`~/.local/share/koon-notes/`) |
| Deleted notes | `<notes folder>/.trash/` — emptied by you, never automatically |
| Settings | `$XDG_CONFIG_HOME/koon-notes/config.toml` |
| Exports | your Documents folder (`XDG_DOCUMENTS_DIR`), never overwriting |

```toml
# config.toml — every key is optional
notes_dir = "/home/me/.local/share/koon-notes"
theme = "system"          # "system", "light" or "dark"
show_word_count = true
```

The theme button at the bottom of the sidebar cycles system → light → dark and
saves the choice. A config file that cannot be parsed is copied to
`config.toml.bad` and the defaults are used.

### Note files

```markdown
---
title: "Shopping list"
pinned: true
---
Body in plain Markdown.
```

* The file name (`20261218-153012.md`) is the note's permanent ID; changing the
  title never renames the file.
* `title` and `pinned` live in the frontmatter, so a file is complete by itself.
  Other frontmatter keys (`tags`, `aliases`, …) are kept as they are.
* "Updated" is the file's modification time. Pinning does not change it.
* A `.md` file with no `title` is shown under its file name.
* Only `*.md` files directly inside the folder are notes. Files that cannot be
  read as UTF-8 are skipped, reported once, and never touched.

## Not planned for 0.1

Cloud sync, accounts, plugins, nested folders, rich-text editing.

## Contributing

Bug reports and feature requests are welcome through the
[issue templates](https://github.com/egehansimarikk/Koon_Notes/issues/new/choose).
Before opening a pull request, read [CLAUDE.md](CLAUDE.md): it holds the
architecture notes and the rules every change follows.

## License

Kōon Notes is free software, released under the
[GNU General Public License v3.0](LICENSE) (`GPL-3.0-or-later`).
