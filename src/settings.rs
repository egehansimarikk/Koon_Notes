//! Preferences, kept in `$XDG_CONFIG_HOME/koon-notes/config.toml`
//! (`~/.config/koon-notes/config.toml` by default).
//!
//! ```toml
//! notes_dir = "/home/me/.local/share/koon-notes"
//! theme = "system"        # "system", "light" or "dark"
//! accent = "system"       # "system" (the wallpaper), "blue", "violet", "teal",
//!                         # "green", "amber", "coral" or "slate"
//! show_word_count = true
//! ```
//!
//! Every key is optional. A missing or unreadable file means the defaults and
//! never stops the app; a file that is not valid TOML is copied to
//! `config.toml.bad` before anything can overwrite it.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ThemeMode {
    /// Follow the desktop.
    #[default]
    System,
    Light,
    Dark,
}

/// The seed colour the accent and the faint tint of the surfaces come from.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Accent {
    /// The desktop's wallpaper palette (Kōon Sky when it has none).
    #[default]
    System,
    Blue,
    Violet,
    Teal,
    Green,
    Amber,
    Coral,
    Slate,
}

impl Accent {
    /// In the order the theme popover shows them.
    pub const ALL: [Self; 8] =
        [Self::System, Self::Blue, Self::Violet, Self::Teal, Self::Green, Self::Amber, Self::Coral, Self::Slate];

    /// The seed of a preset; `None` for [`Accent::System`].
    pub fn hex(self) -> Option<&'static str> {
        match self {
            Self::System => None,
            Self::Blue => Some("#3b82f6"),
            Self::Violet => Some("#8b5cf6"),
            Self::Teal => Some("#14b8a6"),
            Self::Green => Some("#22c55e"),
            Self::Amber => Some("#f59e0b"),
            Self::Coral => Some("#f43f5e"),
            Self::Slate => Some("#64748b"),
        }
    }

    /// The key of its name in `strings.rs`.
    pub fn key(self) -> &'static str {
        match self {
            Self::System => "accent.system",
            Self::Blue => "accent.blue",
            Self::Violet => "accent.violet",
            Self::Teal => "accent.teal",
            Self::Green => "accent.green",
            Self::Amber => "accent.amber",
            Self::Coral => "accent.coral",
            Self::Slate => "accent.slate",
        }
    }

    pub fn index(self) -> i32 {
        Self::ALL.iter().position(|a| *a == self).and_then(|i| i32::try_from(i).ok()).unwrap_or(0)
    }

    pub fn from_index(index: i32) -> Option<Self> {
        usize::try_from(index).ok().and_then(|i| Self::ALL.get(i).copied())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Where the `.md` files live. A leading `~/` is the home directory.
    pub notes_dir: PathBuf,
    pub theme: ThemeMode,
    pub accent: Accent,
    /// Show the word and character count in the status bar.
    pub show_word_count: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            notes_dir: Dirs::from_env().data,
            theme: ThemeMode::System,
            accent: Accent::System,
            show_word_count: true,
        }
    }
}

/// The directories the app uses, from the XDG variables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Dirs {
    /// `$XDG_DATA_HOME/koon-notes`: where notes go unless configured.
    pub data: PathBuf,
    /// `$XDG_CONFIG_HOME/koon-notes`.
    pub config: PathBuf,
    /// The user's Documents folder: where exports go.
    pub documents: PathBuf,
}

/// An XDG base directory: the variable if it is an absolute path (the
/// specification says to ignore other values), else `$HOME/<fallback>`.
fn xdg(var: &str, fallback: &str, env: &impl Fn(&str) -> Option<String>) -> PathBuf {
    env(var).map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or_else(|| home(env).join(fallback))
}

fn home(env: &impl Fn(&str) -> Option<String>) -> PathBuf {
    env("HOME").filter(|h| !h.is_empty()).map_or_else(|| PathBuf::from("/"), PathBuf::from)
}

/// `XDG_DOCUMENTS_DIR` from the text of `user-dirs.dirs`.
fn documents_from(text: &str, home: &Path) -> Option<PathBuf> {
    let value = text
        .lines()
        .filter_map(|line| line.trim().strip_prefix("XDG_DOCUMENTS_DIR="))
        .next_back()?
        .trim()
        .trim_matches('"');
    let path = match value.strip_prefix("$HOME") {
        Some(rest) => home.join(rest.trim_start_matches('/')),
        None => PathBuf::from(value),
    };
    (path.is_absolute() && path != home).then_some(path)
}

impl Dirs {
    pub fn from_env() -> Self {
        Self::resolve(&|key| std::env::var(key).ok())
    }

    fn resolve(env: &impl Fn(&str) -> Option<String>) -> Self {
        let config_home = xdg("XDG_CONFIG_HOME", ".config", env);
        let home = home(env);
        let documents = std::fs::read_to_string(config_home.join("user-dirs.dirs"))
            .ok()
            .and_then(|text| documents_from(&text, &home))
            .unwrap_or_else(|| home.join("Documents"));
        Self {
            data: xdg("XDG_DATA_HOME", ".local/share", env).join("koon-notes"),
            config: config_home.join("koon-notes"),
            documents,
        }
    }

    pub fn config_file(&self) -> PathBuf {
        self.config.join("config.toml")
    }
}

/// `~/…` as an absolute path.
fn expand_home(path: &Path, home: &Path) -> PathBuf {
    match path.strip_prefix("~") {
        Ok(rest) => home.join(rest),
        Err(_) => path.to_owned(),
    }
}

impl Settings {
    /// Reads `file`. The second value is a sentence about what went wrong,
    /// for the user; the settings are usable either way.
    pub fn load(file: &Path) -> (Self, Option<String>) {
        let text = match std::fs::read_to_string(file) {
            Ok(text) => text,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => return (Self::default(), None),
            Err(err) => return (Self::default(), Some(format!("{}: {err}", file.display()))),
        };
        match Self::parse(&text, &home(&|key| std::env::var(key).ok())) {
            Ok(settings) => (settings, None),
            Err(err) => {
                let mut bad = file.as_os_str().to_owned();
                bad.push(".bad");
                let _ = std::fs::copy(file, bad);
                (Self::default(), Some(format!("{}: {err}", file.display())))
            }
        }
    }

    fn parse(text: &str, home: &Path) -> Result<Self, toml::de::Error> {
        let mut settings: Self = toml::from_str(text)?;
        settings.notes_dir = if settings.notes_dir.as_os_str().is_empty() {
            Self::default().notes_dir
        } else {
            expand_home(&settings.notes_dir, home)
        };
        Ok(settings)
    }

    pub fn to_toml(&self) -> String {
        toml::to_string_pretty(self).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;
    use crate::store::testutil::TempDir;

    fn env<'a>(vars: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        let map: HashMap<&str, &str> = vars.iter().copied().collect();
        move |key| map.get(key).map(|v| (*v).to_owned())
    }

    #[test]
    fn directories_follow_xdg() {
        let dirs = Dirs::resolve(&env(&[
            ("HOME", "/home/me"),
            ("XDG_DATA_HOME", "/data"),
            ("XDG_CONFIG_HOME", "/nonexistent-config"),
        ]));
        assert_eq!(dirs.data, Path::new("/data/koon-notes"));
        assert_eq!(dirs.config, Path::new("/nonexistent-config/koon-notes"));
        assert_eq!(dirs.config_file(), Path::new("/nonexistent-config/koon-notes/config.toml"));
        assert_eq!(dirs.documents, Path::new("/home/me/Documents"));
    }

    #[test]
    fn directories_default_to_the_home_folder() {
        let dirs = Dirs::resolve(&env(&[("HOME", "/nonexistent-home")]));
        assert_eq!(dirs.data, Path::new("/nonexistent-home/.local/share/koon-notes"));
        assert_eq!(dirs.config, Path::new("/nonexistent-home/.config/koon-notes"));
        // Relative values are ignored, as the specification says.
        let dirs = Dirs::resolve(&env(&[("HOME", "/nonexistent-home"), ("XDG_DATA_HOME", "relative/dir")]));
        assert_eq!(dirs.data, Path::new("/nonexistent-home/.local/share/koon-notes"));
        // No HOME at all must not panic.
        assert_eq!(Dirs::resolve(&env(&[])).data, Path::new("/.local/share/koon-notes"));
    }

    #[test]
    fn documents_folder_comes_from_user_dirs() {
        let home = Path::new("/home/me");
        let text = "# comment\nXDG_DESKTOP_DIR=\"$HOME/Desktop\"\nXDG_DOCUMENTS_DIR=\"$HOME/Belgeler\"\n";
        assert_eq!(documents_from(text, home), Some(PathBuf::from("/home/me/Belgeler")));
        assert_eq!(documents_from("XDG_DOCUMENTS_DIR=\"/mnt/docs\"", home), Some(PathBuf::from("/mnt/docs")));
        // "$HOME" itself means the folder is switched off.
        assert_eq!(documents_from("XDG_DOCUMENTS_DIR=\"$HOME/\"", home), None);
        assert_eq!(documents_from("nothing here", home), None);
    }

    #[test]
    fn missing_file_means_defaults_without_a_complaint() {
        let tmp = TempDir::new();
        let (settings, problem) = Settings::load(&tmp.path().join("config.toml"));
        assert_eq!(settings, Settings::default());
        assert!(problem.is_none());
        assert!(settings.show_word_count);
        assert_eq!(settings.theme, ThemeMode::System);
        assert_eq!(settings.accent, Accent::System);
    }

    #[test]
    fn settings_round_trip() {
        let tmp = TempDir::new();
        let file = tmp.path().join("config.toml");
        let wanted = Settings {
            notes_dir: "/srv/notes".into(),
            theme: ThemeMode::Dark,
            accent: Accent::Violet,
            show_word_count: false,
        };
        std::fs::write(&file, wanted.to_toml()).expect("write");
        assert_eq!(Settings::load(&file), (wanted, None));
    }

    #[test]
    fn partial_files_fill_in_defaults() {
        let home = Path::new("/home/me");
        let s = Settings::parse("theme = \"light\"\n", home).expect("parses");
        assert_eq!(s.theme, ThemeMode::Light);
        assert!(s.show_word_count);
        assert_eq!(s.notes_dir, Settings::default().notes_dir);
        let s = Settings::parse("notes_dir = \"~/Notlar\"\nshow_word_count = false\n", home).expect("parses");
        assert_eq!(s.notes_dir, Path::new("/home/me/Notlar"));
        assert!(!s.show_word_count);
        // Unknown keys are ignored: a newer version's file still opens.
        assert!(Settings::parse("future = 1\n", home).is_ok());
        // An empty directory means the default one.
        assert_eq!(
            Settings::parse("notes_dir = \"\"\n", home).expect("parses").notes_dir,
            Settings::default().notes_dir
        );
    }

    #[test]
    fn the_accent_is_kept_in_the_file_and_an_old_file_still_opens() {
        let home = Path::new("/home/me");
        for accent in Accent::ALL {
            let wanted = Settings { accent, ..Settings::default() };
            assert_eq!(Settings::parse(&wanted.to_toml(), home).expect("parses").accent, accent);
            assert_eq!(Accent::from_index(accent.index()), Some(accent));
        }
        assert!(Settings { accent: Accent::Teal, ..Settings::default() }.to_toml().contains("accent = \"teal\""));
        // A file from before the accent existed: the wallpaper's.
        assert_eq!(Settings::parse("theme = \"dark\"\n", home).expect("parses").accent, Accent::System);
        assert!(Settings::parse("accent = \"plaid\"\n", home).is_err());
        assert_eq!(Accent::from_index(-1), None);
        assert_eq!(Accent::from_index(8), None);
        assert_eq!(Accent::System.hex(), None);
        assert!(Accent::ALL[1..].iter().all(|a| a.hex().is_some_and(|h| h.len() == 7)));
    }

    #[test]
    fn a_broken_file_gives_defaults_a_message_and_a_backup() {
        let tmp = TempDir::new();
        let file = tmp.path().join("config.toml");
        std::fs::write(&file, "theme = [oops").expect("write");
        let (settings, problem) = Settings::load(&file);
        assert_eq!(settings, Settings::default());
        assert!(problem.is_some_and(|p| p.contains("config.toml")));
        assert_eq!(std::fs::read_to_string(tmp.path().join("config.toml.bad")).expect("backup"), "theme = [oops");

        std::fs::write(&file, "theme = \"purple\"\n").expect("write");
        assert!(Settings::load(&file).1.is_some(), "an unknown theme is an error, not a panic");
    }

    #[test]
    fn a_directory_in_place_of_the_file_does_not_panic() {
        let tmp = TempDir::new();
        let file = tmp.path().join("config.toml");
        std::fs::create_dir(&file).expect("dir");
        let (settings, problem) = Settings::load(&file);
        assert_eq!(settings, Settings::default());
        assert!(problem.is_some());
    }
}
