//! Kōon Notes — fast, lightweight Markdown notes for Kōon OS.
//!
//! * `koon-notes` opens the notes in `~/.local/share/koon-notes` (or the
//!   `notes_dir` of `~/.config/koon-notes/config.toml`).
//! * `koon-notes PATH` opens the folder `PATH` for this session, or the
//!   Markdown file `PATH`, whose folder then holds the notes.
//! * `--help` and `--version` do what they say.

mod app;
mod settings;
mod store;
mod strings;

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use settings::{Dirs, Settings};

slint::include_modules!();
koon_m3::ui_bindings!();

/// Desktop file name and Wayland app ID; `StartupWMClass` in the desktop file.
pub const APP_ID: &str = "koon-notes";

const USAGE: &str = "Usage: koon-notes [FOLDER | FILE.md | --help | --version]";

#[derive(Debug, PartialEq, Eq)]
enum Cli {
    Window(Option<PathBuf>),
    Help,
    Version,
}

fn parse_args(args: impl IntoIterator<Item = String>) -> Result<Cli, String> {
    let args: Vec<String> = args.into_iter().collect();
    match args.iter().map(String::as_str).collect::<Vec<_>>().as_slice() {
        [] => Ok(Cli::Window(None)),
        ["-h" | "--help"] => Ok(Cli::Help),
        ["-V" | "--version"] => Ok(Cli::Version),
        [flag] if flag.starts_with('-') => Err(format!("unknown option {flag}")),
        [path] => Ok(Cli::Window(Some(PathBuf::from(path)))),
        _ => Err(format!("expected at most one path, got {}", args.len())),
    }
}

/// Where the notes are, and which note to open, for a path from the command line.
#[derive(Debug, PartialEq, Eq)]
struct Target {
    notes_dir: PathBuf,
    open: Option<String>,
}

fn resolve_target(path: &Path) -> Result<Target, String> {
    let path = std::fs::canonicalize(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if path.is_dir() {
        return Ok(Target { notes_dir: path, open: None });
    }
    let is_markdown = path.extension().and_then(|e| e.to_str()) == Some("md");
    match (is_markdown, path.parent(), path.file_stem().and_then(|s| s.to_str())) {
        (true, Some(dir), Some(stem)) => Ok(Target { notes_dir: dir.to_owned(), open: Some(stem.to_owned()) }),
        _ => Err(format!("{} is neither a folder nor a .md file", path.display())),
    }
}

fn main() -> ExitCode {
    let cli = match parse_args(std::env::args().skip(1)) {
        Ok(cli) => cli,
        Err(err) => {
            eprintln!("koon-notes: {err}\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    let result = match cli {
        Cli::Help => {
            println!("{USAGE}");
            Ok(())
        }
        Cli::Version => {
            println!("koon-notes {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        Cli::Window(path) => run_window(path.as_deref()),
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(err) => {
            eprintln!("koon-notes: {err}");
            ExitCode::FAILURE
        }
    }
}

fn run_window(path: Option<&Path>) -> Result<(), String> {
    let dirs = Dirs::from_env();
    let config_file = dirs.config_file();
    let (settings, settings_problem) = Settings::load(&config_file);
    // Make the first start visible to the user: the defaults, in a file.
    if !config_file.exists() {
        let _ = store::atomic_write(&config_file, settings.to_toml().as_bytes(), None);
    }

    let target = path.map(resolve_target).transpose()?;
    let (notes_dir, open) = match target {
        Some(Target { notes_dir, open }) => (notes_dir, open),
        None => (settings.notes_dir.clone(), None),
    };
    let launch = app::Launch { settings, dirs, notes_dir, open, settings_problem };
    let (app, boot) = app::App::new(launch)?;
    koon_m3::run(APP_ID, app, boot, app::window)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::testutil::TempDir;

    fn parse(args: &[&str]) -> Result<Cli, String> {
        parse_args(args.iter().map(|a| (*a).to_owned()))
    }

    #[test]
    fn command_line() {
        assert_eq!(parse(&[]), Ok(Cli::Window(None)));
        assert_eq!(parse(&["notes"]), Ok(Cli::Window(Some("notes".into()))));
        assert_eq!(parse(&["--version"]), Ok(Cli::Version));
        assert_eq!(parse(&["-h"]), Ok(Cli::Help));
        assert!(parse(&["--nope"]).is_err());
        assert!(parse(&["a", "b"]).is_err());
    }

    #[test]
    fn a_folder_or_a_markdown_file_names_the_notes() {
        let tmp = TempDir::new();
        let dir = std::fs::canonicalize(tmp.path()).expect("canonical");
        std::fs::write(dir.join("todo.md"), "x").expect("write");
        std::fs::write(dir.join("todo.txt"), "x").expect("write");

        assert_eq!(resolve_target(&dir), Ok(Target { notes_dir: dir.clone(), open: None }));
        assert_eq!(
            resolve_target(&dir.join("todo.md")),
            Ok(Target { notes_dir: dir.clone(), open: Some("todo".into()) })
        );
        assert!(resolve_target(&dir.join("todo.txt")).is_err());
        assert!(resolve_target(&dir.join("missing.md")).is_err());
    }
}
