//! The code map: Vixen's index of a project's code, so agents find their way with a few small
//! lookups (the `code_*` tools in `hub/code.rs`) instead of reading whole files. Nothing goes
//! into an agent's prompt; it asks when it needs to know.
//!
//! Each project has one map, saved in Vixen's data folder, that holds each file by its git blob
//! hash: the project's own folder and all its worktrees share it, and a file is parsed again
//! only when its content changes. Every lookup first brings the map up to date with the folder
//! the agent works in, uncommitted changes included. Git lists the files and their hashes, and
//! only content the map hasn't seen is parsed, on every core.
//!
//! The map runs in Vixen, outside an agent's sandbox, so it only reads a folder's own regular
//! files: never through a symbolic link, which could point anywhere on the Mac.

pub mod graph;
mod imports;
pub mod languages;
pub mod lookup;

use languages::{FileSymbols, Lang};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{Read as _, Write as _};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// The largest file the map reads: bigger ones are data or generated, not code to find one's way in.
const MAX_FILE_BYTES: u64 = 512 * 1024;
/// The most files one map holds; a project with more is mapped up to there, in path order.
const MAX_FILES: usize = 40_000;
/// Raised whenever what the map takes from a file changes, so maps saved before are read again.
const FORMAT: u32 = 7;
/// A map is saved once this many files are new to it since it was last saved…
const SAVE_AFTER_FILES: usize = 200;
/// …or once this long has passed, so an agent's every edit doesn't write the whole map again.
const SAVE_INTERVAL: Duration = Duration::from_secs(60);
/// A project's map leaves memory once no lookup has used it for this long; it's read from
/// disk again when one does.
const UNLOAD_AFTER: Duration = Duration::from_mins(30);

/// The maps of all projects, by project id.
pub struct CodeMaps {
    /// Where each project's map is saved, as `<project id>.json`.
    folder: PathBuf,
    projects: Mutex<HashMap<String, Slot>>,
    /// The most files one map holds: `MAX_FILES`, less in tests.
    max_files: usize,
    /// How long a map stays in memory unused: `UNLOAD_AFTER`, less in tests.
    unload_after: Duration,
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
}

/// A project's map as it is saved.
#[derive(Serialize, Deserialize)]
struct Saved {
    format: u32,
    files: HashMap<String, FileSymbols>,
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

/// What one file read for the map found.
struct ReadFile {
    path: String,
    key: String,
    /// None if it couldn't be read: it is left out.
    symbols: Option<FileSymbols>,
    /// The content read is the content its key names, so it may be kept under that key.
    matches_key: bool,
}

impl CodeMaps {
    pub fn new(folder: PathBuf) -> Self {
        Self { folder, projects: Mutex::new(HashMap::new()), max_files: MAX_FILES, unload_after: UNLOAD_AFTER }
    }

    /// Project `project_id`'s code as it is now in `folder`, the project's own or one of its worktrees.
    pub async fn snapshot(&self, project_id: &str, folder: &Path) -> Result<Snapshot, String> {
        let slot = self.projects.lock().unwrap().entry(project_id.to_string()).or_default().clone();
        *slot.used_at.lock().unwrap() = Instant::now();
        let mut store = slot.store.lock_owned().await;
        let (saved, folder, max_files) = (self.saved(project_id), folder.to_path_buf(), self.max_files);
        tokio::task::spawn_blocking(move || store.refresh(&saved, &slot.forgotten, &folder, max_files))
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
    fn refresh(&mut self, saved: &Path, forgotten: &AtomicBool, folder: &Path, max_files: usize) -> Result<Snapshot, String> {
        if !self.loaded {
            self.files = load(saved);
            self.loaded = true;
        }
        let (listed, left_out) = list(folder, max_files)?;
        let missing: Vec<&(String, String)> = listed.iter().filter(|(_, key)| !self.files.contains_key(key)).collect();
        let mut fresh = 0;
        // Read this time only: content that changed while it was read, or that is too big.
        let mut only_now: HashMap<String, Arc<FileSymbols>> = HashMap::new();
        let mut gone: HashSet<String> = HashSet::new();
        for read in parse_all(folder, &missing) {
            match read.symbols {
                None => {
                    gone.insert(read.path);
                }
                Some(symbols) if read.matches_key => {
                    fresh += 1;
                    self.unsaved += 1;
                    self.files.insert(read.key, Arc::new(symbols));
                }
                Some(symbols) => {
                    fresh += usize::from(!symbols.too_big);
                    only_now.insert(read.path, Arc::new(symbols));
                }
            }
        }
        let (mut files, mut keys) = (Vec::new(), HashSet::new());
        for (path, key) in listed {
            if gone.contains(&path) {
                continue;
            }
            if let Some(symbols) = only_now.get(&path) {
                files.push(IndexedFile { path, symbols: symbols.clone() });
            } else if let Some(symbols) = self.files.get(&key) {
                files.push(IndexedFile { path, symbols: symbols.clone() });
                keys.insert(key);
            }
        }

        // What a removed worktree used is no longer anyone's; what no folder uses goes.
        self.used.retain(|other, _| other.is_dir());
        self.used.insert(folder.to_path_buf(), keys);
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
        let files = self.files.iter().map(|(key, symbols)| (key.clone(), (**symbols).clone())).collect();
        let Ok(json) = serde_json::to_string(&Saved { format: FORMAT, files }) else { return };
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

/// The files in `folder` the map reads, each with the key its content is known by: git's
/// files, committed or not, without what git ignores. In path order, at most `max_files`; the
/// number left out comes with them.
fn list(folder: &Path, max_files: usize) -> Result<(Vec<(String, String)>, usize), String> {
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
    let mut files: HashMap<String, String> = HashMap::new();
    for entry in git(&["ls-files", "-z", "--stage"])?.split('\0') {
        let Some((meta, path)) = entry.split_once('\t') else { continue };
        let mut meta = meta.split_whitespace();
        let (mode, hash, stage) = (meta.next().unwrap_or_default(), meta.next().unwrap_or_default(), meta.next().unwrap_or_default());
        // Submodules and symbolic links aren't files of this project's own. A file in a merge
        // conflict has a stage per side; what's on disk is read below.
        if (mode == "100644" || mode == "100755") && stage == "0" {
            add(&mut files, path, hash);
        }
    }
    // Changed since the last commit or `git add`, in a conflict, and new: their content isn't in the index.
    let changed = git(&["diff", "--name-only", "-z"])?;
    let untracked = git(&["ls-files", "-z", "--others", "--exclude-standard"])?;
    let (mut to_hash, mut seen) = (Vec::new(), HashSet::new());
    for path in changed.split('\0').chain(untracked.split('\0')).filter(|path| !path.is_empty() && Lang::of(path).is_some()) {
        files.remove(path);
        // Only a regular file: git doesn't follow a link, and nor does the map.
        let regular = std::fs::symlink_metadata(folder.join(path)).is_ok_and(|meta| meta.file_type().is_file());
        if regular && !path.contains('\n') && seen.insert(path) {
            to_hash.push(path);
        }
    }
    for (path, hash) in to_hash.iter().zip(hash_objects(folder, &to_hash)?) {
        add(&mut files, path, &hash);
    }
    let mut files: Vec<(String, String)> = files.into_iter().collect();
    files.sort();
    let left_out = files.len().saturating_sub(max_files);
    files.truncate(max_files);
    Ok((files, left_out))
}

/// Add a file the map reads, by the key its content and language make.
fn add(files: &mut HashMap<String, String>, path: &str, hash: &str) {
    if let Some(lang) = Lang::of(path) {
        files.insert(path.to_string(), format!("{hash} {}", lang.name()));
    }
}

/// Git's hash of each file's content, as `git add` would store it.
fn hash_objects(folder: &Path, paths: &[&str]) -> Result<Vec<String>, String> {
    if paths.is_empty() {
        return Ok(Vec::new());
    }
    let mut child = Command::new("git")
        .args(["hash-object", "--no-filters", "--stdin-paths"])
        .current_dir(folder)
        .env("GIT_TERMINAL_PROMPT", "0")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Couldn't run git: {e}"))?;
    // Git answers each path as it reads it: written all at once while nothing reads the
    // answers, a long list fills the pipe back and both sides wait for good.
    let input = paths.join("\n");
    let writer = child.stdin.take().map(|mut stdin| std::thread::spawn(move || stdin.write_all(input.as_bytes())));
    let output = child.wait_with_output().map_err(|e| format!("Couldn't run git: {e}"))?;
    if let Some(writer) = writer {
        writer.join().map_err(|_| "Vixen's code map couldn't give git the changed files.".to_string())?.map_err(|e| format!("Couldn't run git: {e}"))?;
    }
    if !output.status.success() {
        return Err(format!("Vixen's code map couldn't read the changed files: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).lines().map(str::to_string).collect())
}

/// Read the files the map hasn't seen yet, on every core.
fn parse_all(folder: &Path, missing: &[&(String, String)]) -> Vec<ReadFile> {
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
                    while let Some((path, key)) = missing.get(next.fetch_add(1, Ordering::Relaxed)) {
                        if let Some(lang) = Lang::of(path) {
                            done.push(read_file(folder, &root, path, key, lang));
                        }
                    }
                    done
                })
            })
            .collect();
        workers.into_iter().flat_map(|worker| worker.join().unwrap_or_default()).collect()
    })
}

fn read_file(folder: &Path, root: &Path, path: &str, key: &str, lang: Lang) -> ReadFile {
    let (symbols, matches_key) = match read_inside(folder, root, path) {
        Content::Text(bytes) => {
            // The file may have changed since git hashed it: what was read is only kept under
            // the key if it is what the key names. A file git filters (line endings, LFS) never
            // is, and is read again each time.
            let matches_key = key.split(' ').next() == Some(blob_hash(&bytes).as_str());
            (Some(languages::read(lang, &String::from_utf8_lossy(&bytes))), matches_key)
        }
        Content::TooBig => (Some(FileSymbols { lang, lines: 0, too_big: true, about: None, symbols: Vec::new(), imports: Vec::new() }), false),
        Content::Unreadable => (None, false),
    };
    ReadFile { path: path.to_string(), key: key.to_string(), symbols, matches_key }
}

/// Read file `path` of `folder` (whose real path is `root`), if it is a regular file inside it
/// and no bigger than `MAX_FILE_BYTES`. Never through a symbolic link, the file's own or a
/// folder's on the way: one could point anywhere on the Mac, outside what an agent may see.
pub fn read_inside(folder: &Path, root: &Path, path: &str) -> Content {
    // Not a link itself, and not waiting on a pipe swapped in since it was listed.
    let Ok(mut opened) = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK).open(folder.join(path)) else {
        return Content::Unreadable;
    };
    // What was opened is inside the folder, at the depth asked for, only when no folder on
    // the way was a link out of it, even one swapped in while it was opened. Its real path may
    // spell the name otherwise than git does: in another case, or with accents decomposed.
    let inside = crate::real_path::of(&opened).is_some_and(|real| real.strip_prefix(root).is_ok_and(|rest| rest.components().count() == Path::new(path).components().count()));
    if !inside {
        return Content::Unreadable;
    }
    match opened.metadata() {
        Ok(meta) if !meta.file_type().is_file() => return Content::Unreadable,
        Ok(meta) if meta.len() > MAX_FILE_BYTES => return Content::TooBig,
        Ok(_) => {}
        Err(_) => return Content::Unreadable,
    }
    let mut bytes = Vec::new();
    // One byte more than allowed tells a file that grew past the limit since.
    match (&mut opened).take(MAX_FILE_BYTES + 1).read_to_end(&mut bytes) {
        Ok(_) if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > MAX_FILE_BYTES => Content::TooBig,
        Ok(_) => Content::Text(bytes),
        Err(_) => Content::Unreadable,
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
