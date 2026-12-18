//! Plain-Markdown note storage.
//!
//! # File format
//!
//! One note is one `<id>.md` file directly inside the notes directory. The
//! `id` is the file name without `.md`; it is chosen once (a timestamp such as
//! `20261218-153012`) and never changes, so renaming a note never renames or
//! duplicates files and external links to the file keep working.
//!
//! The metadata is a minimal YAML frontmatter block at the top of the file:
//!
//! ```text
//! ---
//! title: "Shopping list"
//! pinned: true
//! ---
//! The Markdown body starts right here.
//! ```
//!
//! **Why frontmatter and not a sidecar `index.json`:** every file stays
//! self-contained. Obsidian shows the block as Properties, Kate shows it as
//! plain text, and copying, syncing or editing files outside the app cannot
//! leave an index out of date. Keys this app does not know (`tags:`,
//! `aliases:`, …) are kept verbatim when a note is saved. The *updated*
//! timestamp is the file's modification time, so it needs no key at all.
//! A file with no `title` key (a note written elsewhere) is titled after its
//! file name until it is edited.
//!
//! # Threading
//!
//! [`Store`] is plain in-memory state and does no disk I/O of its own, except
//! for the small `exists()` checks that keep new names unique. Every change
//! that has to reach the disk is returned as a [`Job`]; the app hands those to
//! a [`Worker`], one thread that runs them in order, so the UI thread never
//! waits for the disk and a late save cannot overtake a delete.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc;
use std::thread;
use std::time::SystemTime;

/// Where deleted notes wait, inside the notes directory. It starts with a dot,
/// so notes apps and [`Store::open`] skip it.
pub const TRASH_DIR: &str = ".trash";

/// Writes `content` to `path` so that a crash leaves either the old file or
/// the new one, never half of it: the data goes to a hidden temporary file in
/// the same directory, is flushed, and is renamed over the target.
///
/// `mtime` sets the modification time of the result (used to pin a note
/// without making it look edited). Missing parent directories are created.
pub fn atomic_write(path: &Path, content: &[u8], mtime: Option<SystemTime>) -> io::Result<()> {
    let name =
        path.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path has no file name"))?;
    let dir = path.parent().filter(|p| !p.as_os_str().is_empty()).unwrap_or(Path::new("."));
    fs::create_dir_all(dir)?;
    let tmp = dir.join(format!(".{}.{}.tmp", name.to_string_lossy(), std::process::id()));

    let result = (|| {
        let mut file = File::create(&tmp)?;
        file.write_all(content)?;
        if let Ok(meta) = fs::metadata(path) {
            // Keep the mode of the file being replaced; failure is harmless.
            let _ = file.set_permissions(meta.permissions());
        }
        if let Some(time) = mtime {
            file.set_modified(time)?;
        }
        file.sync_all()?;
        fs::rename(&tmp, path)
    })();
    match result {
        Ok(()) => {
            // Make the rename itself durable. Not every file system allows it.
            if let Ok(dir) = File::open(dir) {
                let _ = dir.sync_all();
            }
            Ok(())
        }
        Err(err) => {
            let _ = fs::remove_file(&tmp);
            Err(err)
        }
    }
}

/// `dir/stem.ext`, or `dir/stem-1.ext`, `dir/stem-2.ext`, … if that exists
/// or is in `reserved` (names promised to writes that have not happened yet).
pub fn unique_path(dir: &Path, stem: &str, ext: &str, reserved: &[PathBuf]) -> PathBuf {
    let free = |path: &PathBuf| !path.exists() && !reserved.contains(path);
    let first = dir.join(format!("{stem}.{ext}"));
    if free(&first) {
        return first;
    }
    (1..).map(|n| dir.join(format!("{stem}-{n}.{ext}"))).find(free).expect("an unbounded range has a free name")
}

/// A file name for exporting a note: the title without what file systems
/// reject, at most 80 characters, `Untitled` when nothing is left.
pub fn export_stem(title: &str, untitled: &str) -> String {
    let cleaned: String =
        title.chars().map(|c| if c.is_control() || "/\\:*?\"<>|".contains(c) { '_' } else { c }).take(80).collect();
    let cleaned = cleaned.trim().trim_matches('.').trim();
    if cleaned.is_empty() { untitled.to_owned() } else { cleaned.to_owned() }
}

/// Words (runs of non-blank characters) and characters of `text`.
pub fn stats(text: &str) -> (usize, usize) {
    (text.split_whitespace().count(), text.chars().count())
}

// --- frontmatter ---

/// Splits `---\n…\n---\n` off the start of `text`. `None` when there is no
/// block or it is never closed (then the whole file is the body).
fn split_frontmatter(text: &str) -> Option<(&str, &str)> {
    let rest = text.strip_prefix("---\n").or_else(|| text.strip_prefix("---\r\n"))?;
    let mut offset = 0;
    for line in rest.split_inclusive('\n') {
        if line.trim_end_matches(['\r', '\n']) == "---" {
            return Some((&rest[..offset], &rest[offset + line.len()..]));
        }
        offset += line.len();
    }
    None
}

/// The value of `key: value`, if `line` is that key (not indented).
fn key_value<'a>(line: &'a str, key: &str) -> Option<&'a str> {
    line.strip_prefix(key)?.strip_prefix(':').map(str::trim)
}

fn unquote(value: &str) -> String {
    if let Some(inner) = value.strip_prefix('"').and_then(|v| v.strip_suffix('"')) {
        let mut out = String::with_capacity(inner.len());
        let mut chars = inner.chars();
        while let Some(c) = chars.next() {
            if c != '\\' {
                out.push(c);
                continue;
            }
            match chars.next() {
                Some('n') => out.push('\n'),
                Some('t') => out.push('\t'),
                Some('r') => out.push('\r'),
                Some(other) => out.push(other),
                None => out.push('\\'),
            }
        }
        out
    } else if let Some(inner) = value.strip_prefix('\'').and_then(|v| v.strip_suffix('\'')) {
        inner.replace("''", "'")
    } else {
        value.to_owned()
    }
}

/// A YAML scalar for `title`: plain when that is unambiguous, else quoted.
fn quote(value: &str) -> String {
    let plain = value.chars().next().is_some_and(char::is_alphabetic)
        && value.chars().all(|c| c.is_alphanumeric() || " ._-,()!?'".contains(c))
        && !value.ends_with(' ')
        && !["true", "false", "null", "yes", "no", "on", "off"].contains(&value.to_lowercase().as_str());
    if plain {
        return value.to_owned();
    }
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for c in value.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

// --- notes ---

#[derive(Debug, Clone)]
pub struct Note {
    /// File name without `.md`; never changes.
    pub id: String,
    pub title: String,
    pub body: String,
    pub pinned: bool,
    /// When it was last edited: the file's time, or now after an edit.
    pub modified: SystemTime,
    /// Frontmatter lines of other tools, written back as they were.
    extra: String,
    /// Lower-case title and body, for [`Store::view`].
    haystack: String,
    /// Edited since the last [`Store::take_write`].
    dirty: bool,
    /// The file exists. A note created and left blank never gets one.
    on_disk: bool,
}

impl Note {
    fn new(id: String, title: String, body: String, modified: SystemTime) -> Self {
        let mut note = Self {
            id,
            title,
            body,
            pinned: false,
            modified,
            extra: String::new(),
            haystack: String::new(),
            dirty: false,
            on_disk: false,
        };
        note.reindex();
        note
    }

    /// Reads a note from the text of its file. Never fails: text without a
    /// valid frontmatter block is all body.
    fn parse(id: &str, text: &str, modified: SystemTime) -> Self {
        let text = text.strip_prefix('\u{feff}').unwrap_or(text);
        let mut title = None;
        let mut pinned = false;
        let mut extra = String::new();
        let body = match split_frontmatter(text) {
            Some((front, body)) => {
                for line in front.lines() {
                    if let Some(value) = key_value(line, "title") {
                        title = Some(unquote(value));
                    } else if let Some(value) = key_value(line, "pinned") {
                        pinned = value == "true";
                    } else {
                        extra.push_str(line);
                        extra.push('\n');
                    }
                }
                body
            }
            None => text,
        };
        let mut note = Self::new(id.to_owned(), title.unwrap_or_else(|| id.to_owned()), body.to_owned(), modified);
        note.pinned = pinned;
        note.extra = extra;
        note.on_disk = true;
        note
    }

    fn reindex(&mut self) {
        self.haystack = format!("{}\n{}", self.title, self.body).to_lowercase();
    }

    /// The text of the file.
    pub fn file_text(&self) -> String {
        let mut text = String::with_capacity(self.body.len() + self.extra.len() + 64);
        text.push_str("---\ntitle: ");
        text.push_str(&quote(&self.title));
        text.push('\n');
        if self.pinned {
            text.push_str("pinned: true\n");
        }
        text.push_str(&self.extra);
        text.push_str("---\n");
        text.push_str(&self.body);
        text
    }

    /// The note as one Markdown document: the title as a heading, then the body.
    pub fn to_markdown(&self) -> String {
        match self.title.trim() {
            "" => self.body.clone(),
            title => format!("# {title}\n\n{}", self.body),
        }
    }

    /// The note without Markdown marks: heading `#`s, `**`/`__` emphasis,
    /// backticks and code fences are removed; everything else stays.
    pub fn to_plain_text(&self) -> String {
        let mut out = String::new();
        if !self.title.trim().is_empty() {
            out.push_str(self.title.trim());
            out.push_str("\n\n");
        }
        let mut lines = self.body.lines().peekable();
        while let Some(line) = lines.next() {
            let trimmed = line.trim_start();
            if trimmed.starts_with("```") || trimmed.starts_with("~~~") {
                continue;
            }
            let line = if trimmed.starts_with('#') { trimmed.trim_start_matches('#').trim_start() } else { line };
            out.push_str(&line.replace("**", "").replace("__", "").replace('`', ""));
            if lines.peek().is_some() {
                out.push('\n');
            }
        }
        out
    }
}

/// What the disk has to do. See [`Worker`].
#[derive(Debug)]
pub enum Job {
    /// [`atomic_write`].
    Write { path: PathBuf, content: String, mtime: Option<SystemTime> },
    /// Renames `from` to `to`. Fails, rather than overwrites, if `to` exists.
    Move { from: PathBuf, to: PathBuf },
}

impl Job {
    pub fn run(self) -> io::Result<()> {
        match self {
            Self::Write { path, content, mtime } => atomic_write(&path, content.as_bytes(), mtime),
            Self::Move { from, to } => {
                if to.exists() {
                    return Err(io::Error::new(
                        io::ErrorKind::AlreadyExists,
                        format!("{} already exists", to.display()),
                    ));
                }
                if let Some(parent) = to.parent() {
                    fs::create_dir_all(parent)?;
                }
                fs::rename(from, to)
            }
        }
    }
}

/// A note waiting in the trash, with where it came from.
#[derive(Debug)]
struct Trashed {
    note: Note,
    from: PathBuf,
    to: PathBuf,
}

/// What [`Store::trash`] asks the disk to do.
#[derive(Debug)]
pub struct Trashing {
    /// In this order.
    pub jobs: Vec<Job>,
    /// There is something to bring back with [`Store::restore`].
    pub undoable: bool,
}

#[derive(Debug)]
pub struct Store {
    dir: PathBuf,
    notes: Vec<Note>,
    trashed: Vec<Trashed>,
    /// Files [`Store::open`] could not read, one sentence each.
    pub warnings: Vec<String>,
}

impl Store {
    /// Reads every `*.md` file in `dir` (not in sub-folders; not hidden
    /// files). The directory is created if it is missing. A file that cannot
    /// be read — not UTF-8, no permission — is left untouched and reported in
    /// [`Store::warnings`].
    pub fn open(dir: &Path) -> io::Result<Self> {
        fs::create_dir_all(dir)?;
        let mut store = Self { dir: dir.to_owned(), notes: Vec::new(), trashed: Vec::new(), warnings: Vec::new() };
        for entry in fs::read_dir(dir)? {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            let (Some(name), Some(stem)) = (path.file_name().and_then(|n| n.to_str()), path.file_stem()) else {
                continue;
            };
            if name.starts_with('.') || path.extension().and_then(|e| e.to_str()) != Some("md") {
                continue;
            }
            let Ok(meta) = fs::metadata(&path) else { continue };
            if !meta.is_file() {
                continue;
            }
            let id = stem.to_string_lossy().into_owned();
            match fs::read_to_string(&path) {
                Ok(text) => {
                    let modified = meta.modified().unwrap_or_else(|_| SystemTime::now());
                    store.notes.push(Note::parse(&id, &text, modified));
                }
                Err(err) => store.warnings.push(format!("{name}: {err}")),
            }
        }
        Ok(store)
    }

    pub fn len(&self) -> usize {
        self.notes.len()
    }

    pub fn is_empty(&self) -> bool {
        self.notes.is_empty()
    }

    pub fn get(&self, id: &str) -> Option<&Note> {
        self.notes.iter().find(|n| n.id == id)
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut Note> {
        self.notes.iter_mut().find(|n| n.id == id)
    }

    fn path_of(&self, id: &str) -> PathBuf {
        self.dir.join(format!("{id}.md"))
    }

    /// The notes that contain every word of `query` (case-insensitive, in the
    /// title or the body; all of them when the query is blank): pinned notes
    /// first, then the most recently edited.
    pub fn view(&self, query: &str) -> Vec<&Note> {
        let terms: Vec<String> = query.split_whitespace().map(str::to_lowercase).collect();
        let mut notes: Vec<&Note> =
            self.notes.iter().filter(|n| terms.iter().all(|t| n.haystack.contains(t.as_str()))).collect();
        notes.sort_by(|a, b| b.pinned.cmp(&a.pinned).then(b.modified.cmp(&a.modified)).then_with(|| a.id.cmp(&b.id)));
        notes
    }

    fn id_taken(&self, id: &str) -> bool {
        self.notes.iter().any(|n| n.id == id)
            || self.trashed.iter().any(|t| t.note.id == id)
            || self.path_of(id).exists()
    }

    /// A new, blank note. It is only in memory: its file is written by the
    /// first [`take_write`](Self::take_write) after it has content, so a note
    /// that is never typed into leaves nothing behind.
    pub fn create(&mut self) -> String {
        let base = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        let mut id = base.clone();
        let mut n = 1;
        while self.id_taken(&id) {
            id = format!("{base}-{n}");
            n += 1;
        }
        self.notes.push(Note::new(id.clone(), String::new(), String::new(), SystemTime::now()));
        id
    }

    /// Forgets `id` if it is still the blank note [`create`](Self::create)
    /// made. Returns whether it did.
    pub fn discard_if_blank(&mut self, id: &str) -> bool {
        let blank = self
            .get(id)
            .is_some_and(|n| !n.on_disk && !n.dirty && !n.pinned && n.title.is_empty() && n.body.is_empty());
        if blank {
            self.notes.retain(|n| n.id != id);
        }
        blank
    }

    fn touch(note: &mut Note) {
        note.modified = SystemTime::now();
        note.dirty = true;
        note.reindex();
    }

    /// Changes the title in memory. Returns whether it differed.
    pub fn set_title(&mut self, id: &str, title: &str) -> bool {
        match self.get_mut(id) {
            Some(note) if note.title != title => {
                note.title = title.to_owned();
                Self::touch(note);
                true
            }
            _ => false,
        }
    }

    /// Changes the body in memory. Returns whether it differed.
    pub fn set_body(&mut self, id: &str, body: &str) -> bool {
        match self.get_mut(id) {
            Some(note) if note.body != body => {
                note.body = body.to_owned();
                Self::touch(note);
                true
            }
            _ => false,
        }
    }

    /// Whether any note has changes the disk has not been asked to write.
    pub fn has_unsaved(&self) -> bool {
        self.notes.iter().any(|n| n.dirty)
    }

    fn write_job(&self, note: &Note, keep_time: bool) -> Job {
        Job::Write {
            path: self.path_of(&note.id),
            content: note.file_text(),
            mtime: keep_time.then_some(note.modified),
        }
    }

    /// The write that saves note `id`, if it has unsaved changes.
    pub fn take_write(&mut self, id: &str) -> Option<Job> {
        let note = self.get(id).filter(|n| n.dirty)?;
        let job = self.write_job(note, false);
        let note = self.get_mut(id)?;
        note.dirty = false;
        note.on_disk = true;
        Some(job)
    }

    /// The writes for every note with unsaved changes, with the note's id.
    pub fn take_all_writes(&mut self) -> Vec<(String, Job)> {
        let ids: Vec<String> = self.notes.iter().filter(|n| n.dirty).map(|n| n.id.clone()).collect();
        ids.into_iter().filter_map(|id| self.take_write(&id).map(|job| (id, job))).collect()
    }

    /// A write for `id` failed: its text is still unsaved.
    pub fn mark_unsaved(&mut self, id: &str) {
        if let Some(note) = self.get_mut(id) {
            note.dirty = true;
        }
    }

    /// Pins or unpins `id` and returns the write for it. The note keeps its
    /// edit time: pinning is not editing. `None` if there is no such note or
    /// nothing changed.
    pub fn set_pinned(&mut self, id: &str, pinned: bool) -> Option<Job> {
        let note = self.get_mut(id).filter(|n| n.pinned != pinned)?;
        note.pinned = pinned;
        note.dirty = false;
        note.on_disk = true;
        let note = self.get(id)?;
        Some(self.write_job(note, true))
    }

    /// Takes `id` out of the list and moves its file to `.trash/`. Unsaved
    /// changes are written first, so [`restore`](Self::restore) brings back
    /// the note as it was on screen. A blank, never-saved note just vanishes.
    pub fn trash(&mut self, id: &str) -> Option<Trashing> {
        let index = self.notes.iter().position(|n| n.id == id)?;
        let mut jobs = Vec::new();
        if let Some(job) = self.take_write(id) {
            jobs.push(job);
        }
        let note = self.notes.remove(index);
        if !note.on_disk {
            return Some(Trashing { jobs: Vec::new(), undoable: false });
        }
        let from = self.path_of(&note.id);
        let trash = self.dir.join(TRASH_DIR);
        let to = unique_path(&trash, &note.id, "md", &[]);
        jobs.push(Job::Move { from: from.clone(), to: to.clone() });
        self.trashed.push(Trashed { note, from, to });
        Some(Trashing { jobs, undoable: true })
    }

    /// Whether [`restore`](Self::restore) has anything to bring back.
    #[cfg(test)]
    pub fn can_restore(&self) -> bool {
        !self.trashed.is_empty()
    }

    /// Brings back the note deleted last: the id and the move that returns
    /// its file. Calling it again goes further back.
    pub fn restore(&mut self) -> Option<(String, Job)> {
        let Trashed { note, from, to } = self.trashed.pop()?;
        let id = note.id.clone();
        self.notes.push(note);
        Some((id, Job::Move { from: to, to: from }))
    }

    /// The move to the trash failed, so the file is still where it was: the
    /// note comes back, as it was, without a job.
    pub fn cancel_trash(&mut self, id: &str) {
        if let Some(index) = self.trashed.iter().position(|t| t.note.id == id) {
            let Trashed { note, .. } = self.trashed.remove(index);
            self.notes.push(note);
        }
    }

    /// Takes `id` out of the list without touching any file.
    pub fn forget(&mut self, id: &str) {
        self.notes.retain(|n| n.id != id);
    }

    /// The write job for text that is not a note, such as the settings.
    pub fn write_file(path: PathBuf, content: String) -> Job {
        Job::Write { path, content, mtime: None }
    }
}

// --- the thread that touches the disk ---

enum Request<T> {
    Run(T, Job),
    Stop(T),
}

/// One thread that runs [`Job`]s in the order they were submitted and reports
/// each result, with the tag it was submitted with, to a callback.
pub struct Worker<T> {
    tx: mpsc::Sender<Request<T>>,
}

impl<T: Send + 'static> Worker<T> {
    /// Starts the thread. `done` runs on it, after every job and after
    /// [`stop`](Self::stop).
    pub fn spawn(mut done: impl FnMut(T, Result<(), String>) + Send + 'static) -> io::Result<Self> {
        let (tx, rx) = mpsc::channel::<Request<T>>();
        thread::Builder::new().name("koon-notes-io".into()).spawn(move || {
            while let Ok(request) = rx.recv() {
                match request {
                    Request::Run(tag, job) => done(tag, job.run().map_err(|e| e.to_string())),
                    Request::Stop(tag) => {
                        done(tag, Ok(()));
                        break;
                    }
                }
            }
        })?;
        Ok(Self { tx })
    }

    /// Queues `job`. `false` if the thread is gone.
    pub fn submit(&self, tag: T, job: Job) -> bool {
        self.tx.send(Request::Run(tag, job)).is_ok()
    }

    /// Reports `tag` once everything queued before has run, then ends the
    /// thread. `false` if the thread is already gone.
    pub fn stop(&self, tag: T) -> bool {
        self.tx.send(Request::Stop(tag)).is_ok()
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicUsize, Ordering};

    /// A fresh directory under the system's temporary one, removed on drop.
    pub struct TempDir(PathBuf);

    impl TempDir {
        pub fn new() -> Self {
            static NEXT: AtomicUsize = AtomicUsize::new(0);
            let path = std::env::temp_dir().join(format!(
                "koon-notes-test-{}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir_all(&path).expect("temp dir");
            Self(path)
        }

        pub fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::testutil::TempDir;
    use super::*;

    fn run(jobs: impl IntoIterator<Item = Job>) {
        for job in jobs {
            job.run().expect("job runs");
        }
    }

    /// Creates a note, types into it and saves it.
    fn add(store: &mut Store, title: &str, body: &str) -> String {
        let id = store.create();
        store.set_title(&id, title);
        store.set_body(&id, body);
        run(store.take_write(&id));
        id
    }

    fn at(store: &mut Store, id: &str, secs: u64) {
        store.get_mut(id).expect("note").modified = SystemTime::UNIX_EPOCH + Duration::from_secs(secs);
    }

    fn ids<'a>(notes: &[&'a Note]) -> Vec<&'a str> {
        notes.iter().map(|n| n.id.as_str()).collect()
    }

    #[test]
    fn open_creates_a_missing_directory_and_starts_empty() {
        let tmp = TempDir::new();
        let dir = tmp.path().join("a/b/notes");
        let store = Store::open(&dir).expect("opens");
        assert!(dir.is_dir());
        assert!(store.is_empty());
        assert!(store.warnings.is_empty());
    }

    #[test]
    fn create_save_and_reload() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let id = add(&mut store, "Groceries", "milk\neggs\n");

        let file = fs::read_to_string(tmp.path().join(format!("{id}.md"))).expect("file");
        assert_eq!(file, "---\ntitle: Groceries\n---\nmilk\neggs\n");

        let again = Store::open(tmp.path()).expect("reopens");
        let note = again.get(&id).expect("loaded");
        assert_eq!((note.title.as_str(), note.body.as_str(), note.pinned), ("Groceries", "milk\neggs\n", false));
    }

    #[test]
    fn a_blank_new_note_leaves_no_file() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let id = store.create();
        assert!(store.take_write(&id).is_none());
        assert!(store.discard_if_blank(&id));
        assert!(store.is_empty());
        assert_eq!(fs::read_dir(tmp.path()).expect("dir").count(), 0);

        // Once typed into, it is kept.
        let id = store.create();
        store.set_body(&id, "x");
        assert!(!store.discard_if_blank(&id));
    }

    #[test]
    fn new_ids_never_collide() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let ids: Vec<String> = (0..5).map(|_| store.create()).collect();
        let mut unique = ids.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(unique.len(), 5);
    }

    #[test]
    fn atomic_write_replaces_and_leaves_no_temporary_file() {
        let tmp = TempDir::new();
        let path = tmp.path().join("n.md");
        atomic_write(&path, b"one", None).expect("first");
        atomic_write(&path, b"two", None).expect("second");
        assert_eq!(fs::read_to_string(&path).expect("read"), "two");
        let names: Vec<_> = fs::read_dir(tmp.path()).expect("dir").map(|e| e.expect("entry").file_name()).collect();
        assert_eq!(names, ["n.md"]);
    }

    #[test]
    fn failed_atomic_write_keeps_the_target_and_cleans_up() {
        let tmp = TempDir::new();
        // The target is a directory, so the final rename must fail.
        let target = tmp.path().join("n.md");
        fs::create_dir(&target).expect("dir");
        fs::write(target.join("keep"), "x").expect("file");
        assert!(atomic_write(&target, b"data", None).is_err());
        assert!(target.join("keep").is_file());
        let leftovers = fs::read_dir(tmp.path()).expect("dir").count();
        assert_eq!(leftovers, 1, "the temporary file was removed");
    }

    #[test]
    fn atomic_write_can_set_the_modification_time() {
        let tmp = TempDir::new();
        let path = tmp.path().join("n.md");
        let then = SystemTime::UNIX_EPOCH + Duration::from_secs(1_000_000);
        atomic_write(&path, b"x", Some(then)).expect("write");
        assert_eq!(fs::metadata(&path).and_then(|m| m.modified()).expect("mtime"), then);
    }

    #[test]
    fn editing_marks_unsaved_and_saving_clears_it() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let id = add(&mut store, "T", "b");
        assert!(!store.has_unsaved());
        assert!(!store.set_body(&id, "b"), "same text is not an edit");
        assert!(store.set_body(&id, "b2"));
        assert!(store.has_unsaved());
        assert!(store.take_write(&id).is_some());
        assert!(!store.has_unsaved());
        assert!(store.take_write(&id).is_none());
    }

    #[test]
    fn search_is_case_insensitive_over_title_and_body() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let a = add(&mut store, "Rust Tips", "ownership and borrowing");
        let b = add(&mut store, "Recipes", "Pasta with TOMATO sauce");
        at(&mut store, &a, 10);
        at(&mut store, &b, 20);

        assert_eq!(ids(&store.view("")), [b.as_str(), a.as_str()]);
        assert_eq!(ids(&store.view("   ")).len(), 2);
        assert_eq!(ids(&store.view("rust")), [a.as_str()]);
        assert_eq!(ids(&store.view("RUST")), [a.as_str()]);
        assert_eq!(ids(&store.view("tomato")), [b.as_str()]);
        assert_eq!(ids(&store.view("recipes pasta")), [b.as_str()], "every word has to match");
        assert!(store.view("rust pasta").is_empty());
        assert!(store.view("nothing like this").is_empty());
        // Unicode.
        let c = add(&mut store, "Çay", "Üsküdar'a gider iken");
        assert_eq!(ids(&store.view("çay")), [c.as_str()]);
        assert_eq!(ids(&store.view("ÜSKÜDAR")), [c.as_str()]);
    }

    #[test]
    fn search_sees_unsaved_edits() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let id = store.create();
        store.set_body(&id, "needle");
        assert_eq!(store.view("needle").len(), 1);
    }

    #[test]
    fn pinned_notes_come_first_then_the_most_recent() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let old = add(&mut store, "old", "");
        let mid = add(&mut store, "mid", "");
        let new = add(&mut store, "new", "");
        at(&mut store, &old, 100);
        at(&mut store, &mid, 200);
        at(&mut store, &new, 300);
        assert_eq!(ids(&store.view("")), [new.as_str(), mid.as_str(), old.as_str()]);

        run(store.set_pinned(&old, true));
        assert_eq!(ids(&store.view("")), [old.as_str(), new.as_str(), mid.as_str()]);

        run(store.set_pinned(&mid, true));
        assert_eq!(ids(&store.view("")), [mid.as_str(), old.as_str(), new.as_str()]);

        run(store.set_pinned(&old, false));
        assert_eq!(ids(&store.view("")), [mid.as_str(), new.as_str(), old.as_str()]);
        assert!(store.set_pinned(&old, false).is_none(), "no change, no write");
    }

    #[test]
    fn pinning_survives_a_restart_and_keeps_the_edit_time() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let id = add(&mut store, "T", "b");
        let then = SystemTime::UNIX_EPOCH + Duration::from_secs(5_000_000);
        at(&mut store, &id, 5_000_000);
        run(store.set_pinned(&id, true));

        let again = Store::open(tmp.path()).expect("reopens");
        let note = again.get(&id).expect("loaded");
        assert!(note.pinned);
        assert_eq!(note.modified, then, "pinning is not an edit");
    }

    #[test]
    fn delete_and_undo_round_trip() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let id = add(&mut store, "Keep me", "important");
        let file = tmp.path().join(format!("{id}.md"));

        let trashing = store.trash(&id).expect("trashed");
        assert!(trashing.undoable);
        run(trashing.jobs);
        assert!(store.get(&id).is_none());
        assert!(!file.exists());
        assert!(tmp.path().join(TRASH_DIR).join(format!("{id}.md")).is_file());
        assert!(store.can_restore());
        // The trash is not part of the list, not even after a restart.
        assert!(Store::open(tmp.path()).expect("reopens").is_empty());

        let (restored, job) = store.restore().expect("restored");
        run([job]);
        assert_eq!(restored, id);
        assert_eq!(store.get(&id).map(|n| n.body.as_str()), Some("important"));
        assert!(file.is_file());
        assert!(!store.can_restore());
        assert!(store.restore().is_none());
    }

    #[test]
    fn undo_goes_back_one_deletion_at_a_time() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let a = add(&mut store, "a", "");
        let b = add(&mut store, "b", "");
        run(store.trash(&a).expect("a").jobs);
        run(store.trash(&b).expect("b").jobs);
        assert_eq!(store.restore().map(|(id, job)| (id, run([job]))).map(|(id, ())| id), Some(b));
        assert_eq!(store.restore().map(|(id, job)| (id, run([job]))).map(|(id, ())| id), Some(a));
    }

    #[test]
    fn deleting_saves_unsaved_text_first_so_undo_restores_it() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let id = add(&mut store, "T", "old");
        store.set_body(&id, "newest words");
        let trashing = store.trash(&id).expect("trashed");
        assert_eq!(trashing.jobs.len(), 2, "write, then move");
        run(trashing.jobs);
        let (_, job) = store.restore().expect("restored");
        run([job]);
        let again = Store::open(tmp.path()).expect("reopens");
        assert_eq!(again.get(&id).map(|n| n.body.as_str()), Some("newest words"));
    }

    #[test]
    fn deleting_a_blank_unsaved_note_is_not_undoable() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let id = store.create();
        let trashing = store.trash(&id).expect("trashed");
        assert!(!trashing.undoable && trashing.jobs.is_empty());
        assert!(store.is_empty() && !store.can_restore());
    }

    #[test]
    fn restore_never_overwrites_a_file_that_appeared_meanwhile() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let id = add(&mut store, "T", "mine");
        run(store.trash(&id).expect("trashed").jobs);
        fs::write(tmp.path().join(format!("{id}.md")), "someone else's").expect("write");
        let (_, job) = store.restore().expect("restored");
        assert!(job.run().is_err());
        assert_eq!(fs::read_to_string(tmp.path().join(format!("{id}.md"))).expect("read"), "someone else's");
    }

    #[test]
    fn trashing_the_same_id_twice_does_not_clash_in_the_trash() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let id = add(&mut store, "T", "first");
        run(store.trash(&id).expect("trashed").jobs);
        // An older copy is already in the trash.
        let (_, job) = store.restore().expect("restored");
        run([job]);
        fs::write(tmp.path().join(TRASH_DIR).join(format!("{id}.md")), "old trash").expect("write");
        run(store.trash(&id).expect("trashed again").jobs);
        assert_eq!(fs::read_dir(tmp.path().join(TRASH_DIR)).expect("dir").count(), 2);
    }

    #[test]
    fn a_failed_trash_brings_the_note_back_and_a_failed_save_stays_unsaved() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let id = add(&mut store, "T", "kept");
        let _ = store.trash(&id).expect("trashed");
        assert!(store.get(&id).is_none());
        store.cancel_trash(&id);
        assert_eq!(store.get(&id).map(|n| n.body.as_str()), Some("kept"));
        assert!(!store.can_restore());

        assert!(!store.has_unsaved());
        store.mark_unsaved(&id);
        assert!(store.has_unsaved());
        let writes = store.take_all_writes();
        assert_eq!(writes.len(), 1);
        assert_eq!(writes[0].0, id);

        store.forget(&id);
        assert!(store.is_empty());
        assert!(tmp.path().join(format!("{id}.md")).is_file(), "forgetting touches no file");
    }

    #[test]
    fn empty_file_is_an_empty_note_titled_after_its_file() {
        let tmp = TempDir::new();
        fs::write(tmp.path().join("blank.md"), "").expect("write");
        let store = Store::open(tmp.path()).expect("opens");
        let note = store.get("blank").expect("loaded");
        assert_eq!((note.title.as_str(), note.body.as_str(), note.pinned), ("blank", "", false));
    }

    #[test]
    fn corrupt_files_are_skipped_and_reported_but_never_touched() {
        let tmp = TempDir::new();
        fs::write(tmp.path().join("good.md"), "---\ntitle: Good\n---\nbody").expect("write");
        fs::write(tmp.path().join("bad.md"), [0x66, 0x6f, 0xff, 0xfe, 0x00, 0x80]).expect("write");
        let store = Store::open(tmp.path()).expect("opens");
        assert_eq!(store.len(), 1);
        assert_eq!(store.warnings.len(), 1);
        assert!(store.warnings[0].starts_with("bad.md"));
        assert_eq!(fs::read(tmp.path().join("bad.md")).expect("read"), [0x66, 0x6f, 0xff, 0xfe, 0x00, 0x80]);
    }

    #[test]
    fn only_markdown_files_in_the_top_folder_are_notes() {
        let tmp = TempDir::new();
        fs::write(tmp.path().join("note.md"), "x").expect("write");
        fs::write(tmp.path().join("readme.txt"), "x").expect("write");
        fs::write(tmp.path().join(".hidden.md"), "x").expect("write");
        fs::write(tmp.path().join(".note.md.1.tmp"), "x").expect("write");
        fs::create_dir(tmp.path().join("folder.md")).expect("dir");
        fs::create_dir(tmp.path().join("sub")).expect("dir");
        fs::write(tmp.path().join("sub/inner.md"), "x").expect("write");
        fs::create_dir(tmp.path().join(TRASH_DIR)).expect("dir");
        fs::write(tmp.path().join(TRASH_DIR).join("gone.md"), "x").expect("write");
        let store = Store::open(tmp.path()).expect("opens");
        assert_eq!(ids(&store.view("")), ["note"]);
    }

    #[test]
    fn frontmatter_edge_cases() {
        let parse = |text: &str| Note::parse("id", text, SystemTime::UNIX_EPOCH);

        // No frontmatter at all: everything is body, the file name is the title.
        let n = parse("# Heading\ntext");
        assert_eq!((n.title.as_str(), n.body.as_str()), ("id", "# Heading\ntext"));

        // A block that is never closed is just text.
        let n = parse("---\ntitle: Oops\nno end");
        assert_eq!(n.body, "---\ntitle: Oops\nno end");

        // An empty block, CRLF line ends, a BOM.
        assert_eq!(parse("---\n---\nbody").body, "body");
        let n = parse("\u{feff}---\r\ntitle: Win\r\npinned: true\r\n---\r\nbody\r\n");
        assert_eq!((n.title.as_str(), n.pinned, n.body.as_str()), ("Win", true, "body\r\n"));

        // `---` inside the body does not end anything.
        let n = parse("---\ntitle: T\n---\none\n---\ntwo");
        assert_eq!(n.body, "one\n---\ntwo");

        // Quoting styles.
        assert_eq!(parse("---\ntitle: \"a: \\\"b\\\"\"\n---\n").title, "a: \"b\"");
        assert_eq!(parse("---\ntitle: 'it''s'\n---\n").title, "it's");
        assert_eq!(parse("---\ntitle:\n---\n").title, "");
        assert_eq!(parse("---\ntitle:    spaced   \n---\n").title, "spaced");
    }

    #[test]
    fn titles_round_trip_whatever_they_contain() {
        for title in [
            "Plain",
            "",
            "  padded ",
            "true",
            "123",
            "a: b",
            "# not a comment",
            "quote \" and \\ slash",
            "two\nlines",
            "tab\there",
            "Türkçe başlık",
            "日本語",
            "- dash",
            "[list]",
            "trailing ",
            "it's",
        ] {
            let mut note = Note::new("id".into(), title.into(), "body".into(), SystemTime::UNIX_EPOCH);
            note.pinned = true;
            let back = Note::parse("id", &note.file_text(), SystemTime::UNIX_EPOCH);
            assert_eq!(back.title, title, "title {title:?} in {:?}", note.file_text());
            assert!(back.pinned);
            assert_eq!(back.body, "body");
        }
    }

    #[test]
    fn frontmatter_of_other_tools_is_kept() {
        let tmp = TempDir::new();
        let original = "---\ntags:\n  - one\n  - two\naliases: [x]\ntitle: Mine\ncreated: 2026-01-01\n---\nbody\n";
        fs::write(tmp.path().join("n.md"), original).expect("write");
        let mut store = Store::open(tmp.path()).expect("opens");
        store.set_body("n", "changed\n");
        run(store.take_write("n"));
        let saved = fs::read_to_string(tmp.path().join("n.md")).expect("read");
        assert_eq!(
            saved,
            "---\ntitle: Mine\ntags:\n  - one\n  - two\naliases: [x]\ncreated: 2026-01-01\n---\nchanged\n"
        );
    }

    #[test]
    fn body_is_saved_byte_for_byte() {
        let tmp = TempDir::new();
        let mut store = Store::open(tmp.path()).expect("opens");
        let body = "\n\n  leading blanks\r\ntrailing blanks   \n\n\n---\n";
        let id = add(&mut store, "T", body);
        let again = Store::open(tmp.path()).expect("reopens");
        assert_eq!(again.get(&id).map(|n| n.body.as_str()), Some(body));
    }

    #[test]
    fn markdown_and_plain_text_export() {
        let mut note = Note::new(
            "id".into(),
            "Plan".into(),
            "## Goals\n**Ship** `it`\n```rust\nfn x() {}\n```\n- item".into(),
            SystemTime::UNIX_EPOCH,
        );
        assert_eq!(note.to_markdown(), "# Plan\n\n## Goals\n**Ship** `it`\n```rust\nfn x() {}\n```\n- item");
        assert_eq!(note.to_plain_text(), "Plan\n\nGoals\nShip it\nfn x() {}\n- item");
        note.title = "  ".into();
        assert_eq!(note.to_markdown(), note.body);
        assert!(note.to_plain_text().starts_with("Goals"));
    }

    #[test]
    fn export_names_are_safe_and_unique() {
        assert_eq!(export_stem("a/b:c*?", "Untitled"), "a_b_c__");
        assert_eq!(export_stem("  ..  ", "Untitled"), "Untitled");
        assert_eq!(export_stem("", "Untitled"), "Untitled");
        assert_eq!(export_stem(&"x".repeat(200), "U").chars().count(), 80);
        let tmp = TempDir::new();
        assert_eq!(unique_path(tmp.path(), "n", "md", &[]), tmp.path().join("n.md"));
        fs::write(tmp.path().join("n.md"), "").expect("write");
        fs::write(tmp.path().join("n-1.md"), "").expect("write");
        assert_eq!(unique_path(tmp.path(), "n", "md", &[]), tmp.path().join("n-2.md"));
        let reserved = [tmp.path().join("n-2.md")];
        assert_eq!(unique_path(tmp.path(), "n", "md", &reserved), tmp.path().join("n-3.md"));
    }

    #[test]
    fn counts_words_and_characters() {
        assert_eq!(stats(""), (0, 0));
        assert_eq!(stats("one  two\nthree"), (3, 14));
        assert_eq!(stats("çay içtik"), (2, 9));
    }

    #[test]
    fn the_worker_runs_jobs_in_order_and_stops_after_the_last() {
        let tmp = TempDir::new();
        let (tx, rx) = mpsc::channel();
        let worker = Worker::spawn(move |tag: u32, result| {
            tx.send((tag, result)).expect("receiver is alive");
        })
        .expect("spawns");
        let path = tmp.path().join("n.md");
        for (tag, text) in [(1, "first"), (2, "second"), (3, "third")] {
            assert!(worker.submit(tag, Store::write_file(path.clone(), text.into())));
        }
        // A failing job is reported, and later ones still run.
        assert!(worker.submit(4, Job::Move { from: tmp.path().join("missing"), to: tmp.path().join("x") }));
        assert!(worker.stop(99));

        let results: Vec<(u32, bool)> = rx.iter().map(|(tag, r)| (tag, r.is_ok())).collect();
        assert_eq!(results, [(1, true), (2, true), (3, true), (4, false), (99, true)]);
        assert_eq!(fs::read_to_string(&path).expect("read"), "third");
        assert!(!worker.submit(5, Store::write_file(path, "late".into())), "the thread has ended");
    }
}
