//! Databases that start as a copy of a snapshot, for a project's new tasks. Loading a snapshot of
//! a few GB takes minutes, so Vixen loads it once into a template and copies that for each task:
//!
//! - PostgreSQL's template is a database nobody can connect to, copied with `CREATE DATABASE …
//!   TEMPLATE`. Its comment says it's Vixen's and what it holds.
//! - MySQL can't copy a database. Its template is a folder with the files of the tables, which each
//!   task's database imports, and SQL for everything else.
//!
//! Measured on an M-series Mac with 5.5 million rows, 1.9 GB on disk: PostgreSQL 18 loads the
//! snapshot in 34 s and copies the template in 0.1 s (4.5 s where files can't be cloned, and over
//! two minutes with its usual `WAL_LOG` strategy). MySQL 26.10 loads the dump in about 100 s, no
//! faster without its binary log or table by table from another database, and imports the files in 4 s.
//!
//! What always holds: the user's databases and the snapshots are only read. Only what carries
//! Vixen's own mark is dropped. A template is copied only once it's whole, and a task's MySQL
//! database carries the mark of an unfinished one until the copy is done. A template is copied by
//! many at once, or made or removed by one.

use super::databases::{Snapshot, check_name, names_missing_role, sentence, snapshotted};
use super::{Instance, ServiceManager, Status};
use crate::agents::environment::{Created, Progress, StartSnapshot};
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, AsyncWriteExt};
use tokio::process::Command;
use tokio::sync::{OwnedRwLockReadGuard, RwLock};

/// What the databases Vixen loads a snapshot into start with; the rest of the name is random.
const TEMPLATE_PREFIX: &str = "vixen_template_";
/// How the comment on a PostgreSQL template starts; the template's key follows.
const MARK: &str = "Vixen template: ";
/// What follows `MARK` while the snapshot is still being loaded.
const UNFINISHED: &str = "unfinished";
/// The table a MySQL database has while Vixen fills it. Its comment is the database's name, so a
/// copy of it that someone restores elsewhere isn't taken for Vixen's.
const UNFINISHED_TABLE: &str = "vixen_unfinished";
/// How the folder of a MySQL template that is being made starts.
const MAKING: &str = ".making-";
/// The file that says a MySQL template didn't import, so a new one takes its place.
const BROKEN: &str = "broken";
/// What stands between a MySQL template's key and the version of the server that made its files.
const VERSION: char = '@';
/// Where the tables end in a MySQL snapshot. Within a row or name, line ends are written as `\n`.
const TABLES_END: &[u8] = b"\n-- Dumping events for database '";
/// What a MySQL snapshot that was taken to its end says near it.
const DUMP_END: &str = "-- Dump completed";
/// How far from the end `DUMP_END` is looked for: only the database's character set follows it.
const DUMP_END_WITHIN: u64 = 4096;
/// How much of a MySQL snapshot is read at a time.
const CHUNK: u64 = 1 << 20;
/// How many connections import a MySQL template's tables at once.
const IMPORTS: usize = 4;
/// How often a copy looks whether the database of its name is free to fill.
const CLAIM_POLL: Duration = Duration::from_millis(50);
/// How often a load that only the server knows the size of is looked at.
const LOOK_EVERY: Duration = Duration::from_secs(1);
/// For MySQL sessions that fill a database: they stay out of the binary log, and tables may come
/// before those they refer to.
const FILLING_SESSION: &str = "--init-command=SET SESSION sql_log_bin=0, foreign_key_checks=0";

/// The snapshots a project can start its tasks with.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
pub struct StartSnapshots {
    /// The service the project's database is on, such as "PostgreSQL".
    pub service: String,
    /// Those of the project's own database first, and the newest first.
    pub snapshots: Vec<StartSnapshotView>,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
pub struct StartSnapshotView {
    pub pick: StartSnapshot,
    pub taken_at: crate::clock::Stamp,
    pub size: u64,
}

type TemplateLock = Arc<RwLock<()>>;

/// What the manager knows of templates.
#[derive(Default)]
pub(super) struct Templates {
    /// The snapshots projects start their tasks with; None until the projects are read.
    wanted: Mutex<Option<Vec<StartSnapshot>>>,
    /// By service and key. Held for reading while a template is copied, and for writing while
    /// it's made or removed.
    locks: Mutex<HashMap<(String, String), TemplateLock>>,
    /// The databases and folders being filled or cleared now, by service and name, each by one:
    /// one that's being filled looks unfinished but isn't left over.
    filling: Mutex<HashSet<(String, String)>>,
}

/// A database or folder being filled or cleared, until this is dropped.
struct Filling {
    manager: Arc<ServiceManager>,
    entry: (String, String),
}

impl Drop for Filling {
    fn drop(&mut self) {
        self.manager.templates.filling.lock().unwrap().remove(&self.entry);
    }
}

/// A snapshot to copy, looked up.
#[derive(Clone)]
struct Source {
    instance: Instance,
    database: String,
    file: PathBuf,
    /// Tells its template from others. Snapshots never change, but for a file the user replaces.
    key: String,
}

/// A template that is whole.
enum Template {
    /// The PostgreSQL database.
    Postgres(String),
    /// The folder of the MySQL template.
    Mysql(PathBuf),
}

/// A database on a PostgreSQL server that carries `MARK`.
struct Marked {
    name: String,
    /// Nobody can connect to it, and it's a template: the last step of making one.
    sealed: bool,
    /// Its key, or `UNFINISHED`.
    key: String,
}

fn random_name() -> String {
    format!("{TEMPLATE_PREFIX}{}", &crate::hub::random_token()[..16])
}

/// Share `tables` over at most `IMPORTS` lists of about the same size in all.
fn shared_out(mut tables: Vec<(String, u64)>) -> Vec<Vec<String>> {
    tables.sort_by_key(|(_, size)| std::cmp::Reverse(*size));
    let mut lists: Vec<(u64, Vec<String>)> = vec![(0, Vec::new()); IMPORTS];
    for (table, size) in tables {
        if let Some((total, list)) = lists.iter_mut().min_by_key(|(total, _)| *total) {
            *total += size;
            list.push(table);
        }
    }
    lists.into_iter().map(|(_, list)| list).filter(|list| !list.is_empty()).collect()
}

fn position(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    let first = *needle.first()?;
    let mut from = 0;
    while let Some(at) = haystack[from..].iter().position(|byte| *byte == first) {
        let start = from + at;
        if haystack[start..].starts_with(needle) {
            return Some(start);
        }
        from = start + 1;
    }
    None
}

/// Whether the MySQL snapshot `file` was written to its end: one cut short still loads, up to there.
fn is_whole(file: &Path) -> std::io::Result<bool> {
    use std::io::{Read, Seek, SeekFrom};
    let mut dump = std::fs::File::open(file)?;
    let length = dump.metadata()?.len();
    dump.seek(SeekFrom::Start(length.saturating_sub(DUMP_END_WITHIN)))?;
    let mut end = Vec::new();
    dump.read_to_end(&mut end)?;
    Ok(String::from_utf8_lossy(&end).contains(DUMP_END))
}

/// Write the tables in the MySQL snapshot `file` to `to`. Gives back what comes after them, its
/// events, routines and views, as SQL that runs on its own. An event would change the template.
async fn feed_tables(file: &Path, mut to: impl AsyncWriteExt + Unpin, progress: &Progress) -> std::io::Result<Vec<u8>> {
    let mut dump = tokio::fs::File::open(file).await?;
    let length = dump.metadata().await?.len().max(1);
    let (mut waiting, mut done, mut said) = (Vec::new(), 0_u64, 0);
    let mut settings: Option<Vec<u8>> = None;
    loop {
        let read = (&mut dump).take(CHUNK).read_to_end(&mut waiting).await?;
        // The dump starts with the settings the rest relies on, up to its first table.
        let settings = settings.get_or_insert_with(|| {
            let starts: [&[u8]; 3] = [b"\n-- Table structure for", b"\n-- Temporary view structure for", TABLES_END];
            let end = starts.iter().filter_map(|start| position(&waiting, start)).min().unwrap_or(0);
            waiting[..end].to_vec()
        });
        if let Some(end) = position(&waiting, TABLES_END) {
            to.write_all(&waiting[..=end]).await?;
            to.shutdown().await?;
            let mut rest = std::mem::take(settings);
            rest.extend_from_slice(&waiting[end..]);
            dump.read_to_end(&mut rest).await?;
            return Ok(rest);
        }
        if read == 0 {
            return Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "its end is missing"));
        }
        // The last bytes may be the start of `TABLES_END`.
        let sure = waiting.len().saturating_sub(TABLES_END.len());
        to.write_all(&waiting[..sure]).await?;
        waiting.drain(..sure);
        done += u64::try_from(read).unwrap_or(0);
        let percent = done * 100 / length;
        if percent > said {
            said = percent;
            progress(&format!("loading it once for all tasks, {percent}%"));
        }
    }
}

/// Copy the files of `tables` in the database folder `from` to `to`, as clones where the disk can.
fn clone_tables(from: &Path, to: &Path, tables: &[String]) -> Result<(), String> {
    let failed = |error: std::io::Error| format!("Vixen couldn't copy the files of the tables: {error}");
    // The server may write a table's name in small letters.
    let there: HashMap<String, PathBuf> =
        std::fs::read_dir(from).map_err(failed)?.flatten().map(|entry| (entry.file_name().to_string_lossy().to_lowercase(), entry.path())).collect();
    for table in tables {
        for kind in ["ibd", "cfg"] {
            let name = format!("{}.{kind}", table.to_lowercase());
            let file = there.get(&name).ok_or_else(|| format!("The server keeps “{table}” somewhere else."))?;
            std::fs::copy(file, to.join(file.file_name().unwrap_or_default())).map_err(failed)?;
        }
    }
    Ok(())
}

/// The files of an imported table, in a template's `tables` folder.
fn table_files(folder: &Path, table: &str) -> [PathBuf; 2] {
    ["ibd", "cfg"].map(|kind| folder.join("tables").join(format!("{}.{kind}", table.to_lowercase())))
}

/// List the `tables` of a MySQL template that are imported, each with the sizes of its files.
fn list_tables(folder: &Path, tables: &[String]) -> std::io::Result<()> {
    let mut list = String::new();
    for table in tables {
        let [data, about] = table_files(folder, table);
        list.push_str(&format!("{table}\t{}\t{}\n", std::fs::metadata(data)?.len(), std::fs::metadata(about)?.len()));
    }
    std::fs::write(folder.join("tables.txt"), list)
}

/// The tables of a MySQL template that are imported, each with its size. None when a file isn't
/// as it was written, as after a power cut: a server may crash on importing one.
fn whole_tables(folder: &Path) -> Option<Vec<(String, u64)>> {
    let list = std::fs::read_to_string(folder.join("tables.txt")).ok()?;
    let read = |line: &str| {
        let mut parts = line.split('\t');
        let (table, sizes) = (parts.next()?, [parts.next()?, parts.next()?]);
        let as_written = table_files(folder, table).iter().zip(sizes).all(|(file, size)| std::fs::metadata(file).is_ok_and(|file| file.len().to_string() == size));
        as_written.then(|| Some((table.to_string(), sizes[0].parse().ok()?)))?
    };
    list.lines().map(read).collect()
}

fn quoted(tables: &[String]) -> String {
    tables.iter().map(|table| format!("`{table}`")).collect::<Vec<_>>().join(", ")
}

/// Run work on files away from the threads everything else waits on.
async fn on_disk<T: Send + 'static>(work: impl FnOnce() -> Result<T, String> + Send + 'static) -> Result<T, String> {
    tokio::task::spawn_blocking(work).await.map_err(|error| error.to_string())?
}

impl ServiceManager {
    /// The snapshots on the service at `port`, for a project whose database there is `own`. None
    /// when Vixen runs no MySQL or PostgreSQL on that port.
    pub fn start_snapshots(&self, port: u16, own: &str) -> Option<StartSnapshots> {
        let instance = self.instance(&self.id_on_port(port)?).ok().filter(|instance| matches!(instance.kind(), "mysql" | "postgres"))?;
        let mut databases = snapshotted(&self.snapshot_root(&instance));
        databases.sort_by(|(a, _), (b, _)| (a != own, a).cmp(&(b != own, b)));
        let view = |database: &str, Snapshot { id, taken_at, size }: Snapshot| StartSnapshotView {
            pick: StartSnapshot { service: instance.id.clone(), database: database.to_string(), snapshot: id },
            taken_at,
            size,
        };
        let snapshots = databases.into_iter().flat_map(|(database, snapshots)| snapshots.into_iter().map(move |snapshot| (database.clone(), snapshot)));
        Some(StartSnapshots { service: instance.name(), snapshots: snapshots.map(|(database, snapshot)| view(&database, snapshot)).collect() })
    }

    /// `create_agent_database`, holding what the snapshot `start` does. An error leaves no
    /// database behind. It carries on by itself when whoever asked is gone, and then drops what it made.
    pub async fn create_filled_agent_database(self: &Arc<Self>, port: u16, name: &str, start: &StartSnapshot, progress: &Progress) -> Result<Created, String> {
        let (manager, name, start, progress) = (self.clone(), name.to_string(), start.clone(), progress.clone());
        let (tell, told) = tokio::sync::oneshot::channel();
        tauri::async_runtime::spawn(async move {
            let made = manager.fill(port, &name, &start, &progress).await;
            if let Err(Ok(Created::Made)) = tell.send(made) {
                let _ = manager.drop_agent_database(port, &name).await;
            }
        });
        told.await.map_err(|_| "Vixen stopped copying the snapshot.".to_string())?
    }

    async fn fill(self: &Arc<Self>, port: u16, name: &str, start: &StartSnapshot, progress: &Progress) -> Result<Created, String> {
        check_name(name)?;
        let id = self.id_on_port(port).ok_or_else(|| format!("No Vixen service listens on port {port}. Run the project's database in Vixen's Services."))?;
        let source = self.source(&id, start)?;
        let service = source.instance.name();
        self.ensure_running(&id).await.map_err(|error| format!("{} Start {service} in Services, then start a new task.", sentence(&error)))?;

        let filled = async {
            let (template, _copying) = self.template(&source, progress).await?;
            progress("copying it");
            match template {
                Template::Postgres(template) => self.copy_postgres(&source, &template, name).await,
                Template::Mysql(folder) => self.copy_mysql(&source, port, &folder, name).await,
            }
        }
        .await;
        // The project may have picked another one meanwhile.
        if !self.is_wanted(&source.instance, &source.key) {
            self.clean_templates_soon(&source.instance);
        }
        filled.map_err(|error| {
            if self.status(&source.instance) != Status::Running {
                return format!("{service} stopped before the copy was done. Start it in Services, then start a new task.");
            }
            if error.contains("unsupported version") {
                return format!(
                    "The snapshot was taken by a newer {service} than the one that runs now. Update {service}, or take a new snapshot and pick it in the project's settings."
                );
            }
            format!("{} Take a new snapshot in Services and pick it in the project's settings.", sentence(&error))
        })
    }

    /// Look up `start` for a database on the service `id`.
    fn source(&self, id: &str, start: &StartSnapshot) -> Result<Source, String> {
        let instance = self.instance(id)?;
        if start.service != instance.id {
            let taken_on = Instance::parse(&start.service).map_or_else(|_| start.service.clone(), |instance| instance.name());
            return Err(format!("The snapshot was taken on {taken_on}, but the project uses {} now. Pick another one in the project's settings.", instance.name()));
        }
        check_name(&start.database)?;
        let gone = |_| format!("The snapshot of “{}” isn't there anymore. Pick another one in the project's settings.", start.database);
        let file = self.snapshot_file(&instance, &start.database, &start.snapshot).map_err(gone)?;
        let size = std::fs::metadata(&file).map_err(|error| gone(error.to_string()))?.len();
        let folder = file.parent().and_then(Path::file_name).unwrap_or_default().to_string_lossy().into_owned();
        Ok(Source { key: format!("{folder}-{}-{size}", start.snapshot), database: start.database.clone(), instance, file })
    }

    /// The template of `source`, made first when there's none, and the lock that keeps it there.
    async fn template(self: &Arc<Self>, source: &Source, progress: &Progress) -> Result<(Template, OwnedRwLockReadGuard<()>), String> {
        let lock = self.template_lock(&source.instance, &source.key);
        if lock.try_read().is_err() {
            progress("waiting until it's loaded");
        }
        let copying = lock.clone().read_owned().await;
        if let Some(template) = self.find_template(source).await? {
            return Ok((template, copying));
        }
        drop(copying);
        if lock.try_write().is_err() {
            progress("waiting until it's loaded");
        }
        let making = lock.write_owned().await;
        // Another task may have made it while this one waited.
        if let Some(template) = self.find_template(source).await? {
            return Ok((template, making.downgrade()));
        }
        progress("loading it once for all tasks");
        let template = if source.instance.kind() == "mysql" { self.make_mysql(source, progress).await? } else { self.make_postgres(source, progress).await? };
        Ok((template, making.downgrade()))
    }

    fn template_lock(&self, instance: &Instance, key: &str) -> TemplateLock {
        self.templates.locks.lock().unwrap().entry((instance.id.clone(), key.to_string())).or_default().clone()
    }

    async fn find_template(&self, source: &Source) -> Result<Option<Template>, String> {
        if source.instance.kind() == "mysql" {
            let folder = self.template_root(&source.instance).join(format!("{}{VERSION}{}", source.key, self.mysql_version(&source.instance).await?));
            return Ok((!folder.join(BROKEN).exists() && whole_tables(&folder).is_some()).then_some(Template::Mysql(folder)));
        }
        let marked = self.marked_databases(&source.instance).await?;
        Ok(marked.into_iter().find(|there| there.sealed && there.key == source.key).map(|there| Template::Postgres(there.name)))
    }

    /// Have `name` on `instance` to fill or clear, until what this gives back is dropped. None
    /// while something else has it. Taken before the database is made, and let go of once it
    /// no longer looks unfinished.
    fn claim(self: &Arc<Self>, instance: &Instance, name: &str) -> Option<Filling> {
        let entry = (instance.id.clone(), name.to_string());
        let free = self.templates.filling.lock().unwrap().insert(entry.clone());
        free.then(|| Filling { manager: self.clone(), entry })
    }

    /// `claim`, once it's free.
    async fn filling(self: &Arc<Self>, instance: &Instance, name: &str) -> Filling {
        loop {
            if let Some(claimed) = self.claim(instance, name) {
                return claimed;
            }
            tokio::time::sleep(CLAIM_POLL).await;
        }
    }

    fn is_filling(&self, instance: &Instance, name: &str) -> bool {
        self.templates.filling.lock().unwrap().contains(&(instance.id.clone(), name.to_string()))
    }

    /// Whether the database `name` is one Vixen loads a snapshot into now, which the user's list leaves out.
    pub(super) fn is_template_in_the_making(&self, instance: &Instance, name: &str) -> bool {
        name.starts_with(TEMPLATE_PREFIX) && self.is_filling(instance, name)
    }

    /// Where the MySQL templates of `instance` are kept, on the disk of its data, so files can be cloned.
    pub(super) fn template_root(&self, instance: &Instance) -> PathBuf {
        self.data_root.join("templates").join(&instance.id)
    }

    // ---- PostgreSQL ---------------------------------------------------------------------

    /// `psql` that runs each of `statements` in `database` in one session, and stops at an error.
    fn psql(&self, instance: &Instance, database: &str, statements: &[&str]) -> Command {
        let port = self.service_config(instance).port.to_string();
        let mut command = Command::new(self.binary_path(instance, "psql"));
        command.args(["-h", "127.0.0.1", "-p", &port, "-U", "root", "-d", database, "-v", "ON_ERROR_STOP=1", "-q", "-At", "-F", "\t"]);
        for statement in statements {
            command.args(["-c", statement]);
        }
        command
    }

    /// The databases that carry Vixen's mark.
    async fn marked_databases(&self, instance: &Instance) -> Result<Vec<Marked>, String> {
        let ask = format!(
            "SELECT datname, datistemplate AND NOT datallowconn, shobj_description(oid, 'pg_database') FROM pg_database \
             WHERE starts_with(datname::text, '{TEMPLATE_PREFIX}') AND starts_with(shobj_description(oid, 'pg_database'), '{MARK}')"
        );
        let said = self.run_captured(&mut self.psql(instance, "postgres", &[&ask]), None).await?;
        let read = |line: &str| {
            let mut parts = line.split('\t');
            let (name, sealed, comment) = (parts.next()?, parts.next()? == "t", parts.next()?);
            Some(Marked { name: name.to_string(), sealed, key: comment.strip_prefix(MARK)?.to_string() })
        };
        Ok(said.lines().filter_map(read).collect())
    }

    /// Load `source` into a new database that becomes a template once it holds everything.
    async fn make_postgres(self: &Arc<Self>, source: &Source, progress: &Progress) -> Result<Template, String> {
        let (instance, name) = (&source.instance, random_name());
        let _filling = self.filling(instance, &name).await;
        self.log(instance, format!("$ load the snapshot of {} for new tasks", source.database));
        let made = async {
            {
                let load = self.load_marked(source, &name);
                tokio::pin!(load);
                loop {
                    tokio::select! {
                        loaded = &mut load => break loaded?,
                        () = tokio::time::sleep(LOOK_EVERY) => {
                            let ask = format!("SELECT pg_size_pretty(pg_database_size(datname)) FROM pg_database WHERE datname = '{name}'");
                            if let Ok(size) = self.run_captured(&mut self.psql(instance, "postgres", &[&ask]), None).await {
                                progress(&format!("loading it once for all tasks, {} so far", size.trim()));
                            }
                        }
                    }
                }
            }
            // Its statistics go along with each copy. Without them it's still whole.
            let _ = self.run_captured(&mut self.psql(instance, &name, &["ANALYZE"]), None).await;
            // In one go, so it never looks whole while an app could still change it.
            let seal = format!("COMMENT ON DATABASE \"{name}\" IS '{MARK}{}'; ALTER DATABASE \"{name}\" WITH ALLOW_CONNECTIONS false IS_TEMPLATE true", source.key);
            // A database app may have connected meanwhile; nothing may be while it's copied.
            let alone = format!("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = '{name}'");
            self.run_captured(&mut self.psql(instance, "postgres", &[&seal, &alone]), None).await
        }
        .await;
        match made {
            Ok(_) => Ok(Template::Postgres(name)),
            Err(error) => {
                let _ = self.drop_template_database(instance, &name).await;
                Err(error)
            }
        }
    }

    /// Load `source` into the new database `name`. A role that's gone since can own nothing and be
    /// granted nothing: then what's left without is loaded.
    async fn load_marked(&self, source: &Source, name: &str) -> Result<(), String> {
        let instance = &source.instance;
        let mut loaded = Ok(());
        for without in [&[][..], &["--no-owner"], &["--no-owner", "--no-acl"]] {
            if !without.is_empty() {
                self.drop_database(&instance.id, name).await?;
            }
            self.create_database(&instance.id, name).await?;
            self.run_captured(&mut self.psql(instance, "postgres", &[&format!("COMMENT ON DATABASE \"{name}\" IS '{MARK}{UNFINISHED}'")]), None).await?;
            loaded = self.load_snapshot(instance, name, &source.file, without).await;
            if !loaded.as_ref().is_err_and(|error| names_missing_role(error)) {
                break;
            }
        }
        loaded
    }

    async fn drop_template_database(&self, instance: &Instance, name: &str) -> Result<(), String> {
        // PostgreSQL doesn't drop a template.
        self.run_captured(&mut self.psql(instance, "postgres", &[&format!("ALTER DATABASE \"{name}\" WITH IS_TEMPLATE false")]), None).await?;
        self.drop_database(&instance.id, name).await
    }

    /// Make the database `name` a copy of `template`, which PostgreSQL does whole or not at all.
    async fn copy_postgres(&self, source: &Source, template: &str, name: &str) -> Result<Created, String> {
        let instance = &source.instance;
        let create = format!("CREATE DATABASE \"{name}\" TEMPLATE \"{template}\" STRATEGY FILE_COPY");
        // From version 18 on it can clone files, where the disk can.
        let clones = "SELECT set_config('file_copy_method', 'clone', false) FROM pg_settings WHERE name = 'file_copy_method'";
        for statements in [&[clones, &create][..], &[&create]] {
            let Err(error) = self.run_captured(&mut self.psql(instance, "postgres", statements), None).await else { break };
            if self.has_database(instance, name).await? {
                return Ok(Created::Taken);
            }
            if statements.len() == 1 {
                return Err(error);
            }
        }
        self.log(instance, format!("$ copy the snapshot of {} to {name}", source.database));
        // The user's own database knows who owns it and what's set on it; a dump doesn't.
        let settled = match self.has_database(instance, &source.database).await {
            Ok(true) => self.copy_settings(instance, &source.database, name).await,
            other => other.map(|_| ()),
        };
        if let Err(error) = settled {
            let _ = self.drop_database(&instance.id, name).await;
            return Err(error);
        }
        Ok(Created::Made)
    }

    async fn has_database(&self, instance: &Instance, name: &str) -> Result<bool, String> {
        Ok(self.databases(&instance.id).await?.iter().any(|database| database.size.is_some() && database.name == name))
    }

    // ---- MySQL --------------------------------------------------------------------------

    /// The version of the server that runs: only that one reads the files it wrote for sure.
    async fn mysql_version(&self, instance: &Instance) -> Result<String, String> {
        let said = self.run_captured(self.mysql_command(instance, "mysql").args(["-N", "-B", "-e", "SELECT VERSION()"]), None).await?;
        Ok(said.trim().chars().map(|c| if c.is_ascii_alphanumeric() || c == '.' { c } else { '_' }).collect())
    }

    /// Run `sql` in `database`, in a session that fills it.
    async fn fill_with(&self, instance: &Instance, database: &str, sql: &str) -> Result<String, String> {
        self.run_captured(self.mysql_command(instance, "mysql").args([FILLING_SESSION, "-N", "-B", "-e", sql, database]), None).await
    }

    /// Run the SQL in `file` in `database`, in a session that fills it.
    async fn fill_from(&self, instance: &Instance, database: &str, file: &Path) -> Result<(), String> {
        self.run_captured(self.mysql_command(instance, "mysql").args([FILLING_SESSION, database]), Some(file)).await.map(|_| ())
    }

    /// Mark the database `name`, which Vixen just made, as one it's still filling.
    async fn mark_unfinished(&self, instance: &Instance, name: &str) -> Result<(), String> {
        self.fill_with(instance, name, &format!("CREATE TABLE {UNFINISHED_TABLE} (id INT) COMMENT = '{name}'")).await.map(|_| ())
    }

    /// Load `source` into a database, keep the files of its tables and SQL for the rest in a
    /// folder, and drop the database again. The folder gets its name once it has everything.
    async fn make_mysql(self: &Arc<Self>, source: &Source, progress: &Progress) -> Result<Template, String> {
        let (instance, name) = (&source.instance, random_name());
        let file = source.file.clone();
        if !on_disk(move || is_whole(&file).map_err(|error| format!("Vixen couldn't read the snapshot: {error}"))).await? {
            return Err(format!("The snapshot of “{}” was cut short.", source.database));
        }
        let root = self.template_root(instance);
        let (making, whole) = (format!("{MAKING}{name}"), root.join(format!("{}{VERSION}{}", source.key, self.mysql_version(instance).await?)));
        let _filling = (self.filling(instance, &name).await, self.filling(instance, &making).await);
        let folder = root.join(making);
        self.log(instance, format!("$ load the snapshot of {} for new tasks", source.database));

        let made = async {
            std::fs::create_dir_all(folder.join("tables")).map_err(|error| format!("Vixen couldn't make a folder for the snapshot: {error}"))?;
            self.run_create_database(&instance.id, &name, "CREATE DATABASE").await?;
            self.mark_unfinished(instance, &name).await?;
            self.load_tables(source, &name, &folder, progress).await?;
            progress("keeping it for the next tasks");
            self.keep_template(instance, &name, &folder).await
        }
        .await;
        let dropped = self.drop_database(&instance.id, &name).await;
        let (from, key) = (folder.clone(), source.key.clone());
        let placed = match made.and(dropped) {
            Ok(()) => {
                on_disk(move || {
                    // One an older server made, or that didn't import.
                    for entry in std::fs::read_dir(&root).into_iter().flatten().flatten() {
                        if entry.file_name().to_string_lossy().rsplit_once(VERSION).is_some_and(|(old, _)| old == key) {
                            let _ = std::fs::remove_dir_all(entry.path());
                        }
                    }
                    std::fs::rename(&from, &whole).map_err(|error| format!("Vixen couldn't keep the loaded snapshot: {error}"))?;
                    Ok(Template::Mysql(whole))
                })
                .await
            }
            Err(error) => Err(error),
        };
        if placed.is_err() {
            let _ = std::fs::remove_dir_all(&folder);
        }
        placed
    }

    /// Load the tables in `source` into the database `name`, and keep what comes after them in `folder`.
    async fn load_tables(&self, source: &Source, name: &str, folder: &Path, progress: &Progress) -> Result<(), String> {
        let mut client = self
            .mysql_command(&source.instance, "mysql")
            .args([FILLING_SESSION, name])
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(|error| format!("Vixen couldn't run the database tool: {error}"))?;
        let input = client.stdin.take().ok_or("Vixen couldn't run the database tool.")?;
        let (rest, output) = tokio::join!(feed_tables(&source.file, input, progress), client.wait_with_output());
        // When the server refuses a statement the feeding breaks off too, and the server says why.
        Self::captured(&output.map_err(|error| format!("Vixen couldn't run the database tool: {error}"))?)?;
        let rest = rest.map_err(|error| format!("Vixen couldn't read the snapshot: {error}"))?;
        std::fs::write(folder.join("rest.sql"), rest).map_err(|error| format!("Vixen couldn't keep the loaded snapshot: {error}"))
    }

    /// Keep what the database `name` holds in `folder`: the files of the tables that can be
    /// imported, the rows of the others, and how all of them are made.
    async fn keep_template(&self, instance: &Instance, name: &str, folder: &Path) -> Result<(), String> {
        // Files of a full-text index, a partition or an encrypted table can't be imported as they
        // are, and other names are written differently on disk.
        let ask = format!(
            "SELECT table_name, engine = 'InnoDB' AND table_name REGEXP '^[A-Za-z0-9_]+$' AND create_options NOT LIKE '%partitioned%' AND create_options NOT LIKE '%encryption%' \
             AND NOT EXISTS (SELECT 1 FROM information_schema.statistics s WHERE s.table_schema = t.table_schema AND s.table_name = t.table_name AND s.index_type = 'FULLTEXT') \
             FROM information_schema.tables t WHERE table_schema = '{name}' AND table_type = 'BASE TABLE' AND table_name <> '{UNFINISHED_TABLE}'"
        );
        let said = self.fill_with(instance, name, &ask).await?;
        let tables: Vec<(&str, bool)> = said.lines().filter_map(|line| line.rsplit_once('\t')).map(|(table, can)| (table, can == "1")).collect();
        let mut imported: Vec<String> = tables.iter().filter(|(_, can)| *can).map(|(table, _)| (*table).to_string()).collect();
        if !imported.is_empty()
            && let Err(error) = self.keep_tables(instance, name, folder, &imported).await
        {
            // Slower, but it works for every table there is.
            self.log(instance, format!("The tables are copied row by row: {error}"));
            imported.clear();
        }

        let marker = [UNFINISHED_TABLE.to_string()];
        if imported.len() < tables.len() {
            let ignored: Vec<String> = imported.iter().chain(&marker).cloned().collect();
            self.dump_to(instance, name, &folder.join("rows.sql"), &["--no-create-info", "--skip-triggers"], &ignored).await?;
        }
        self.dump_to(instance, name, &folder.join("schema.sql"), &["--no-data", "--skip-triggers"], &marker).await?;
        // After the rows, which would set them off.
        self.dump_to(instance, name, &folder.join("triggers.sql"), &["--no-data", "--no-create-info", "--triggers"], &marker).await?;
        list_tables(folder, &imported).map_err(|error| format!("Vixen couldn't keep the loaded snapshot: {error}"))
    }

    async fn dump_to(&self, instance: &Instance, name: &str, file: &Path, options: &[&str], ignored: &[String]) -> Result<(), String> {
        let mut command = self.mysql_command(instance, "mysqldump");
        command.args(["--single-transaction", "--set-gtid-purged=OFF"]).args(options);
        command.args(ignored.iter().map(|table| format!("--ignore-table={name}.{table}")));
        command.arg(format!("--result-file={}", file.display())).arg(name);
        self.run_captured(&mut command, None).await.map(|_| ())
    }

    /// Copy the files of `tables` while the server keeps them still.
    async fn keep_tables(&self, instance: &Instance, name: &str, folder: &Path, tables: &[String]) -> Result<(), String> {
        let broke = |error: std::io::Error| format!("Vixen couldn't talk to the database tool: {error}");
        let mut client = self
            .mysql_command(instance, "mysql")
            .args(["--unbuffered", "-N", "-B", name])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true)
            .spawn()
            .map_err(broke)?;
        let mut input = client.stdin.take().ok_or("Vixen couldn't run the database tool.")?;
        let mut answers = tokio::io::BufReader::new(client.stdout.take().ok_or("Vixen couldn't run the database tool.")?);
        input.write_all(format!("FLUSH TABLES {} FOR EXPORT;\nSELECT 'still';\n", quoted(tables)).as_bytes()).await.map_err(broke)?;
        let mut answer = String::new();
        answers.read_line(&mut answer).await.map_err(broke)?;
        if answer.trim() != "still" {
            drop(input);
            return Self::captured(&client.wait_with_output().await.map_err(broke)?).and(Err("The server didn't let go of the tables.".into()));
        }
        // They stay still for as long as this session lasts.
        let (from, to, tables) = (self.data_dir(instance).join(name), folder.join("tables"), tables.to_vec());
        let copied = on_disk(move || clone_tables(&from, &to, &tables)).await;
        input.write_all(b"UNLOCK TABLES;\n").await.map_err(broke)?;
        drop(input);
        let ended = Self::captured(&client.wait_with_output().await.map_err(broke)?);
        copied.and(ended.map(|_| ()))
    }

    /// Make the database `name` and fill it from the template in `folder`.
    async fn copy_mysql(self: &Arc<Self>, source: &Source, port: u16, folder: &Path, name: &str) -> Result<Created, String> {
        let instance = &source.instance;
        let _filling = self.filling(instance, name).await;
        if self.create_agent_database(port, name).await? == Created::Taken {
            return Ok(Created::Taken);
        }
        self.log(instance, format!("$ copy the snapshot of {} to {name}", source.database));
        if let Err(error) = self.import_template(instance, folder, name).await {
            // When that fails too, as on a server that stopped, its mark has it dropped later.
            let _ = self.drop_database(&instance.id, name).await;
            if self.status(instance) == Status::Running {
                let _ = std::fs::write(folder.join(BROKEN), "");
            }
            return Err(error);
        }
        Ok(Created::Made)
    }

    async fn import_template(self: &Arc<Self>, instance: &Instance, folder: &Path, name: &str) -> Result<(), String> {
        self.mark_unfinished(instance, name).await?;
        self.fill_from(instance, name, &folder.join("schema.sql")).await?;
        let tables = whole_tables(folder).ok_or("The loaded snapshot isn't whole anymore.")?;
        if !tables.is_empty() {
            let discard: String = tables.iter().map(|(table, _)| format!("ALTER TABLE `{table}` DISCARD TABLESPACE;")).collect();
            self.fill_with(instance, name, &discard).await?;
            let (from, to, names) = (folder.join("tables"), self.data_dir(instance).join(name), tables.iter().map(|(table, _)| table.clone()).collect::<Vec<_>>());
            on_disk(move || clone_tables(&from, &to, &names)).await?;
            let mut imports = tokio::task::JoinSet::new();
            for list in shared_out(tables) {
                let (manager, instance, name) = (self.clone(), instance.clone(), name.to_string());
                let import: String = list.iter().map(|table| format!("ALTER TABLE `{table}` IMPORT TABLESPACE;")).collect();
                imports.spawn(async move { manager.fill_with(&instance, &name, &import).await });
            }
            // Each is waited for, also after one failed: none may still import once the database is dropped.
            let mut imported = Ok(());
            while let Some(done) = imports.join_next().await {
                imported = imported.and(done.map_err(|error| error.to_string()).and_then(|done| done).map(|_| ()));
            }
            imported?;
        }
        for rest in ["rows.sql", "triggers.sql", "rest.sql"] {
            let file = folder.join(rest);
            if file.exists() {
                self.fill_from(instance, name, &file).await?;
            }
        }
        self.fill_with(instance, name, &format!("DROP TABLE {UNFINISHED_TABLE}")).await.map(|_| ())
    }

    // ---- Cleaning up --------------------------------------------------------------------

    /// Projects start their tasks with the `wanted` snapshots from now on: the templates of others go.
    pub fn keep_templates(self: &Arc<Self>, wanted: Vec<StartSnapshot>) {
        *self.templates.wanted.lock().unwrap() = Some(wanted);
        for instance in self.instances() {
            self.clean_templates_soon(&instance);
        }
    }

    /// Whether a project starts its tasks with the snapshot `key` is of, and it's still there.
    fn is_wanted(&self, instance: &Instance, key: &str) -> bool {
        let wanted = self.templates.wanted.lock().unwrap().clone();
        wanted.is_none_or(|wanted| wanted.iter().filter_map(|start| self.source(&instance.id, start).ok()).any(|source| source.key == key))
    }

    /// Remove in the background what's no longer needed on `instance`, once the projects are read.
    pub(super) fn clean_templates_soon(&self, instance: &Instance) {
        if !matches!(instance.kind(), "mysql" | "postgres") || self.templates.wanted.lock().unwrap().is_none() {
            return;
        }
        let Some(manager) = self.shared() else { return };
        let instance = instance.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(error) = manager.clean_templates(&instance).await {
                manager.log(&instance, format!("Vixen couldn't clear old copies of snapshots: {error}"));
            }
        });
    }

    /// Remove the templates no project needs, and what a copy that broke off left. What's on
    /// a server that doesn't run waits until it does.
    pub(super) async fn clean_templates(self: &Arc<Self>, instance: &Instance) -> Result<(), String> {
        if instance.kind() == "mysql" {
            self.clean_mysql_folders(instance).await;
        }
        if self.status(instance) != Status::Running {
            return Ok(());
        }
        if instance.kind() == "mysql" {
            for name in self.unfinished_databases(instance).await? {
                let Some(_clearing) = self.claim(instance, &name) else { continue };
                // Its copy may have been done by the time this claimed it: then it's a task's.
                if self.unfinished_databases(instance).await?.contains(&name) {
                    self.drop_database(&instance.id, &name).await?;
                }
            }
            return Ok(());
        }
        for Marked { name, sealed, key } in self.marked_databases(instance).await? {
            if sealed && self.is_wanted(instance, &key) {
                continue;
            }
            // Waits for the copies under way; what's unfinished has no copies.
            let _removing = if sealed { Some(self.template_lock(instance, &key).write_owned().await) } else { None };
            // The user's list leaves it out from here on.
            let Some(_clearing) = self.claim(instance, &name) else { continue };
            // Picked again, finished or removed already, meanwhile.
            let still = self.marked_databases(instance).await?.iter().any(|there| there.name == name && there.sealed == sealed);
            if still && !(sealed && self.is_wanted(instance, &key)) {
                self.drop_template_database(instance, &name).await?;
            }
        }
        Ok(())
    }

    /// The MySQL databases that carry the mark of one Vixen hasn't finished filling.
    async fn unfinished_databases(&self, instance: &Instance) -> Result<Vec<String>, String> {
        let ask = format!("SELECT table_schema FROM information_schema.tables WHERE table_name = '{UNFINISHED_TABLE}' AND table_comment = table_schema");
        let said = self.run_captured(self.mysql_command(instance, "mysql").args(["-N", "-B", "-e", &ask]), None).await?;
        Ok(said.lines().map(str::to_string).collect())
    }

    async fn clean_mysql_folders(&self, instance: &Instance) {
        for entry in std::fs::read_dir(self.template_root(instance)).into_iter().flatten().flatten() {
            let (folder, name) = (entry.path(), entry.file_name().to_string_lossy().into_owned());
            let _removing = match name.rsplit_once(VERSION) {
                Some((key, _)) => {
                    if self.is_wanted(instance, key) {
                        continue;
                    }
                    let removing = self.template_lock(instance, key).write_owned().await;
                    if self.is_wanted(instance, key) {
                        continue;
                    }
                    Some(removing)
                }
                None if name.starts_with(MAKING) && !self.is_filling(instance, &name) => None,
                None => continue,
            };
            let _ = on_disk(move || std::fs::remove_dir_all(folder).map_err(|error| error.to_string())).await;
        }
    }
}

#[cfg(test)]
#[path = "template_tests.rs"]
mod tests;
