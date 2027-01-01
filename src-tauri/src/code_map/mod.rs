//! The code map: Vixen's index of a project's code, so agents find their way with a few small
//! lookups (the `code_*` tools in `hub/code.rs`) instead of reading whole files. Nothing goes
//! into an agent's prompt; it asks when it needs to know.
//!
//! Each project has one map, saved in Vixen's data folder, that holds each file by its git blob
//! hash: the project's own folder and all its worktrees share it, and a file is parsed again
//! only when its content changes. Every lookup first brings the map up to date with the folder
//! the agent works in, uncommitted changes included. Git lists the files and the hashes its
//! index has for them; changed and new files are hashed as they're read. Only content the map
//! hasn't seen is parsed, on every core.
//!
//! The map runs in Vixen, outside an agent's sandbox, so it only reads a folder's own regular
//! files: never through a symbolic link, which could point anywhere on the Mac.

pub mod graph;
mod imports;
pub mod languages;
mod links;
pub mod lookup;
pub mod printed;
pub mod search;
#[cfg(test)]
mod search_quality;

use languages::{FileSymbols, Lang};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::Read as _;
use std::os::unix::fs::{MetadataExt as _, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The largest file the map reads: bigger ones are data or generated, not code to find one's way in.
const MAX_FILE_BYTES: u64 = 2 * 1024 * 1024;
/// A file over this size is often a bundle made for a browser rather than code someone wrote…
const MAYBE_BUNDLED_BYTES: usize = 512 * 1024;
/// …which its lines tell: a bundle's hold more than this many bytes on average.
const WRITTEN_LINE_BYTES: usize = 200;
/// The most files one map holds; a project with more is mapped up to there, in path order.
const MAX_FILES: usize = 40_000;
/// Raised whenever what the map takes from a file changes, so maps saved before are read again.
const FORMAT: u32 = 8;
/// A map is saved once this many files are new to it since it was last saved…
const SAVE_AFTER_FILES: usize = 200;
/// …or once this long has passed, so an agent's every edit doesn't write the whole map again.
const SAVE_INTERVAL: Duration = Duration::from_secs(60);
/// A project's map leaves memory once no lookup has used it for this long; it's read from
/// disk again when one does.
const UNLOAD_AFTER: Duration = Duration::from_mins(30);
/// A changed or new file's hash is remembered by its size and times only once it was last
/// written this long before it was read: some disks keep times to the second, so a file
/// written twice within one could otherwise look unchanged.
const SETTLED_AFTER: Duration = Duration::from_secs(2);

/// The maps of all projects, by project id.
pub struct CodeMaps {
    /// Where each project's map is saved, as `<project id>.json`.
    folder: PathBuf,
    projects: Mutex<HashMap<String, Slot>>,
    /// The most files one map holds: `MAX_FILES`, less in tests.
    max_files: usize,
    /// How long a map stays in memory unused: `UNLOAD_AFTER`, less in tests.
    unload_after: Duration,
    /// `SETTLED_AFTER`, less in tests.
    settled_after: Duration,
    /// `languages::MAX_QUERY_TIME`, less in tests.
    query_time: Duration,
}

/// One project's map, and whether the project is gone.
#[derive(Clone)]
struct Slot {
    /// One lookup at a time brings the map up to date; the others wait for it.
    store: Arc<tokio::sync::Mutex<Store>>,
    /// Set when the project is removed: a lookup that was already running mustn't save its map again.
    forgotten: Arc<AtomicBool>,
    /// When a lookup last started.
    used_at: Arc<Mutex<Instant>>,
}

impl Default for Slot {
    fn default() -> Self {
        Self { store: Arc::default(), forgotten: Arc::default(), used_at: Arc::new(Mutex::new(Instant::now())) }
    }
}

/// One project's map as it is kept in memory.
#[derive(Default)]
struct Store {
    loaded: bool,
    /// What the map knows about each file it has read, by `key`.
    files: HashMap<String, Arc<FileSymbols>>,
    /// The keys each folder's latest lookup used: what's kept is only what's still in one.
    used: HashMap<PathBuf, HashSet<String>>,
    /// Files read since the map was last saved.
    unsaved: usize,
    saved_at: Option<Instant>,
    /// Content that took too long to find definitions in: not tried again until Vixen restarts.
    too_slow: HashSet<String>,
    /// For each folder, the key of each changed or new file's content when it was last read,
    /// with the stamp it had: while the stamp is the same, the file isn't read again.
    stamped: HashMap<PathBuf, HashMap<String, (Stamp, String)>>,
}

/// What tells that a file changed without reading it: which file it is, its size, and when
/// it was last written. Not saved: a file's times and number don't outlive much.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Stamp {
    device: u64,
    inode: u64,
    size: u64,
    modified: (i64, i64),
    changed: (i64, i64),
}

impl Stamp {
    fn of(meta: &std::fs::Metadata) -> Self {
        Self { device: meta.dev(), inode: meta.ino(), size: meta.size(), modified: (meta.mtime(), meta.mtime_nsec()), changed: (meta.ctime(), meta.ctime_nsec()) }
    }

    /// Whether the file was last written at least `settled_after` before `now`.
    fn settled(self, now: SystemTime, settled_after: Duration) -> bool {
        let now = now.duration_since(UNIX_EPOCH).map_or(0, |since| i128::try_from(since.as_nanos()).unwrap_or(i128::MAX));
        let changed = i128::from(self.changed.0) * 1_000_000_000 + i128::from(self.changed.1);
        changed.saturating_add(i128::try_from(settled_after.as_nanos()).unwrap_or(i128::MAX)) <= now
    }
}

/// A project's map as it is saved.
#[derive(Deserialize)]
struct Saved {
    format: u32,
    files: HashMap<String, FileSymbols>,
}

/// `Saved` as it is written: borrowed from the map, not a second copy of it.
#[derive(Serialize)]
struct Saving<'a> {
    format: u32,
    files: HashMap<&'a str, &'a FileSymbols>,
}

/// The code in one folder as the map knows it: what a lookup reads.
pub struct Snapshot {
    pub folder: PathBuf,
    /// In path order.
    pub files: Vec<IndexedFile>,
    /// Files left out because the project has more than the map holds.
    pub left_out: usize,
    /// How many files this lookup read because their content was new to the map.
    pub fresh: usize,
}

pub struct IndexedFile {
    /// Relative to the folder, with `/` between its parts.
    pub path: String,
    pub symbols: Arc<FileSymbols>,
}

/// What reading one of a folder's files found.
pub enum Content {
    Text(Vec<u8>),
    TooBig,
    /// Gone, unreadable, a symbolic link, or not inside the folder.
    Unreadable,
}

/// One of a folder's files the map reads, as git lists it.
struct Listed {
    path: String,
    lang: Lang,
    /// The key of its content as git's index holds it; None for a file changed since, or new.
    indexed: Option<String>,
}

/// What one file read for the map found.
struct ReadFile {
    path: String,
    outcome: Outcome,
    /// Its stamp, if it didn't change while it was read.
    stamp: Option<Stamp>,
}

enum Outcome {
    /// Gone, unreadable or not a file of the folder's own: it is left out.
    Gone,
    /// Content the map knows already, by this key.
    Known(String),
    /// New content, read under this key.
    Parsed(String, FileSymbols),
    /// Too big to read: nothing in it is known, and nothing is kept.
    TooBig(FileSymbols),
    /// Content under this key took too long to find its definitions and imports in: only
    /// its lines and what it's for are known, and nothing is kept.
    TooSlow(String, FileSymbols),
}

/// What reading files for the map goes by.
struct Reading<'a> {
    /// Content the map knows already, by key: not parsed again.
    known: &'a HashMap<String, Arc<FileSymbols>>,
    /// Content that took too long to parse before: not parsed again.
    too_slow: &'a HashSet<String>,
    /// The longest one file's definitions and imports may take to find.
    query_time: Duration,
}

impl CodeMaps {
    pub fn new(folder: PathBuf) -> Self {
        Self { folder, projects: Mutex::new(HashMap::new()), max_files: MAX_FILES, unload_after: UNLOAD_AFTER, settled_after: SETTLED_AFTER, query_time: languages::MAX_QUERY_TIME }
    }

    /// Project `project_id`'s code as it is now in `folder`, the project's own or one of its worktrees.
    pub async fn snapshot(&self, project_id: &str, folder: &Path) -> Result<Snapshot, String> {
        let slot = self.projects.lock().unwrap().entry(project_id.to_string()).or_default().clone();
        *slot.used_at.lock().unwrap() = Instant::now();
        let mut store = slot.store.lock_owned().await;
        let (saved, folder, max_files, settled_after, query_time) = (self.saved(project_id), folder.to_path_buf(), self.max_files, self.settled_after, self.query_time);
        tokio::task::spawn_blocking(move || store.refresh(&saved, &slot.forgotten, &folder, max_files, (settled_after, query_time)))
            .await
            .map_err(|_| "Vixen's code map stopped while reading the project. Try again.".to_string())?
    }

    /// Delete a removed project's map.
    pub fn forget(&self, project_id: &str) {
        if let Some(slot) = self.projects.lock().unwrap().remove(project_id) {
            slot.forgotten.store(true, Ordering::SeqCst);
        }
        let _ = std::fs::remove_file(self.saved(project_id));
    }

    /// Drop every project's map, in memory and on disk, as when the code map is turned off.
    pub fn forget_all(&self) {
        for (_, slot) in self.projects.lock().unwrap().drain() {
            slot.forgotten.store(true, Ordering::SeqCst);
        }
        let _ = std::fs::remove_dir_all(&self.folder);
    }

    /// Let go of the maps no lookup has used for a while, saving what's new in them first.
    /// A map a lookup is using now stays. Does file work, so call it off the async runtime.
    pub fn unload_idle(&self) {
        let idle: Vec<(String, Slot)> = self
            .projects
            .lock()
            .unwrap()
            .iter()
            .filter(|(_, slot)| slot.used_at.lock().unwrap().elapsed() >= self.unload_after)
            .map(|(id, slot)| (id.clone(), slot.clone()))
            .collect();
        for (id, slot) in idle {
            let Ok(mut store) = slot.store.try_lock() else { continue };
            if store.loaded {
                store.unload(&self.saved(&id), &slot.forgotten);
            }
        }
    }

    fn saved(&self, project_id: &str) -> PathBuf {
        self.folder.join(format!("{project_id}.json"))
    }
}

impl Store {
    /// Bring the map up to date with `folder`. `waits` are `settled_after` and `query_time`.
    fn refresh(&mut self, saved: &Path, forgotten: &AtomicBool, folder: &Path, max_files: usize, waits: (Duration, Duration)) -> Result<Snapshot, String> {
        let (settled_after, query_time) = waits;
        if !self.loaded {
            self.files = load(saved);
            self.loaded = true;
        }
        let (listed, left_out) = list(folder, max_files)?;
        // A file whose content git's index names, and the map knows, isn't read at all; nor is
        // one whose stamp is what it was when the map last read it.
        let stamped_before = self.stamped.remove(folder).unwrap_or_default();
        let mut stamped: HashMap<String, (Stamp, String)> = HashMap::new();
        // What each file holds that the index doesn't say, by its path.
        let mut read_keys: HashMap<String, String> = HashMap::new();
        let mut to_read: Vec<&Listed> = Vec::new();
        for file in &listed {
            if file.indexed.as_ref().is_some_and(|key| self.files.contains_key(key)) {
                continue;
            }
            let unchanged = stamped_before.get(&file.path).filter(|(stamp, key)| {
                self.files.contains_key(key) && std::fs::symlink_metadata(folder.join(&file.path)).is_ok_and(|meta| meta.file_type().is_file() && Stamp::of(&meta) == *stamp)
            });
            if let Some((stamp, key)) = unchanged {
                read_keys.insert(file.path.clone(), key.clone());
                stamped.insert(file.path.clone(), (*stamp, key.clone()));
            } else {
                to_read.push(file);
            }
        }
        let read = parse_all(folder, &to_read, &Reading { known: &self.files, too_slow: &self.too_slow, query_time });
        let now = SystemTime::now();
        let mut fresh = 0;
        let mut too_big: HashMap<String, Arc<FileSymbols>> = HashMap::new();
        let mut gone: HashSet<String> = HashSet::new();
        for file in read {
            match file.outcome {
                Outcome::Gone => {
                    gone.insert(file.path);
                }
                Outcome::Known(key) => {
                    if let Some(stamp) = file.stamp.filter(|stamp| stamp.settled(now, settled_after)) {
                        stamped.insert(file.path.clone(), (stamp, key.clone()));
                    }
                    read_keys.insert(file.path, key);
                }
                Outcome::Parsed(key, symbols) => {
                    fresh += 1;
                    self.unsaved += 1;
                    self.files.insert(key.clone(), Arc::new(symbols));
                    if let Some(stamp) = file.stamp.filter(|stamp| stamp.settled(now, settled_after)) {
                        stamped.insert(file.path.clone(), (stamp, key.clone()));
                    }
                    read_keys.insert(file.path, key);
                }
                Outcome::TooBig(symbols) => {
                    too_big.insert(file.path, Arc::new(symbols));
                }
                // Not kept: on a busy Mac a file may run out of time that usually doesn't.
                Outcome::TooSlow(key, symbols) => {
                    self.too_slow.insert(key);
                    too_big.insert(file.path, Arc::new(symbols));
                }
            }
        }
        let (mut files, mut keys) = (Vec::new(), HashSet::new());
        for Listed { path, indexed, .. } in listed {
            if gone.contains(&path) {
                continue;
            }
            if let Some(symbols) = too_big.get(&path) {
                files.push(IndexedFile { path, symbols: symbols.clone() });
                continue;
            }
            let Some(key) = read_keys.remove(&path).or(indexed) else { continue };
            if let Some(symbols) = self.files.get(&key) {
                files.push(IndexedFile { path, symbols: symbols.clone() });
                keys.insert(key);
            }
        }

        // What a removed worktree used is no longer anyone's; what no folder uses goes.
        self.used.retain(|other, _| other.is_dir());
        self.used.insert(folder.to_path_buf(), keys);
        self.stamped.retain(|other, _| other.is_dir());
        self.stamped.insert(folder.to_path_buf(), stamped);
        let used: HashSet<&String> = self.used.values().flatten().collect();
        self.files.retain(|key, _| used.contains(key));
        if save_due(self.unsaved, self.saved_at.map(|at| at.elapsed())) {
            self.save(saved, forgotten);
        }
        Ok(Snapshot { folder: folder.to_path_buf(), files, left_out, fresh })
    }

    /// Save what's new, then hold nothing: the next lookup reads the saved map.
    fn unload(&mut self, saved: &Path, forgotten: &AtomicBool) {
        if self.unsaved > 0 {
            self.save(saved, forgotten);
        }
        *self = Self::default();
    }

    /// Save what the folders looked up since Vixen started still use.
    fn save(&mut self, saved: &Path, forgotten: &AtomicBool) {
        self.unsaved = 0;
        self.saved_at = Some(Instant::now());
        let files = self.files.iter().map(|(key, symbols)| (key.as_str(), &**symbols)).collect();
        let Ok(json) = serde_json::to_string(&Saving { format: FORMAT, files }) else { return };
        if let Some(parent) = saved.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        crate::agents::write_atomically_or_log(saved, &json);
        // The project was removed while this lookup ran: its map goes with it. Checked after
        // writing, as `forget` deletes after setting the flag, so one of the two deletes it.
        if forgotten.load(Ordering::SeqCst) {
            let _ = std::fs::remove_file(saved);
        }
    }
}

/// Whether to save the map now: when there's something new, and enough of it or long enough
/// since the last save. A map never saved yet is saved at once.
fn save_due(unsaved: usize, since_saved: Option<Duration>) -> bool {
    unsaved > 0 && (unsaved >= SAVE_AFTER_FILES || since_saved.is_none_or(|since| since >= SAVE_INTERVAL))
}

/// A saved map, or nothing if there is none or it was saved in another format.
fn load(saved: &Path) -> HashMap<String, Arc<FileSymbols>> {
    let Some(map) = std::fs::read_to_string(saved).ok().and_then(|json| serde_json::from_str::<Saved>(&json).ok()) else {
        return HashMap::new();
    };
    if map.format != FORMAT {
        return HashMap::new();
    }
    map.files.into_iter().map(|(key, symbols)| (key, Arc::new(symbols))).collect()
}

/// The files in `folder` the map reads: git's files, committed or not, without what git
/// ignores, each with the key git's index has for its content where that is what's on disk.
/// In path order, at most `max_files`; the number left out comes with them.
fn list(folder: &Path, max_files: usize) -> Result<(Vec<Listed>, usize), String> {
    if !folder.is_dir() {
        return Err(format!("Vixen's code map can't find {}: the folder is gone.", folder.display()));
    }
    // Only reads, without taking git's index lock: an agent may be committing in the same worktree.
    let git = |args: &[&str]| {
        let mut all = vec!["--no-optional-locks"];
        all.extend_from_slice(args);
        crate::agents::git::run(folder, &all).map_err(|error| {
            if crate::agents::git::run(folder, &["rev-parse", "--git-dir"]).is_err() {
                format!("Vixen's code map needs the project to be a git repository: {error}")
            } else {
                format!("Vixen's code map couldn't list this folder's files. Git said: {error}")
            }
        })
    };
    let mut files: HashMap<String, Option<String>> = HashMap::new();
    for entry in git(&["ls-files", "-z", "--stage"])?.split('\0') {
        let Some((meta, path)) = entry.split_once('\t') else { continue };
        let mut meta = meta.split_whitespace();
        let (mode, hash, stage) = (meta.next().unwrap_or_default(), meta.next().unwrap_or_default(), meta.next().unwrap_or_default());
        // Submodules and symbolic links aren't files of this project's own. A file in a merge
        // conflict has a stage per side; what's on disk is read below.
        if (mode == "100644" || mode == "100755") && stage == "0" {
            files.insert(path.to_string(), Some(hash.to_string()));
        }
    }
    // Changed since the last commit or `git add`, in a conflict, and new: their content isn't
    // in the index, so they're hashed as they're read.
    let changed = git(&["diff", "--name-only", "-z"])?;
    let untracked = git(&["ls-files", "-z", "--others", "--exclude-standard"])?;
    for path in changed.split('\0').chain(untracked.split('\0')).filter(|path| !path.is_empty()) {
        files.remove(path);
        // Only a regular file: git doesn't follow a link, and nor does the map.
        if std::fs::symlink_metadata(folder.join(path)).is_ok_and(|meta| meta.file_type().is_file()) {
            files.insert(path.to_string(), None);
        }
    }
    let mut files: Vec<Listed> = files
        .into_iter()
        .filter_map(|(path, hash)| {
            let lang = Lang::of(&path)?;
            Some(Listed { indexed: hash.map(|hash| key(&hash, lang)), path, lang })
        })
        .collect();
    files.sort_by(|a, b| a.path.cmp(&b.path));
    let left_out = files.len().saturating_sub(max_files);
    files.truncate(max_files);
    Ok((files, left_out))
}

/// The key the map knows content by: its git hash, and the language it was read as.
fn key(hash: &str, lang: Lang) -> String {
    format!("{hash} {}", lang.name())
}

/// Read files the map may not know, on every core, parsing the content it doesn't (`known`).
fn parse_all(folder: &Path, missing: &[&Listed], reading: &Reading) -> Vec<ReadFile> {
    if missing.is_empty() {
        return Vec::new();
    }
    let Ok(root) = folder.canonicalize() else { return Vec::new() };
    let next = AtomicUsize::new(0);
    let threads = std::thread::available_parallelism().map_or(4, std::num::NonZero::get).min(missing.len());
    std::thread::scope(|scope| {
        let workers: Vec<_> = (0..threads)
            .map(|_| {
                scope.spawn(|| {
                    let mut done = Vec::new();
                    while let Some(file) = missing.get(next.fetch_add(1, Ordering::Relaxed)) {
                        done.push(read_file(folder, &root, file, reading));
                    }
                    done
                })
            })
            .collect();
        workers.into_iter().flat_map(|worker| worker.join().unwrap_or_default()).collect()
    })
}

fn read_file(folder: &Path, root: &Path, file: &Listed, reading: &Reading) -> ReadFile {
    let lang = file.lang;
    let (content, stamp) = read_stamped(folder, root, &file.path);
    let outcome = match content {
        Content::Text(bytes) if is_bundled(&bytes) => Outcome::TooBig(too_big(lang)),
        Content::Text(bytes) => {
            // Known by the content read, not by the index's key: that names other content when
            // the file changed since git listed it, or when git converts it on checkout (line
            // endings, LFS). Such a file is then parsed once, not at every lookup.
            let key = key(&blob_hash(&bytes), lang);
            let source = String::from_utf8_lossy(&bytes);
            if reading.known.contains_key(&key) {
                Outcome::Known(key)
            } else if reading.too_slow.contains(&key) {
                Outcome::TooSlow(key, languages::read_within(lang, &source, Duration::ZERO).0)
            } else {
                match languages::read_within(lang, &source, reading.query_time) {
                    (symbols, true) => Outcome::Parsed(key, symbols),
                    (symbols, false) => Outcome::TooSlow(key, symbols),
                }
            }
        }
        Content::TooBig => Outcome::TooBig(too_big(lang)),
        Content::Unreadable => Outcome::Gone,
    };
    ReadFile { path: file.path.clone(), outcome, stamp }
}

/// What the map knows of a file it leaves out for its size.
fn too_big(lang: Lang) -> FileSymbols {
    FileSymbols { lang, lines: 0, too_big: true, about: None, symbols: Vec::new(), imports: Vec::new() }
}

/// Whether a file is a large bundle with its code squeezed onto a few lines: thousands of
/// definitions nobody looks for by name.
fn is_bundled(bytes: &[u8]) -> bool {
    bytes.len() > MAYBE_BUNDLED_BYTES && bytes.len() / bytes.split(|&byte| byte == b'\n').count() > WRITTEN_LINE_BYTES
}

/// Read file `path` of `folder` (whose real path is `root`), if it is a regular file inside it
/// and no bigger than `MAX_FILE_BYTES`. Never through a symbolic link, the file's own or a
/// folder's on the way: one could point anywhere on the Mac, outside what an agent may see.
pub fn read_inside(folder: &Path, root: &Path, path: &str) -> Content {
    read_stamped(folder, root, path).0
}

/// `read_inside`, with the file's stamp if it is a file and didn't change while it was read.
fn read_stamped(folder: &Path, root: &Path, path: &str) -> (Content, Option<Stamp>) {
    let content = |content: Content| (content, None);
    // Not a link itself, and not waiting on a pipe swapped in since it was listed.
    let Ok(mut opened) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(folder.join(path)) else {
        return content(Content::Unreadable);
    };
    // What was opened is inside the folder, at the depth asked for, only when no folder on
    // the way was a link out of it, even one swapped in while it was opened. Its real path may
    // spell the name otherwise than git does: in another case, or with accents decomposed.
    let inside = crate::real_path::of(&opened).is_some_and(|real| real.strip_prefix(root).is_ok_and(|rest| rest.components().count() == Path::new(path).components().count()));
    if !inside {
        return content(Content::Unreadable);
    }
    let before = match opened.metadata() {
        Ok(meta) if !meta.file_type().is_file() => return content(Content::Unreadable),
        Ok(meta) if meta.len() > MAX_FILE_BYTES => return content(Content::TooBig),
        Ok(meta) => Stamp::of(&meta),
        Err(_) => return content(Content::Unreadable),
    };
    let mut bytes = Vec::new();
    // One byte more than allowed tells a file that grew past the limit since.
    match (&mut opened).take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes) {
        Ok(_) if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_FILE_BYTES => content(Content::TooBig),
        Ok(_) => {
            let unchanged = opened.metadata().is_ok_and(|meta| Stamp::of(&meta) == before);
            (Content::Text(bytes), unchanged.then_some(before))
        }
        Err(_) => content(Content::Unreadable),
    }
}

/// Git's SHA-1 name for a file's content.
fn blob_hash(bytes: &[u8]) -> String {
    let mut hasher = sha1_smol::Sha1::new();
    hasher.update(format!("blob {}\0", bytes.len()).as_bytes());
    hasher.update(bytes);
    hasher.digest().to_string()
}

#[cfg(test)]
mod tests;
