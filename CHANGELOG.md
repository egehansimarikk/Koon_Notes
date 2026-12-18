# Changelog

All notable changes to this project are documented in this file.

The format is based on [Keep a Changelog](https://keepachangelog.com/en/1.1.0/),
and this project adheres to [Semantic Versioning](https://semver.org/spec/v2.0.0.html).

## [Unreleased]

## [0.1.0] - 2026-12-18

Initial MVP release.

### Added

- Local-first notes stored as plain Markdown files with a minimal YAML
  frontmatter (`title`, `pinned`); unknown frontmatter keys are preserved.
- Auto-save 450 ms after the last keystroke, written atomically by a single
  writer thread, with automatic retry after a failed write.
- Trash with undo: deleted notes move to `.trash/` and can be restored.
- Search, pinning, word count and export.
- English and Turkish interface.
- Multi-color Material You 3 theming with system, light and dark modes.
- Keyboard shortcuts: `Ctrl+N`, `Ctrl+F`, `Ctrl+K`, `Ctrl+S`, `Ctrl+Shift+P`
  and `Esc`.
- Wayland support with X11 fallback.
- `koon-m3` pinned to the `koon-apps` git tag `v0.2.1`.
- Release packaging: portable `.tar.gz`, `.deb` and `.rpm` with SHA-256
  checksums.

[Unreleased]: https://github.com/egehansimarikk/Koon_Notes/compare/v0.1.0...HEAD
[0.1.0]: https://github.com/egehansimarikk/Koon_Notes/releases/tag/v0.1.0
