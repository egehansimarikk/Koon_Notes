//! The app: all state in one struct, changed by messages (koon-m3's
//! `message → state → window` loop). Slint callbacks only send messages;
//! nothing here waits for the disk.
//!
//! **Saving.** Typing changes the note in memory at once, so the list, the
//! search and the counts follow every key. The disk follows 450 ms after the
//! last key ([`DEBOUNCE`]): each edit starts a timer tagged with a generation
//! number, and only the timer of the newest edit writes. Switching notes,
//! `Ctrl+S` and closing the window write straight away. Writes go to the
//! single [`Worker`] thread, which keeps them in order; closing waits for it
//! to drain before the program ends.

use std::cell::{Cell, RefCell};
use std::path::PathBuf;
use std::rc::Rc;
use std::time::Duration;

use chrono::{DateTime, Datelike, Local};
use futures::stream;
use koon_i18n::Lang;
use koon_ipc::ThemePalette;
use koon_m3::appearance::{Colors, Mode, Shared};
use koon_m3::{Dispatch, Kind, Task, sync_model};
use slint::{ComponentHandle, VecModel};
use tokio::sync::mpsc::{UnboundedReceiver, unbounded_channel};

use crate::settings::{Accent, Dirs, Settings, ThemeMode};
use crate::store::{self, Job, Note, Store, Worker};
use crate::strings::{tf, tr};
use crate::{Look, NoteRow, Notes, NotesWindow, Strings, Swatch, bind_shared, sync_shared};

/// How long after the last keystroke the note is written.
pub const DEBOUNCE: Duration = Duration::from_millis(450);
/// After a failed write, when to try again if nothing else is typed.
const RETRY: Duration = Duration::from_secs(5);
const UNDO_TOAST: Duration = Duration::from_secs(7);
const INFO_TOAST: Duration = Duration::from_millis(3500);
const PREVIEW_CHARS: usize = 140;

/// What a finished disk job was for, reported back with its result.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Tag {
    /// The file of this note.
    Save(String),
    Config,
    /// The move of this note to the trash.
    Trash(String),
    /// The move of this note out of the trash.
    Restore(String),
    Export(PathBuf),
    /// The writer has run everything and ended.
    Closed,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Format {
    Markdown,
    Text,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Message {
    NewNote,
    Open(String),
    SearchEdited(String),
    TitleEdited(String),
    BodyEdited(String),
    TogglePin,
    Delete,
    /// The action button of the toast: Undo.
    ToastAction,
    DismissToast,
    ToastExpired(u64),
    SaveNow,
    /// The timer of edit number `n` ran out.
    Debounce(u64),
    Copy(Format),
    Export(Format),
    /// Light, dark or the desktop's choice.
    SetMode(ThemeMode),
    /// The seed colour of the accent.
    SetAccent(Accent),
    Done(Tag, Result<(), String>),
}

/// How the program was started.
pub struct Launch {
    pub settings: Settings,
    pub dirs: Dirs,
    /// Where the notes are this time (`settings.notes_dir`, unless the
    /// command line named another).
    pub notes_dir: PathBuf,
    /// A note to open at once: the file name without `.md`.
    pub open: Option<String>,
    /// Something wrong with the settings file, for a toast.
    pub settings_problem: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Toast {
    id: u64,
    text: String,
    kind: Kind,
    undo: bool,
}

pub struct App {
    shared: Shared,
    /// The wallpaper's colours, read once at the start: [`Accent::System`].
    system_colors: Colors,
    settings: Settings,
    dirs: Dirs,
    store: Store,
    worker: Worker<Tag>,
    /// The open note.
    active: Option<String>,
    query: String,
    /// Words and characters of the open note.
    counts: (usize, usize),
    /// Number of the latest edit; see [`DEBOUNCE`].
    edit_gen: u64,
    /// Note writes that have not been reported back.
    saving: usize,
    last_error: Option<String>,
    closing: bool,
    toast: Option<Toast>,
    next_toast: u64,
    /// Changes whenever Rust, not the user, replaces the text of the editor.
    editor_rev: u64,
    editor_pushed: Cell<u64>,
    /// The same for the search field.
    search_rev: u64,
    search_pushed: Cell<u64>,
    focus_title: i32,
    /// Export files promised to the writer and not yet written.
    exporting: Vec<PathBuf>,
    /// Text to copy to the clipboard at the next `sync`.
    clipboard: RefCell<Option<String>>,
    rows: Rc<VecModel<NoteRow>>,
}

pub fn mode_of(theme: ThemeMode) -> Mode {
    match theme {
        ThemeMode::System => Mode::System,
        ThemeMode::Light => Mode::Light,
        ThemeMode::Dark => Mode::Dark,
    }
}

/// The colours of `accent`: the wallpaper's, or a preset's seed. Either way
/// koon-m3 makes the accent readable and tints the surfaces only faintly.
fn colors_of(accent: Accent, system: Colors) -> Colors {
    match accent.hex() {
        None => system,
        Some(hex) => Colors::new(&ThemePalette { accent_hex: hex.into(), ..ThemePalette::default() }),
    }
}

/// `message` after `delay`. The timer is made when the task runs, on the
/// tokio runtime; the window's thread is not inside it.
fn after(delay: Duration, message: impl FnOnce() -> Message + Send + 'static) -> Task<Message> {
    Task::perform(async move { tokio::time::sleep(delay).await }, move |()| message())
}

/// The first line with something on it, without Markdown heading marks.
fn preview(body: &str) -> String {
    body.lines()
        .map(|line| line.trim().trim_start_matches('#').trim())
        .find(|line| !line.is_empty())
        .map(|line| line.chars().take(PREVIEW_CHARS).collect())
        .unwrap_or_default()
}

/// `14:32` today, `12-18` this year, `2025-12-18` before.
fn compact_time(modified: std::time::SystemTime, now: DateTime<Local>) -> String {
    let then: DateTime<Local> = modified.into();
    if then.date_naive() == now.date_naive() {
        then.format("%H:%M").to_string()
    } else if then.year() == now.year() {
        then.format("%m-%d").to_string()
    } else {
        then.format("%Y-%m-%d").to_string()
    }
}

fn row(note: &Note, untitled: &str, now: DateTime<Local>) -> NoteRow {
    NoteRow {
        id: note.id.as_str().into(),
        title: if note.title.trim().is_empty() { untitled.into() } else { note.title.trim().into() },
        preview: preview(&note.body).into(),
        time: compact_time(note.modified, now).into(),
        pinned: note.pinned,
    }
}

impl App {
    /// The app and the messages the disk thread sends back, as a task to boot.
    pub fn new(launch: Launch) -> Result<(Self, Task<Message>), String> {
        let (app, results, startup) = Self::with_results(launch)?;
        let results = stream::unfold(results, |mut rx| async move { rx.recv().await.map(|m| (m, rx)) });
        Ok((app, Task::batch([Task::run(results, |message| message), startup])))
    }

    /// The app, what the disk thread reports, and the startup toast's timer.
    fn with_results(launch: Launch) -> Result<(Self, UnboundedReceiver<Message>, Task<Message>), String> {
        let Launch { settings, dirs, notes_dir, open, settings_problem } = launch;
        let store = Store::open(&notes_dir)
            .map_err(|e| format!("cannot open the notes folder {}: {e}", notes_dir.display()))?;
        let (tx, results) = unbounded_channel();
        let worker = Worker::spawn(move |tag, result| {
            // Fails only while the program ends.
            let _ = tx.send(Message::Done(tag, result));
        })
        .map_err(|e| format!("cannot start the writer thread: {e}"))?;

        let system_colors = Colors::load();
        let shared = Shared {
            mode: mode_of(settings.theme),
            colors: colors_of(settings.accent, system_colors),
            ..Shared::load()
        };
        let mut app = Self {
            shared,
            system_colors,
            settings,
            dirs,
            store,
            worker,
            active: None,
            query: String::new(),
            counts: (0, 0),
            edit_gen: 0,
            saving: 0,
            last_error: None,
            closing: false,
            toast: None,
            next_toast: 0,
            editor_rev: 1,
            editor_pushed: Cell::new(0),
            search_rev: 0,
            search_pushed: Cell::new(0),
            focus_title: 0,
            exporting: Vec::new(),
            clipboard: RefCell::new(None),
            rows: Rc::new(VecModel::default()),
        };
        for warning in &app.store.warnings {
            eprintln!("koon-notes: skipped {warning}");
        }
        if let Some(problem) = &settings_problem {
            eprintln!("koon-notes: settings ignored: {problem}");
        }
        // Only one toast fits; a broken settings file matters more.
        let lang = app.lang();
        let notice = match (&settings_problem, app.store.warnings.len()) {
            (Some(problem), _) => Some(tf(lang, "toast.settings_problem", &[("error", problem)])),
            (None, 0) => None,
            (None, n) => Some(tf(lang, "toast.skipped", &[("n", &n.to_string())])),
        };
        let startup = match notice {
            Some(text) => app.show_toast(text, Kind::Warn, false, INFO_TOAST * 2),
            None => Task::none(),
        };
        if let Some(id) = open.filter(|id| app.store.get(id).is_some()) {
            app.activate(Some(id));
        }
        app.refresh();
        Ok((app, results, startup))
    }

    fn lang(&self) -> Lang {
        self.shared.lang()
    }

    fn t(&self, key: &str) -> String {
        tr(self.lang(), key)
    }

    // --- helpers that change state ---

    /// Recomputes what the list and the status bar show.
    fn refresh(&mut self) {
        let now = Local::now();
        let untitled = self.t("untitled");
        let rows: Vec<NoteRow> = self.store.view(&self.query).into_iter().map(|n| row(n, &untitled, now)).collect();
        sync_model(&self.rows, rows);
        self.counts =
            self.active.as_deref().and_then(|id| self.store.get(id)).map_or((0, 0), |note| store::stats(&note.body));
    }

    fn activate(&mut self, id: Option<String>) {
        self.active = id;
        self.editor_rev += 1;
    }

    fn clear_search(&mut self) {
        if !self.query.is_empty() {
            self.query.clear();
            self.search_rev += 1;
        }
    }

    fn submit(&mut self, tag: Tag, job: Job) {
        let is_save = matches!(tag, Tag::Save(_));
        if self.worker.submit(tag, job) {
            self.saving += usize::from(is_save);
        } else {
            self.last_error = Some("the writer thread has stopped".into());
        }
    }

    /// Hands every unsaved note to the writer.
    fn flush(&mut self) {
        for (id, job) in self.store.take_all_writes() {
            self.submit(Tag::Save(id), job);
        }
    }

    /// Before the open note is left or the window closes: save everything,
    /// and drop the open note if it was created and never typed into.
    fn leave_active(&mut self) {
        self.flush();
        if let Some(id) = self.active.take() {
            self.store.discard_if_blank(&id);
        }
        self.editor_rev += 1;
    }

    fn show_toast(&mut self, text: String, kind: Kind, undo: bool, lifetime: Duration) -> Task<Message> {
        self.next_toast += 1;
        let id = self.next_toast;
        self.toast = Some(Toast { id, text, kind, undo });
        after(lifetime, move || Message::ToastExpired(id))
    }

    /// An edit happened: the writer is asked after [`DEBOUNCE`] of quiet.
    fn edited(&mut self) -> Task<Message> {
        self.edit_gen += 1;
        let generation = self.edit_gen;
        self.refresh();
        after(DEBOUNCE, move || Message::Debounce(generation))
    }

    // --- messages ---

    pub fn update_message(&mut self, message: Message) -> Task<Message> {
        match message {
            Message::NewNote => {
                self.leave_active();
                self.clear_search();
                let id = self.store.create();
                self.activate(Some(id));
                self.focus_title += 1;
                self.refresh();
                Task::none()
            }
            Message::Open(id) => {
                if self.active.as_deref() != Some(&id) && self.store.get(&id).is_some() {
                    self.leave_active();
                    self.activate(Some(id));
                    self.refresh();
                }
                Task::none()
            }
            Message::SearchEdited(text) => {
                self.query = text;
                self.refresh();
                Task::none()
            }
            Message::TitleEdited(text) => match self.active.clone() {
                Some(id) if self.store.set_title(&id, &text) => self.edited(),
                _ => Task::none(),
            },
            Message::BodyEdited(text) => match self.active.clone() {
                Some(id) if self.store.set_body(&id, &text) => self.edited(),
                _ => Task::none(),
            },
            Message::Debounce(generation) => {
                if generation == self.edit_gen {
                    self.flush();
                }
                Task::none()
            }
            Message::SaveNow => {
                self.flush();
                Task::none()
            }
            Message::TogglePin => {
                if let Some(id) = self.active.clone()
                    && let Some(pinned) = self.store.get(&id).map(|n| n.pinned)
                    && let Some(job) = self.store.set_pinned(&id, !pinned)
                {
                    self.submit(Tag::Save(id), job);
                    self.refresh();
                }
                Task::none()
            }
            Message::Delete => self.delete(),
            Message::ToastAction => self.undo(),
            Message::DismissToast => {
                self.toast = None;
                Task::none()
            }
            Message::ToastExpired(id) => {
                if self.toast.as_ref().is_some_and(|t| t.id == id) {
                    self.toast = None;
                }
                Task::none()
            }
            Message::Copy(kind) => {
                let Some(note) = self.active.as_deref().and_then(|id| self.store.get(id)) else {
                    return Task::none();
                };
                let (text, key) = match kind {
                    Format::Markdown => (note.to_markdown(), "toast.copied_md"),
                    Format::Text => (note.to_plain_text(), "toast.copied_text"),
                };
                *self.clipboard.borrow_mut() = Some(text);
                let text = self.t(key);
                self.show_toast(text, Kind::Ok, false, INFO_TOAST)
            }
            Message::Export(kind) => {
                let Some(note) = self.active.as_deref().and_then(|id| self.store.get(id)) else {
                    return Task::none();
                };
                let (content, ext) = match kind {
                    Format::Markdown => (note.to_markdown(), "md"),
                    Format::Text => (note.to_plain_text(), "txt"),
                };
                let stem = store::export_stem(&note.title, &self.t("untitled"));
                let path = store::unique_path(&self.dirs.documents, &stem, ext, &self.exporting);
                self.exporting.push(path.clone());
                self.submit(Tag::Export(path.clone()), Store::write_file(path, content));
                Task::none()
            }
            Message::SetMode(theme) => {
                if self.settings.theme != theme {
                    self.settings.theme = theme;
                    self.shared.mode = mode_of(theme);
                    self.save_settings();
                }
                Task::none()
            }
            Message::SetAccent(accent) => {
                if self.settings.accent != accent {
                    self.settings.accent = accent;
                    self.shared.colors = colors_of(accent, self.system_colors);
                    self.save_settings();
                }
                Task::none()
            }
            Message::Done(tag, result) => self.done(tag, result),
        }
    }

    fn save_settings(&mut self) {
        let job = Store::write_file(self.dirs.config_file(), self.settings.to_toml());
        self.submit(Tag::Config, job);
    }

    fn delete(&mut self) -> Task<Message> {
        let Some(id) = self.active.take() else { return Task::none() };
        self.editor_rev += 1;
        let Some(trashing) = self.store.trash(&id) else { return Task::none() };
        let count = trashing.jobs.len();
        for (i, job) in trashing.jobs.into_iter().enumerate() {
            let last = i + 1 == count;
            let tag = if last && trashing.undoable { Tag::Trash(id.clone()) } else { Tag::Save(id.clone()) };
            self.submit(tag, job);
        }
        self.refresh();
        if trashing.undoable {
            let text = self.t("toast.deleted");
            self.show_toast(text, Kind::Info, true, UNDO_TOAST)
        } else {
            Task::none()
        }
    }

    fn undo(&mut self) -> Task<Message> {
        self.toast = None;
        let Some((id, job)) = self.store.restore() else { return Task::none() };
        self.leave_active();
        self.clear_search();
        self.submit(Tag::Restore(id.clone()), job);
        self.activate(Some(id));
        self.refresh();
        Task::none()
    }

    /// A disk job finished.
    fn done(&mut self, tag: Tag, result: Result<(), String>) -> Task<Message> {
        let lang = self.lang();
        match (tag, result) {
            (Tag::Closed, _) => Task::exit(),
            (Tag::Save(_), Ok(())) => {
                self.saving = self.saving.saturating_sub(1);
                if !self.store.has_unsaved() && self.saving == 0 {
                    self.last_error = None;
                }
                Task::none()
            }
            (Tag::Save(id), Err(error)) => {
                // The text is still in memory: it is written again later.
                self.saving = self.saving.saturating_sub(1);
                self.store.mark_unsaved(&id);
                eprintln!("koon-notes: cannot save {id}: {error}");
                self.last_error = Some(error);
                let generation = self.edit_gen;
                after(RETRY, move || Message::Debounce(generation))
            }
            (Tag::Config, Ok(())) | (Tag::Trash(_) | Tag::Restore(_), Ok(())) => Task::none(),
            (Tag::Config, Err(error)) => {
                let text = tf(lang, "toast.settings_failed", &[("error", &error)]);
                self.show_toast(text, Kind::Err, false, INFO_TOAST)
            }
            (Tag::Trash(id), Err(error)) => {
                // Still in its folder, so still a note.
                self.store.cancel_trash(&id);
                self.refresh();
                let text = tf(lang, "toast.delete_failed", &[("error", &error)]);
                self.show_toast(text, Kind::Err, false, INFO_TOAST)
            }
            (Tag::Restore(id), Err(error)) => {
                // Still in the trash folder, so not a note.
                self.store.forget(&id);
                if self.active.as_deref() == Some(&id) {
                    self.activate(None);
                }
                self.refresh();
                let text = tf(lang, "toast.restore_failed", &[("error", &error)]);
                self.show_toast(text, Kind::Err, false, INFO_TOAST)
            }
            (Tag::Export(path), result) => {
                self.exporting.retain(|p| *p != path);
                self.exported(&path, result)
            }
        }
    }

    fn exported(&mut self, path: &std::path::Path, result: Result<(), String>) -> Task<Message> {
        let lang = self.lang();
        match result {
            Ok(()) => {
                let text = tf(lang, "toast.exported", &[("path", &path.display().to_string())]);
                self.show_toast(text, Kind::Ok, false, INFO_TOAST * 2)
            }
            Err(error) => {
                let text = tf(lang, "toast.export_failed", &[("error", &error)]);
                self.show_toast(text, Kind::Err, false, INFO_TOAST * 2)
            }
        }
    }

    /// The window's close button: write everything, then end.
    pub fn close(&mut self) -> Task<Message> {
        if self.closing {
            // A second click: the disk is too slow to wait for.
            return Task::exit();
        }
        self.closing = true;
        self.leave_active();
        if self.worker.stop(Tag::Closed) { Task::none() } else { Task::exit() }
    }

    // --- what the window shows ---

    /// The save state: text, kind, whether it is in progress, and detail.
    fn save_status(&self) -> (String, Kind, bool, String) {
        if let Some(error) = &self.last_error {
            (self.t("status.failed"), Kind::Err, false, error.clone())
        } else if self.saving > 0 || self.store.has_unsaved() {
            (self.t("status.saving"), Kind::Info, true, String::new())
        } else {
            (self.t("status.saved"), Kind::Ok, false, String::new())
        }
    }

    fn sync_window(&self, ui: &NotesWindow) {
        sync_shared(ui, &self.shared);
        ui.global::<Look>().set_accent(self.settings.accent.index());
        let notes = ui.global::<Notes>();
        let active = self.active.as_deref().and_then(|id| self.store.get(id));

        notes.set_has_active(active.is_some());
        notes.set_active_id(self.active.as_deref().unwrap_or_default().into());
        notes.set_pinned(active.is_some_and(|n| n.pinned));
        notes.set_library_empty(self.store.is_empty());
        notes.set_count_text(tf(self.lang(), "list.count", &[("n", &self.store.len().to_string())]).into());
        notes.set_focus_title(self.focus_title);

        // The text fields hold what the user typed; only a change of note
        // (or of search) is pushed into them.
        if self.editor_pushed.replace(self.editor_rev) != self.editor_rev {
            notes.set_title(active.map(|n| n.title.as_str()).unwrap_or_default().into());
            notes.set_body(active.map(|n| n.body.as_str()).unwrap_or_default().into());
        }
        if self.search_pushed.replace(self.search_rev) != self.search_rev {
            notes.set_search(self.query.as_str().into());
        }

        let (text, kind, busy, detail) = self.save_status();
        notes.set_save_text(text.into());
        notes.set_save_kind(kind.into());
        notes.set_save_busy(busy);
        notes.set_save_detail(detail.into());
        notes.set_show_counts(self.settings.show_word_count);
        let (words, chars) = self.counts;
        let counts = tf(self.lang(), "status.counts", &[("w", &words.to_string()), ("c", &chars.to_string())]);
        notes.set_counts_text(counts.into());

        notes.set_toast_visible(self.toast.is_some());
        if let Some(toast) = &self.toast {
            notes.set_toast_text(toast.text.as_str().into());
            notes.set_toast_kind(toast.kind.into());
            notes.set_toast_action(if toast.undo { self.t("toast.undo").into() } else { "".into() });
        }

        if let Some(text) = self.clipboard.take() {
            ui.invoke_copy_to_clipboard(text.into());
        }
    }
}

impl koon_m3::App for App {
    type Message = Message;
    type Window = NotesWindow;

    fn update(&mut self, message: Message) -> Task<Message> {
        self.update_message(message)
    }

    fn sync(&self, window: &NotesWindow) {
        self.sync_window(window);
    }

    fn close_requested(&mut self) -> Task<Message> {
        self.close()
    }
}

/// Makes the window and connects its callbacks to `dispatch`.
pub fn window(app: &App, dispatch: Dispatch<Message>) -> Result<NotesWindow, slint::PlatformError> {
    let ui = NotesWindow::new()?;
    let lang = app.shared.lang.clone();
    ui.global::<Strings>().on_lookup(move |key, _| tr(lang.get(), &key).into());

    let notes = ui.global::<Notes>();
    notes.set_rows(app.rows.clone().into());
    let send = |message: fn() -> Message| {
        let dispatch = dispatch.clone();
        move || dispatch.send(message())
    };
    let send_text = |message: fn(String) -> Message| {
        let dispatch = dispatch.clone();
        move |text: slint::SharedString| dispatch.send(message(text.to_string()))
    };
    notes.on_new_note(send(|| Message::NewNote));
    notes.on_toggle_pin(send(|| Message::TogglePin));
    notes.on_delete_note(send(|| Message::Delete));
    notes.on_save_now(send(|| Message::SaveNow));
    notes.on_copy_markdown(send(|| Message::Copy(Format::Markdown)));
    notes.on_copy_text(send(|| Message::Copy(Format::Text)));
    notes.on_export_markdown(send(|| Message::Export(Format::Markdown)));
    notes.on_export_text(send(|| Message::Export(Format::Text)));
    notes.on_toast_action_clicked(send(|| Message::ToastAction));
    notes.on_toast_dismissed(send(|| Message::DismissToast));
    notes.on_open_note(send_text(Message::Open));
    notes.on_search_edited(send_text(Message::SearchEdited));
    notes.on_title_edited(send_text(Message::TitleEdited));
    notes.on_body_edited(send_text(Message::BodyEdited));

    // The theme popover replaces koon-m3's one-button cycle, so that callback stays unused.
    bind_shared(&ui, &app.shared, |_| {}, || {});
    let look = ui.global::<Look>();
    let swatches: Vec<Swatch> = Accent::ALL
        .iter()
        .map(|accent| {
            let tone = colors_of(*accent, app.system_colors).dark;
            Swatch { color: tone.accent, on_color: tone.on_accent, name: accent.key().into() }
        })
        .collect();
    look.set_swatches(Rc::new(VecModel::from(swatches)).into());
    let modes = dispatch.clone();
    look.on_choose_mode(move |index| {
        let theme =
            [ThemeMode::System, ThemeMode::Light, ThemeMode::Dark].get(usize::try_from(index).unwrap_or(usize::MAX));
        if let Some(theme) = theme {
            modes.send(Message::SetMode(*theme));
        }
    });
    let accents = dispatch.clone();
    look.on_choose_accent(move |index| {
        if let Some(accent) = Accent::from_index(index) {
            accents.send(Message::SetAccent(accent));
        }
    });
    Ok(ui)
}

#[cfg(test)]
mod tests {
    use std::time::SystemTime;

    use slint::Model;

    use super::*;
    use crate::store::testutil::TempDir;

    struct Rig {
        app: App,
        results: UnboundedReceiver<Message>,
        notes: TempDir,
        _other: TempDir,
    }

    fn rig() -> Rig {
        let (notes, other) = (TempDir::new(), TempDir::new());
        let dirs = Dirs {
            data: notes.path().to_owned(),
            config: other.path().join("config"),
            documents: other.path().join("docs"),
        };
        let launch = Launch {
            settings: Settings { notes_dir: notes.path().to_owned(), ..Settings::default() },
            dirs,
            notes_dir: notes.path().to_owned(),
            open: None,
            settings_problem: None,
        };
        let (app, results, _startup) = App::with_results(launch).expect("app starts");
        // The tests read English whatever the machine speaks.
        app.shared.lang.set(Lang::En);
        Rig { app, results, notes, _other: other }
    }

    impl Rig {
        fn send(&mut self, message: Message) {
            let _ = self.app.update_message(message);
        }

        /// Waits for the writer to report `n` results and feeds them to the app.
        fn settle(&mut self, n: usize) {
            for _ in 0..n {
                let message = self.results.blocking_recv().expect("the writer reports");
                self.send(message);
            }
        }

        fn id(&self) -> String {
            self.app.active.clone().expect("a note is open")
        }

        fn file(&self, id: &str) -> Option<String> {
            std::fs::read_to_string(self.notes.path().join(format!("{id}.md"))).ok()
        }

        fn type_in(&mut self, title: &str, body: &str) {
            self.send(Message::TitleEdited(title.into()));
            self.send(Message::BodyEdited(body.into()));
        }
    }

    #[test]
    fn typing_is_saved_only_when_the_newest_timer_runs_out() {
        let mut rig = rig();
        rig.send(Message::NewNote);
        let id = rig.id();
        rig.send(Message::BodyEdited("h".into()));
        let first = rig.app.edit_gen;
        rig.send(Message::BodyEdited("he".into()));
        let second = rig.app.edit_gen;
        assert!(second > first);

        // The memory is current at once; the disk is not.
        assert_eq!(rig.app.store.get(&id).map(|n| n.body.as_str()), Some("he"));
        assert!(rig.file(&id).is_none());
        assert_eq!(rig.app.save_status().1, Kind::Info, "saving…");

        // The timer of the first key is stale and does nothing.
        rig.send(Message::Debounce(first));
        assert_eq!(rig.app.saving, 0);
        // The newest one writes.
        rig.send(Message::Debounce(second));
        rig.settle(1);
        assert_eq!(rig.file(&id).as_deref(), Some("---\ntitle: \"\"\n---\nhe"));
        assert_eq!(rig.app.save_status().1, Kind::Ok);
    }

    #[test]
    fn switching_notes_saves_the_one_being_left() {
        let mut rig = rig();
        rig.send(Message::NewNote);
        let first = rig.id();
        rig.type_in("First", "one");
        rig.send(Message::NewNote);
        rig.settle(1);
        assert_eq!(rig.file(&first).as_deref(), Some("---\ntitle: First\n---\none"));

        let second = rig.id();
        assert_ne!(first, second);
        rig.type_in("Second", "two");
        rig.send(Message::Open(first.clone()));
        rig.settle(1);
        assert_eq!(rig.file(&second).as_deref(), Some("---\ntitle: Second\n---\ntwo"));
        assert_eq!(rig.id(), first);
    }

    #[test]
    fn a_new_note_that_is_left_blank_disappears() {
        let mut rig = rig();
        rig.send(Message::NewNote);
        rig.send(Message::NewNote);
        assert_eq!(rig.app.store.len(), 1, "the first blank note was dropped");
        assert_eq!(std::fs::read_dir(rig.notes.path()).expect("dir").count(), 0);
    }

    #[test]
    fn ctrl_s_writes_at_once() {
        let mut rig = rig();
        rig.send(Message::NewNote);
        let id = rig.id();
        rig.type_in("T", "body");
        rig.send(Message::SaveNow);
        rig.settle(1);
        assert_eq!(rig.file(&id).as_deref(), Some("---\ntitle: T\n---\nbody"));
    }

    #[test]
    fn closing_flushes_and_waits_for_the_writer() {
        let mut rig = rig();
        rig.send(Message::NewNote);
        let id = rig.id();
        rig.type_in("Last words", "typed a moment ago");
        assert!(rig.file(&id).is_none());

        let task = rig.app.close();
        assert!(task.window_commands().is_empty(), "does not exit before the writer is done");
        // The write, then the writer's goodbye, which ends the program.
        let first = rig.results.blocking_recv().expect("write result");
        let last = rig.results.blocking_recv().expect("closed");
        assert!(matches!(first, Message::Done(Tag::Save(_), Ok(()))));
        assert_eq!(last, Message::Done(Tag::Closed, Ok(())));
        assert_eq!(rig.file(&id).as_deref(), Some("---\ntitle: Last words\n---\ntyped a moment ago"));
        assert_eq!(rig.app.done(Tag::Closed, Ok(())).window_commands(), [koon_m3::task::WindowCommand::Exit]);
        // Clicking close again does not wait.
        assert_eq!(rig.app.close().window_commands(), [koon_m3::task::WindowCommand::Exit]);
    }

    #[test]
    fn delete_shows_an_undo_toast_and_undo_brings_the_note_back() {
        let mut rig = rig();
        rig.send(Message::NewNote);
        let id = rig.id();
        rig.type_in("Precious", "text");
        rig.send(Message::SaveNow);
        rig.send(Message::Delete);
        rig.settle(2);

        assert!(rig.file(&id).is_none());
        assert!(rig.app.active.is_none());
        assert!(rig.app.store.get(&id).is_none());
        let toast = rig.app.toast.clone().expect("toast");
        assert!(toast.undo);

        // Another toast expiring does not close this one; its own does.
        rig.send(Message::ToastExpired(toast.id + 100));
        assert!(rig.app.toast.is_some());

        rig.send(Message::ToastAction);
        rig.settle(1);
        assert!(rig.app.toast.is_none());
        assert_eq!(rig.id(), id);
        assert_eq!(rig.file(&id).as_deref(), Some("---\ntitle: Precious\n---\ntext"));
    }

    #[test]
    fn delete_right_after_typing_loses_nothing() {
        let mut rig = rig();
        rig.send(Message::NewNote);
        let id = rig.id();
        rig.type_in("T", "unsaved words");
        rig.send(Message::Delete);
        rig.send(Message::ToastAction);
        rig.settle(3);
        assert_eq!(rig.file(&id).as_deref(), Some("---\ntitle: T\n---\nunsaved words"));
    }

    #[test]
    fn deleting_a_blank_note_makes_no_toast() {
        let mut rig = rig();
        rig.send(Message::NewNote);
        rig.send(Message::Delete);
        assert!(rig.app.toast.is_none());
        assert!(rig.app.store.is_empty());
    }

    #[test]
    fn a_failed_save_is_reported_and_tried_again() {
        let mut rig = rig();
        rig.send(Message::NewNote);
        let id = rig.id();
        rig.type_in("T", "x");
        let _ = rig.app.done(Tag::Save(id.clone()), Err("disk full".into()));
        let (text, kind, busy, detail) = rig.app.save_status();
        assert_eq!((text.as_str(), kind, busy, detail.as_str()), ("Save failed", Kind::Err, false, "disk full"));
        assert!(rig.app.store.has_unsaved());

        // The retry succeeds.
        rig.send(Message::Debounce(rig.app.edit_gen));
        rig.settle(1);
        assert_eq!(rig.app.save_status().1, Kind::Ok);
        assert!(rig.file(&id).is_some());
    }

    #[test]
    fn pinning_reorders_the_list() {
        let mut rig = rig();
        rig.send(Message::NewNote);
        let older = rig.id();
        rig.type_in("a", "");
        rig.send(Message::NewNote);
        rig.type_in("b", "");
        let titles = |rig: &Rig| rig.app.rows.iter().map(|r| r.title.to_string()).collect::<Vec<_>>();
        assert_eq!(titles(&rig), ["b", "a"]);
        rig.send(Message::Open(older));
        rig.send(Message::TogglePin);
        assert_eq!(titles(&rig), ["a", "b"]);
        assert!(rig.app.rows.row_data(0).is_some_and(|r| r.pinned));
        rig.settle(3);
    }

    #[test]
    fn search_filters_the_rows_and_new_note_clears_it() {
        let mut rig = rig();
        rig.send(Message::NewNote);
        rig.type_in("Rust", "systems");
        rig.send(Message::NewNote);
        rig.type_in("Cooking", "pasta");
        rig.send(Message::SearchEdited("PASTA".into()));
        assert_eq!(rig.app.rows.row_count(), 1);
        rig.send(Message::SearchEdited("zzz".into()));
        assert_eq!(rig.app.rows.row_count(), 0);
        rig.send(Message::NewNote);
        assert!(rig.app.query.is_empty());
        assert_eq!(rig.app.rows.row_count(), 3, "both notes and the new blank one");
        rig.settle(2);
    }

    #[test]
    fn export_goes_to_the_documents_folder_without_overwriting() {
        let mut rig = rig();
        rig.send(Message::NewNote);
        rig.type_in("My: plan", "## Goals\n**ship**");
        rig.send(Message::Export(Format::Markdown));
        rig.send(Message::Export(Format::Markdown));
        rig.send(Message::Export(Format::Text));
        rig.settle(3);
        let docs = rig.app.dirs.documents.clone();
        assert_eq!(std::fs::read_to_string(docs.join("My_ plan.md")).expect("md"), "# My: plan\n\n## Goals\n**ship**");
        assert!(docs.join("My_ plan-1.md").is_file(), "the second export did not overwrite the first");
        assert_eq!(std::fs::read_to_string(docs.join("My_ plan.txt")).expect("txt"), "My: plan\n\nGoals\nship");
        assert!(rig.app.toast.as_ref().is_some_and(|t| t.text.starts_with("Exported to ")));
    }

    #[test]
    fn copy_queues_text_for_the_clipboard() {
        let mut rig = rig();
        rig.send(Message::NewNote);
        rig.type_in("T", "# H\nbody");
        rig.send(Message::Copy(Format::Markdown));
        assert_eq!(rig.app.clipboard.borrow().as_deref(), Some("# T\n\n# H\nbody"));
        rig.send(Message::Copy(Format::Text));
        assert_eq!(rig.app.clipboard.borrow().as_deref(), Some("T\n\nH\nbody"));
    }

    #[test]
    fn mode_and_accent_are_applied_and_saved() {
        let mut rig = rig();
        rig.send(Message::SetMode(ThemeMode::Light));
        assert_eq!(rig.app.settings.theme, ThemeMode::Light);
        assert_eq!(rig.app.shared.mode, Mode::Light);
        rig.send(Message::SetAccent(Accent::Violet));
        assert_eq!(rig.app.shared.colors, colors_of(Accent::Violet, rig.app.system_colors));
        rig.settle(2);
        let text = std::fs::read_to_string(rig.app.dirs.config_file()).expect("config written");
        assert!(text.contains("theme = \"light\"") && text.contains("accent = \"violet\""), "{text}");

        // The same choice again writes nothing; going back to System restores the wallpaper's colours.
        rig.send(Message::SetAccent(Accent::Violet));
        assert_eq!(rig.app.saving, 0);
        rig.send(Message::SetAccent(Accent::System));
        assert_eq!(rig.app.shared.colors, rig.app.system_colors);
        rig.settle(1);
    }

    #[test]
    fn presets_differ_and_keep_their_text_readable() {
        let system = Colors::new(&ThemePalette::default());
        let all: Vec<Colors> = Accent::ALL.iter().map(|a| colors_of(*a, system)).collect();
        for (i, a) in all.iter().enumerate() {
            for b in &all[i + 1..] {
                assert_ne!(a.dark.accent, b.dark.accent);
            }
        }
        // The tint moves the writing surface at most 6% of the way to the accent: 16 of 255 steps.
        let stock = system.dark.surfaces.surface;
        for colors in &all {
            let (a, b) = (colors.dark.surfaces.surface, stock);
            let far = [(a.red(), b.red()), (a.green(), b.green()), (a.blue(), b.blue())]
                .iter()
                .any(|(x, y)| x.abs_diff(*y) > 16);
            assert!(!far, "{a:?} against {b:?}");
        }
    }

    #[test]
    fn counts_follow_the_body() {
        let mut rig = rig();
        rig.send(Message::NewNote);
        rig.send(Message::BodyEdited("one two  three".into()));
        assert_eq!(rig.app.counts, (3, 14));
        rig.send(Message::NewNote);
        assert_eq!(rig.app.counts, (0, 0));
        rig.settle(1);
    }

    #[test]
    fn previews_and_times() {
        assert_eq!(preview("\n\n  # Heading \nsecond"), "Heading");
        assert_eq!(preview(""), "");
        assert_eq!(preview(&"x".repeat(500)).chars().count(), PREVIEW_CHARS);

        let now = Local::now();
        let ago = |secs: u64| -> SystemTime { SystemTime::from(now) - Duration::from_secs(secs) };
        assert_eq!(compact_time(SystemTime::from(now), now), now.format("%H:%M").to_string());
        assert_eq!(
            compact_time(ago(40 * 24 * 3600), now),
            (now - chrono::Duration::days(40)).format("%m-%d").to_string()
        );
        assert_eq!(
            compact_time(ago(500 * 24 * 3600), now),
            (now - chrono::Duration::days(500)).format("%Y-%m-%d").to_string()
        );
    }
}

/// The real window on Slint's testing backend: clicks and key presses.
#[cfg(test)]
mod ui_tests {
    use koon_m3::testing::Ui;
    use slint::Model;
    use slint::platform::{Key, WindowEvent};

    use super::*;
    use crate::store::testutil::TempDir;

    struct Screen {
        ui: Ui<App>,
        results: UnboundedReceiver<Message>,
        notes: TempDir,
        _other: TempDir,
    }

    fn screen(seed: &[(&str, &str)]) -> Screen {
        let (notes, other) = (TempDir::new(), TempDir::new());
        for (name, text) in seed {
            std::fs::write(notes.path().join(name), text).expect("seed");
        }
        let launch = Launch {
            settings: Settings { notes_dir: notes.path().to_owned(), ..Settings::default() },
            dirs: Dirs {
                data: notes.path().to_owned(),
                config: other.path().join("config"),
                documents: other.path().join("docs"),
            },
            notes_dir: notes.path().to_owned(),
            open: None,
            settings_problem: None,
        };
        let (app, results, _startup) = App::with_results(launch).expect("app starts");
        app.shared.lang.set(Lang::En);
        Screen { ui: Ui::new(app, window), results, notes, _other: other }
    }

    impl Screen {
        fn key(&self, text: impl Into<slint::SharedString>) {
            let window = self.ui.window.window();
            let text = text.into();
            window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
            window.dispatch_event(WindowEvent::KeyReleased { text });
        }

        /// Holds `modifiers` while `key` is pressed, then lets go of them.
        fn chord(&mut self, modifiers: &[Key], key: &str) {
            let window = self.ui.window.window();
            for m in modifiers {
                window.dispatch_event(WindowEvent::KeyPressed { text: (*m).into() });
            }
            self.key(key);
            for m in modifiers.iter().rev() {
                window.dispatch_event(WindowEvent::KeyReleased { text: (*m).into() });
            }
            self.ui.apply_sent();
        }

        fn type_text(&mut self, text: &str) {
            for c in text.chars() {
                self.key(c.to_string());
            }
            self.ui.apply_sent();
        }

        fn notes(&self) -> Notes<'_> {
            self.ui.window.global::<Notes>()
        }

        fn writer_done(&mut self, n: usize) {
            for _ in 0..n {
                let message = self.results.blocking_recv().expect("the writer reports");
                self.ui.send(message);
            }
        }
    }

    #[test]
    fn starting_up_creates_nothing_and_shows_the_empty_state() {
        let mut screen = screen(&[]);
        assert!(screen.ui.apply_sent().is_empty());
        assert_eq!(screen.ui.app.store.len(), 0);
        assert!(!screen.notes().get_has_active());
        assert!(screen.notes().get_library_empty());
        screen.ui.assert_shows("New note");
        screen.ui.assert_shows("Search notes");
        assert_eq!(std::fs::read_dir(screen.notes.path()).expect("dir").count(), 0);
    }

    #[test]
    fn the_plus_button_makes_a_note_and_the_title_gets_the_typing() {
        let mut screen = screen(&[]);
        screen.ui.click("New note");
        assert!(screen.notes().get_has_active());
        assert_eq!(screen.notes().get_focus_title(), 1, "the title is asked to take the cursor");
        screen.ui.window.window().dispatch_event(WindowEvent::WindowActiveChanged(true));
    }

    #[test]
    fn ctrl_n_makes_a_note_wherever_the_cursor_is() {
        let mut screen = screen(&[]);
        screen.chord(&[Key::Control], "n");
        assert!(screen.notes().get_has_active());
        // Again, with the cursor in the title field now.
        screen.type_text("first");
        assert_eq!(screen.notes().get_title(), "first");
        screen.chord(&[Key::Control], "n");
        assert_eq!(screen.ui.app.store.len(), 2, "a second new note; the first has a title");
        assert_eq!(screen.notes().get_title(), "");
        screen.writer_done(1);
    }

    #[test]
    fn ctrl_f_and_ctrl_k_send_the_typing_to_the_search_and_escape_clears_it() {
        let mut screen =
            screen(&[("a.md", "---\ntitle: Apple\n---\nfruit"), ("b.md", "---\ntitle: Bread\n---\nbaked")]);
        assert_eq!(screen.notes().get_rows().row_count(), 2);

        screen.chord(&[Key::Control], "f");
        screen.type_text("app");
        assert_eq!(screen.notes().get_search(), "app");
        assert_eq!(screen.notes().get_rows().row_count(), 1);

        screen.chord(&[Key::Control], "k");
        screen.type_text("l");
        assert_eq!(screen.notes().get_search(), "appl", "Ctrl+K focuses the same field");

        screen.key(char::from(Key::Escape).to_string());
        screen.ui.apply_sent();
        assert_eq!(screen.notes().get_search(), "");
        assert_eq!(screen.notes().get_rows().row_count(), 2, "everything is listed again");
    }

    #[test]
    fn ctrl_s_and_ctrl_shift_p_act_on_the_open_note() {
        let mut screen = screen(&[("a.md", "---\ntitle: Apple\n---\nfruit")]);
        screen.ui.click("Apple");
        assert_eq!(screen.notes().get_active_id(), "a");
        assert!(!screen.notes().get_pinned());

        screen.chord(&[Key::Control, Key::Shift], "P");
        assert!(screen.notes().get_pinned(), "Ctrl+Shift+P pins");
        screen.writer_done(1);
        assert!(std::fs::read_to_string(screen.notes.path().join("a.md")).expect("file").contains("pinned: true"));
        screen.chord(&[Key::Control, Key::Shift], "p");
        assert!(!screen.notes().get_pinned(), "and unpins");
        screen.writer_done(1);

        screen.ui.app.store.set_body("a", "changed");
        screen.chord(&[Key::Control], "s");
        screen.writer_done(1);
        assert!(std::fs::read_to_string(screen.notes.path().join("a.md")).expect("file").ends_with("changed"));
    }

    #[test]
    fn clicking_a_note_opens_it_and_the_buttons_work() {
        let mut screen = screen(&[("a.md", "---\ntitle: Apple\n---\nfruit")]);
        screen.ui.click("Apple");
        assert_eq!(screen.notes().get_body(), "fruit");
        screen.ui.assert_shows("Pin note");
        screen.ui.click("Pin note");
        screen.ui.assert_shows("Unpin note");
        screen.ui.click("Delete note");
        assert!(!screen.notes().get_has_active());
        assert!(screen.notes().get_toast_visible());
        assert_eq!(screen.notes().get_toast_action(), "Undo");
        screen.ui.click("Undo");
        assert!(screen.notes().get_has_active());
        assert!(!screen.notes().get_toast_visible());
        screen.writer_done(3);
    }

    #[test]
    fn the_theme_popover_picks_the_mode_and_the_accent() {
        let mut screen = screen(&[]);
        let look = screen.ui.window.global::<Look>();
        assert_eq!(look.get_swatches().row_count(), Accent::ALL.len());
        assert_eq!(look.get_accent(), 0, "the wallpaper's colours until told otherwise");

        screen.ui.click("Appearance");
        screen.ui.assert_shows("Accent color");
        // The choices are radio buttons, which the test harness cannot click: call what a click calls.
        screen.ui.assert_shows("Violet");
        screen.ui.assert_shows("Dark");
        let look = screen.ui.window.global::<Look>();
        look.invoke_choose_accent(Accent::Violet.index());
        look.invoke_choose_mode(2);
        screen.ui.apply_sent();
        screen.writer_done(2);
        assert_eq!(screen.ui.app.settings.accent, Accent::Violet);
        assert_eq!(screen.ui.app.settings.theme, ThemeMode::Dark);
        let look = screen.ui.window.global::<Look>();
        assert_eq!(look.get_accent(), Accent::Violet.index());
        assert_eq!(screen.ui.window.global::<crate::Theme>().get_appearance(), 2);
        let accent = screen.ui.app.shared.colors.dark.accent;
        assert_eq!(screen.ui.window.global::<crate::Theme>().get_accent_dark(), accent);

        let text = std::fs::read_to_string(screen.ui.app.dirs.config_file()).expect("config written");
        assert!(text.contains("accent = \"violet\"") && text.contains("theme = \"dark\""), "{text}");
        // The notes folder holds nothing but notes.
        assert_eq!(std::fs::read_dir(screen.notes.path()).expect("dir").count(), 0);
    }

    #[test]
    fn typing_in_the_editor_is_a_body_edit() {
        let mut screen = screen(&[("a.md", "---\ntitle: Apple\n---\n")]);
        screen.ui.click("Apple");
        screen.chord(&[Key::Control], "n");
        screen.type_text("hello");
        assert_eq!(
            screen.ui.app.store.get(&screen.ui.app.active.clone().expect("open")).map(|n| n.title.clone()),
            Some("hello".into())
        );
        // The status bar shows the progress, then the result.
        assert_eq!(screen.notes().get_save_text(), "Saving…");
        assert_eq!(screen.notes().get_counts_text(), "Words: 0 · Characters: 0");
    }

    #[test]
    fn modifier_keys_alone_do_nothing() {
        // Slint spells Shift, Control, Alt and AltGr as control characters.
        let mut screen = screen(&[("a.md", "---\ntitle: Apple\n---\nfruit")]);
        screen.ui.click("Apple");
        for key in [Key::Shift, Key::Control, Key::Alt, Key::AltGr, Key::ShiftR, Key::ControlR, Key::CapsLock] {
            screen.key(char::from(key).to_string());
        }
        assert!(screen.ui.apply_sent().is_empty());
        assert!(!screen.notes().get_pinned());
        assert!(!screen.ui.app.store.has_unsaved());
        assert_eq!(screen.ui.app.saving, 0);
    }

    #[test]
    fn copy_puts_the_note_on_the_clipboard() {
        let mut screen = screen(&[("a.md", "---\ntitle: Apple\n---\nfruit")]);
        screen.ui.click("Apple");
        screen.ui.send(Message::Copy(Format::Markdown));
        // Paste it into the search field with Ctrl+V.
        screen.chord(&[Key::Control], "f");
        screen.chord(&[Key::Control], "v");
        let pasted = screen.notes().get_search().to_string();
        assert!(pasted.contains("# Apple") && pasted.contains("fruit"), "pasted {pasted:?}");
    }
}
