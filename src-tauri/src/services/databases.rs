//! The databases in MySQL and PostgreSQL: listing them, opening one in a database app, and
//! snapshots, which dump a database to a file in Vixen's folder so it can be put back later.

use super::{Instance, ServiceManager, Status, connection_url};
use serde::Serialize;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use tokio::process::Command;

/// The databases a server makes for itself, which aren't the user's.
const SYSTEM_DATABASES: &[&str] = &["mysql", "information_schema", "performance_schema", "sys", "postgres"];

/// Apps that open a database from its address, best first, with the services each knows.
const DATABASE_APPS: &[(&str, &[&str])] = &[("TablePlus", &["mysql", "postgres", "redis", "mongodb"]), ("Sequel Ace", &["mysql"]), ("Postico 2", &["postgres"])];

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct Snapshot {
    /// The file's name in the database's snapshot folder.
    pub id: String,
    pub taken_at: crate::clock::Stamp,
    pub size: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct DatabaseView {
    pub name: String,
    /// Bytes on disk; None when the database is gone and only its snapshots are left.
    pub size: Option<u64>,
    pub snapshots: Vec<Snapshot>,
}

/// Whether Vixen can name `name` in a command and a folder: letters, digits, `_` and `-`, but
/// not `-` first, or the database tools would read it as an option such as `--all-databases`.
pub(super) fn check_name(name: &str) -> Result<(), String> {
    let starts_well = name.chars().next().is_some_and(|c| c.is_ascii_alphanumeric() || c == '_');
    let valid = starts_well && name.len() <= 63 && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-');
    if valid { Ok(()) } else { Err(format!("Name databases with up to 63 letters, numbers, - and _, not starting with -, so not “{name}”.")) }
}

/// `error` as a sentence that ends with a full stop, to say more after it.
pub(super) fn sentence(error: &str) -> String {
    let error = error.trim_end();
    if error.ends_with('.') { error.to_string() } else { format!("{error}.") }
}

/// "name<TAB>bytes" lines, as both servers are asked to print them, without the system's own.
fn parse_list(output: &str) -> Vec<(String, u64)> {
    output
        .lines()
        .filter_map(|line| line.split_once('\t'))
        .map(|(name, size)| (name.trim().to_string(), size.trim().parse().unwrap_or(0)))
        .filter(|(name, _)| !name.is_empty() && !SYSTEM_DATABASES.contains(&name.as_str()))
        .collect()
}

/// The first app in `DATABASE_APPS` that is installed and knows the service.
fn database_app(service: &str, installed: impl Fn(&str) -> bool) -> Option<&'static str> {
    DATABASE_APPS.iter().find(|(app, services)| services.contains(&service) && installed(app)).map(|(app, _)| *app)
}

fn app_installed(app: &str) -> bool {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    [PathBuf::from("/Applications"), home.join("Applications")].iter().any(|dir| dir.join(format!("{app}.app")).exists())
}

/// Snapshots in `dir`, newest first. Files are named by the millisecond they were taken.
fn read_snapshots(dir: &Path) -> Vec<Snapshot> {
    let mut snapshots: Vec<Snapshot> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let id = entry.file_name().to_string_lossy().into_owned();
            let millis: i64 = id.split('.').next()?.parse().ok()?;
            let taken_at = crate::clock::Stamp::from_millis(millis)?;
            Some(Snapshot { id, taken_at, size: entry.metadata().map(|meta| meta.len()).unwrap_or(0) })
        })
        .collect();
    snapshots.sort_by_key(|snapshot| std::cmp::Reverse(snapshot.taken_at));
    snapshots
}

/// The folder in `root` with the snapshots of database `name`. PostgreSQL tells `Shop` from `shop`,
/// but a Mac's disk doesn't: whichever comes second gets a folder that also says which letters
/// are capitals, so neither is ever restored over the other.
fn snapshot_folder(root: &Path, name: &str) -> PathBuf {
    let capitals: u64 = name.bytes().take(64).enumerate().filter(|(_, byte)| byte.is_ascii_uppercase()).map(|(at, _)| 1 << at).sum();
    let apart = format!("{name}{CAPITALS}{capitals:x}");
    let there: Vec<String> = std::fs::read_dir(root).into_iter().flatten().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned()).collect();
    let taken = || there.iter().any(|folder| folder != name && folder.eq_ignore_ascii_case(name));
    if there.contains(&apart) || (!there.iter().any(|folder| folder == name) && taken()) { root.join(apart) } else { root.join(name) }
}

/// The databases with snapshots in `root`, also those that are gone, each with its snapshots.
pub(super) fn snapshotted(root: &Path) -> Vec<(String, Vec<Snapshot>)> {
    let databases = std::fs::read_dir(root).into_iter().flatten().flatten().map(|entry| {
        let folder = entry.file_name().to_string_lossy().into_owned();
        (folder.split(CAPITALS).next().unwrap_or(&folder).to_string(), read_snapshots(&entry.path()))
    });
    databases.filter(|(_, snapshots)| !snapshots.is_empty()).collect()
}

/// Whether loading a PostgreSQL snapshot failed on a role that isn't there any more.
pub(super) fn names_missing_role(error: &str) -> bool {
    error.contains("role \"") && error.contains("does not exist")
}

/// What stands between a database's name and its capitals in the name of a `snapshot_folder`; no database Vixen snapshots has it in its name.
const CAPITALS: char = '+';

impl ServiceManager {
    /// MySQL's `program` of `instance`, signed in to its server as root, which has no password.
    /// The user's own settings, such as the password in `~/.my.cnf`, are for other servers.
    pub(super) fn mysql_command(&self, instance: &Instance, program: &str) -> Command {
        let mut command = Command::new(self.binary_path(instance, program));
        // --no-defaults only counts as the first argument.
        command.args(["--no-defaults", "--skip-password", "-uroot", "-h127.0.0.1", &format!("-P{}", self.service_config(instance).port)]);
        command.env_remove("MYSQL_PWD");
        command
    }

    /// The user's databases on a running MySQL or PostgreSQL, with their snapshots, by name.
    /// Databases that are gone but have snapshots are listed too, so they can be put back.
    pub async fn databases(&self, id: &str) -> Result<Vec<DatabaseView>, String> {
        let instance = self.database_service(id)?;
        let port = self.service_config(&instance).port.to_string();
        let mut command = if instance.kind() == "mysql" {
            let mut command = self.mysql_command(&instance, "mysql");
            command.args(["-N", "-B", "-e"]).arg(
                "SELECT s.schema_name, COALESCE(SUM(t.data_length + t.index_length), 0) FROM information_schema.schemata s \
                     LEFT JOIN information_schema.tables t ON t.table_schema = s.schema_name GROUP BY s.schema_name ORDER BY s.schema_name",
            );
            command
        } else {
            let mut command = Command::new(self.binary_path(&instance, "psql"));
            command.args(["-h", "127.0.0.1", "-p", &port, "-U", "root", "-d", "postgres", "-At", "-F", "\t", "-c"]);
            command.arg("SELECT datname, pg_database_size(datname) FROM pg_database WHERE NOT datistemplate ORDER BY datname");
            command
        };

        let mut listed = parse_list(&self.run_captured(&mut command, None).await?);
        listed.retain(|(name, _)| !self.is_template_in_the_making(&instance, name));
        let root = self.snapshot_root(&instance);
        let mut views: Vec<DatabaseView> =
            listed.into_iter().map(|(name, size)| DatabaseView { snapshots: read_snapshots(&snapshot_folder(&root, &name)), name, size: Some(size) }).collect();
        for (name, snapshots) in snapshotted(&root) {
            if !views.iter().any(|view| view.name == name) {
                views.push(DatabaseView { name, size: None, snapshots });
            }
        }
        views.sort_by(|a, b| a.name.cmp(&b.name));
        Ok(views)
    }

    /// Dump `name` to a new snapshot file.
    pub async fn take_snapshot(&self, id: &str, name: &str) -> Result<Snapshot, String> {
        let instance = self.database_service(id)?;
        check_name(name)?;
        let dir = snapshot_folder(&self.snapshot_root(&instance), name);
        std::fs::create_dir_all(&dir).map_err(|error| format!("Vixen couldn't make the snapshot folder: {error}"))?;
        let stamp = crate::clock::Stamp::now();
        let file = dir.join(format!("{}.{}", stamp.millis(), if instance.kind() == "mysql" { "sql" } else { "dump" }));
        let port = self.service_config(&instance).port.to_string();
        let mut command = if instance.kind() == "mysql" {
            let mut command = self.mysql_command(&instance, "mysqldump");
            command.args(["--single-transaction", "--routines", "--triggers", "--events", "--set-gtid-purged=OFF"]);
            command.arg(format!("--result-file={}", file.display())).arg(name);
            command
        } else {
            let mut command = Command::new(self.binary_path(&instance, "pg_dump"));
            command.args(["-h", "127.0.0.1", "-p", &port, "-U", "root", "--format=custom", "-f"]).arg(&file).args(["--", name]);
            command
        };

        self.log(&instance, format!("$ snapshot {name}"));
        if let Err(error) = self.run_captured(&mut command, None).await {
            let _ = std::fs::remove_file(&file);
            return Err(error);
        }
        if instance.kind() == "mysql"
            && let Err(error) = self.keep_defaults(&instance, name, &file).await
        {
            let _ = std::fs::remove_file(&file);
            return Err(error);
        }
        let size = std::fs::metadata(&file).map(|meta| meta.len()).unwrap_or(0);
        Ok(Snapshot { id: file.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default(), taken_at: stamp, size })
    }

    /// End the MySQL dump `file` of `name` with the database's own character set and collation,
    /// which new tables get: mysqldump writes only those of the tables there are.
    async fn keep_defaults(&self, instance: &Instance, name: &str, file: &Path) -> Result<(), String> {
        use std::io::Write;
        let mut command = self.mysql_command(instance, "mysql");
        command.args(["-N", "-B", "-e", "SELECT @@character_set_database, @@collation_database", name]);
        let said = self.run_captured(&mut command, None).await?;
        let plain = |word: &&str| word.chars().all(|c| c.is_ascii_alphanumeric() || c == '_');
        let words: Vec<&str> = said.split_whitespace().filter(plain).collect();
        let [set, collation] = words.as_slice() else { return Err("Vixen couldn't read the database's character set, so no snapshot was taken.".into()) };
        // Without a name it's about the database the dump is loaded into.
        std::fs::OpenOptions::new()
            .append(true)
            .open(file)
            .and_then(|mut dump| writeln!(dump, "\nALTER DATABASE CHARACTER SET {set} COLLATE {collation};"))
            .map_err(|error| format!("Vixen couldn't finish the snapshot: {error}"))
    }

    /// Give the PostgreSQL database `to` what a dump leaves out of `from`: its owner, who may use
    /// it, and the settings made on it with ALTER DATABASE, such as its search path.
    pub(super) async fn copy_settings(&self, instance: &Instance, from: &str, to: &str) -> Result<(), String> {
        let port = self.service_config(instance).port.to_string();
        let mut command = Command::new(self.binary_path(instance, "psql"));
        command.args(["-h", "127.0.0.1", "-p", &port, "-U", "root", "-d", from, "-v", "ON_ERROR_STOP=1", "-q", "-c"]);
        // Connected to `from`, its settings are the current ones. Their names are the server's own.
        command.arg(format!(
            "DO $$ DECLARE setting text; given record; BEGIN \
             EXECUTE format('ALTER DATABASE %I OWNER TO %I', '{to}', (SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = current_database())); \
             IF (SELECT datacl IS NOT NULL FROM pg_database WHERE datname = current_database()) THEN EXECUTE format('REVOKE ALL ON DATABASE %I FROM PUBLIC', '{to}'); END IF; \
             FOR given IN SELECT CASE grantee WHEN 0 THEN 'PUBLIC' ELSE quote_ident(pg_get_userbyid(grantee)) END AS who, privilege_type AS what, is_grantable AS passes_on \
             FROM pg_database, aclexplode(datacl) WHERE datname = current_database() AND grantee <> datdba \
             LOOP EXECUTE format('GRANT %s ON DATABASE %I TO %s', given.what, '{to}', given.who) || CASE WHEN given.passes_on THEN ' WITH GRANT OPTION' ELSE '' END; END LOOP; \
             FOR setting IN SELECT split_part(unnest(setconfig), '=', 1) FROM pg_db_role_setting \
             JOIN pg_database ON pg_database.oid = setdatabase WHERE datname = current_database() AND setrole = 0 \
             LOOP EXECUTE format('ALTER DATABASE %I SET %s FROM CURRENT', '{to}', setting); END LOOP; END $$"
        ));
        self.run_captured(&mut command, None).await.map(|_| ())
    }

    /// Replace `name` with what it held in `snapshot`. The snapshot is loaded into a database of
    /// its own first, so one that doesn't load leaves `name` as it was.
    pub async fn restore_snapshot(&self, id: &str, name: &str, snapshot: &str) -> Result<(), String> {
        let instance = self.database_service(id)?;
        check_name(name)?;
        let file = self.snapshot_file(&instance, name, snapshot)?;
        self.log(&instance, format!("$ restore {name} from {snapshot}"));

        let scratch = format!("vixen_restore_{}", crate::clock::Stamp::now().millis());
        self.create_database(&instance.id, &scratch).await?;
        // Everything gets back the owner and the grants it had. A role that's gone since can have
        // neither: then what's left without is loaded.
        let mut loaded = self.load_snapshot(&instance, &scratch, &file, &[]).await;
        for without in [&["--no-owner"][..], &["--no-owner", "--no-acl"]] {
            if instance.kind() != "postgres" || !loaded.as_ref().is_err_and(|error| names_missing_role(error)) {
                break;
            }
            self.drop_database(&instance.id, &scratch).await?;
            self.create_database(&instance.id, &scratch).await?;
            loaded = self.load_snapshot(&instance, &scratch, &file, without).await;
        }
        if let Err(error) = loaded {
            let _ = self.drop_database(&instance.id, &scratch).await;
            return Err(format!("{} “{name}” is as it was.", sentence(&error)));
        }

        if instance.kind() == "postgres" {
            // One deleted since the snapshot has no settings to keep.
            let there = self.databases(&instance.id).await?.iter().any(|database| database.name == name && database.size.is_some());
            if there && let Err(error) = self.copy_settings(&instance, name, &scratch).await {
                let _ = self.drop_database(&instance.id, &scratch).await;
                return Err(format!("{} “{name}” is as it was.", sentence(&error)));
            }
            // PostgreSQL renames a database, so the loaded copy simply takes the old one's place.
            if let Err(error) = self.drop_database(&instance.id, name).await {
                let _ = self.drop_database(&instance.id, &scratch).await;
                return Err(error);
            }
            let port = self.service_config(&instance).port.to_string();
            let mut rename = Command::new(self.binary_path(&instance, "psql"));
            rename.args(["-h", "127.0.0.1", "-p", &port, "-U", "root", "-d", "postgres", "-c"]).arg(format!("ALTER DATABASE \"{scratch}\" RENAME TO \"{name}\""));
            return self
                .run_captured(&mut rename, None)
                .await
                .map(|_| ())
                .map_err(|error| format!("{} The snapshot is in the database “{scratch}”; rename it to “{name}” yourself.", sentence(&error)));
        }

        // MySQL can't rename a database: now that the snapshot is known to load, load it again in place.
        let _ = self.drop_database(&instance.id, &scratch).await;
        self.drop_database(&instance.id, name).await?;
        self.create_database(&instance.id, name).await?;
        self.load_snapshot(&instance, name, &file, &[]).await.map_err(|error| format!("{} “{name}” may be only partly restored. Restore the snapshot again.", sentence(&error)))
    }

    /// Load the snapshot `file` into the empty database `name`; PostgreSQL's leaves out what
    /// `without` names.
    pub(super) async fn load_snapshot(&self, instance: &Instance, name: &str, file: &Path, without: &[&str]) -> Result<(), String> {
        let port = self.service_config(instance).port.to_string();
        let mut command = if instance.kind() == "mysql" {
            let mut command = self.mysql_command(instance, "mysql");
            command.arg(name);
            command
        } else {
            // pg_restore carries on past errors and only fails at the end; stop at the first instead.
            let mut command = Command::new(self.binary_path(instance, "pg_restore"));
            command.args(["-h", "127.0.0.1", "-p", &port, "-U", "root", "--exit-on-error"]).args(without).args(["-d", name]).arg(file);
            command
        };
        let input = (instance.kind() == "mysql").then_some(file);
        self.run_captured(&mut command, input).await.map(|_| ())
    }

    pub fn delete_snapshot(&self, id: &str, name: &str, snapshot: &str) -> Result<(), String> {
        let instance = self.database_service(id)?;
        check_name(name)?;
        let file = self.snapshot_file(&instance, name, snapshot)?;
        std::fs::remove_file(&file).map_err(|error| format!("Vixen couldn't delete the snapshot: {error}"))?;
        // A gone database's folder goes with its last snapshot.
        let _ = std::fs::remove_dir(file.parent().unwrap_or(&file));
        self.clean_templates_soon(&instance);
        Ok(())
    }

    /// Open the service, or one database on it, in a database app such as TablePlus.
    pub fn open_in_app(&self, id: &str, name: Option<&str>) -> Result<(), String> {
        let instance = self.instance(id)?;
        let kind = instance.kind();
        let address = connection_url(kind, self.service_config(&instance).port);
        let app = database_app(kind, app_installed).ok_or_else(|| {
            let apps: Vec<&str> = DATABASE_APPS.iter().filter(|(_, services)| services.contains(&kind)).map(|(app, _)| *app).collect();
            format!("Install {} to open {} from Vixen, or connect to {address} in the app you use.", apps.join(" or "), instance.name())
        })?;
        if let Some(name) = name {
            check_name(name)?;
        }
        let url = name.map_or_else(|| address.clone(), |name| format!("{address}/{name}"));
        std::process::Command::new("/usr/bin/open").args(["-a", app, &url]).status().map_err(|error| format!("Vixen couldn't open {app}: {error}"))?;
        Ok(())
    }

    /// The service, if it's a running MySQL or PostgreSQL.
    fn database_service(&self, id: &str) -> Result<Instance, String> {
        let instance = self.instance(id)?;
        if !matches!(instance.kind(), "mysql" | "postgres") {
            return Err(format!("{} has no databases to list or snapshot.", instance.name()));
        }
        if self.status(&instance) != Status::Running {
            return Err(format!("Start {} first.", instance.name()));
        }
        Ok(instance)
    }

    /// The snapshot's file, refusing names that would reach outside its folder.
    pub(super) fn snapshot_file(&self, instance: &Instance, name: &str, snapshot: &str) -> Result<PathBuf, String> {
        let file = snapshot_folder(&self.snapshot_root(instance), name).join(snapshot);
        let plain = !snapshot.is_empty() && snapshot.chars().all(|c| c.is_ascii_alphanumeric() || c == '.') && !snapshot.starts_with('.');
        if plain && file.is_file() { Ok(file) } else { Err("That snapshot isn't there anymore.".into()) }
    }

    /// Run a command and give back what it printed; what it printed as an error becomes the error.
    pub(super) async fn run_captured(&self, command: &mut Command, input: Option<&Path>) -> Result<String, String> {
        let stdin = match input {
            Some(path) => Stdio::from(std::fs::File::open(path).map_err(|error| format!("Vixen couldn't read the snapshot: {error}"))?),
            None => Stdio::null(),
        };
        let output = command.env("PATH", self.path_env()).stdin(stdin).output().await.map_err(|error| format!("Vixen couldn't run the database tool: {error}"))?;
        Self::captured(&output)
    }

    /// What a database tool that ended printed; what it printed as an error becomes the error.
    pub(super) fn captured(output: &std::process::Output) -> Result<String, String> {
        if output.status.success() {
            return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
        }
        let error = String::from_utf8_lossy(&output.stderr);
        // PostgreSQL's tools say what went wrong first, and then which statement or line it was.
        let said = error.lines().rfind(|line| line.contains("ERROR:")).or_else(|| error.lines().rfind(|line| !line.trim().is_empty()));
        let error = said.unwrap_or("it stopped with an error").trim();
        Err(format!("The database tool failed: {error}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mysqls_tools_ignore_the_password_the_user_keeps_for_another_server() {
        let brew = super::super::tests::FakeHomebrew::new("my-cnf");
        let instance = brew.manager.instance("mysql").unwrap();
        for program in ["mysql", "mysqldump"] {
            let command = brew.manager.mysql_command(&instance, program);
            let args: Vec<_> = command.as_std().get_args().collect();
            assert_eq!(args[0], "--no-defaults", "it only counts as the first one");
            assert!(args.contains(&std::ffi::OsStr::new("--skip-password")) && args.contains(&std::ffi::OsStr::new("-uroot")), "{args:?}");
            assert!(command.as_std().get_envs().any(|(name, value)| name == "MYSQL_PWD" && value.is_none()));
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_snapshot_that_doesnt_load_leaves_the_database_as_it_was() {
        let brew = super::super::tests::FakeHomebrew::new("restore");
        brew.listening_postgres();
        let calls = brew.calls_file();
        for tool in ["createdb", "psql"] {
            brew.program("postgresql@18", tool, &format!("echo \"{tool} $*\" >> {calls}"));
        }
        brew.program("postgresql@18", "pg_restore", &format!("echo pg_restore >> {calls}; echo 'pg_restore: error: input file is too short' >&2; exit 1"));
        brew.manager.ensure_running("postgres").await.unwrap();
        let snapshots = brew.dir.join("services/snapshots/postgres/shop");
        std::fs::create_dir_all(&snapshots).unwrap();
        std::fs::write(snapshots.join("1765880000000.dump"), "cut short").unwrap();

        let error = brew.manager.restore_snapshot("postgres", "shop", "1765880000000.dump").await.unwrap_err();

        assert!(error.contains("input file is too short") && error.ends_with("“shop” is as it was."), "{error}");
        let ran = brew.calls();
        assert!(!ran.iter().any(|call| call.ends_with("-- shop")), "shop wasn't dropped: {ran:?}");
        assert!(ran.last().is_some_and(|call| call.starts_with("dropdb") && call.contains("-- vixen_restore_")), "the scratch database went: {ran:?}");

        std::fs::remove_file(brew.dir.join("calls")).unwrap();
        brew.program("postgresql@18", "pg_restore", &format!("echo \"pg_restore $*\" >> {calls}"));
        brew.manager.restore_snapshot("postgres", "shop", "1765880000000.dump").await.unwrap();

        let ran = brew.calls();
        assert!(ran[1].contains("--exit-on-error -d vixen_restore_"), "{ran:?}");
        let (dropped, renamed) = (ran.len() - 2, ran.len() - 1);
        assert!(ran[dropped].starts_with("dropdb") && ran[dropped].ends_with("-- shop"), "{ran:?}");
        assert!(ran[renamed].starts_with("psql") && ran[renamed].ends_with("RENAME TO \"shop\""), "the loaded copy takes its place: {ran:?}");
    }

    #[test]
    fn listing_leaves_out_the_servers_own_databases() {
        let mysql = "information_schema\t0\nmysql\t2637824\nperformance_schema\t0\nshop\t49152\nshop_fix_login\t16384\nsys\t16384\n";
        assert_eq!(parse_list(mysql), [("shop".to_string(), 49152), ("shop_fix_login".to_string(), 16384)]);
        assert_eq!(parse_list("postgres\t7631663\nblog\t8000000\n"), [("blog".to_string(), 8_000_000)]);
    }

    #[test]
    fn a_database_opens_in_the_best_app_installed_that_knows_it() {
        assert_eq!(database_app("mysql", |_| true), Some("TablePlus"));
        assert_eq!(database_app("mysql", |app| app == "Sequel Ace"), Some("Sequel Ace"));
        assert_eq!(database_app("postgres", |app| app == "Sequel Ace"), None);
        assert_eq!(database_app("memcached", |_| true), None);
    }

    #[test]
    fn snapshots_list_newest_first_by_when_they_were_taken() {
        let dir = std::env::temp_dir().join(format!("vixen-snapshots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("1765880000000.sql"), "older").unwrap();
        std::fs::write(dir.join("1765890000000.sql"), "newer!").unwrap();
        std::fs::write(dir.join(".DS_Store"), "").unwrap();

        let snapshots = read_snapshots(&dir);

        assert_eq!(snapshots.iter().map(|snapshot| (snapshot.id.as_str(), snapshot.size)).collect::<Vec<_>>(), [("1765890000000.sql", 6), ("1765880000000.sql", 5)]);
    }

    #[test]
    fn databases_whose_names_differ_only_in_capitals_keep_their_snapshots_apart() {
        let root = std::env::temp_dir().join(format!("vixen-snapshot-capitals-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let take = |name: &str| {
            let folder = snapshot_folder(&root, name);
            std::fs::create_dir_all(&folder).unwrap();
            std::fs::write(folder.join("1765880000000.dump"), name).unwrap();
        };
        assert_eq!(snapshot_folder(&root, "Shop"), root.join("Shop"), "as an older Vixen named it");
        for name in ["Shop", "shop", "sHop"] {
            take(name);
        }
        for name in ["Shop", "shop", "sHop"] {
            assert_eq!(std::fs::read_to_string(snapshot_folder(&root, name).join("1765880000000.dump")).unwrap(), name);
        }
        std::fs::remove_dir_all(root.join("Shop")).unwrap();
        assert_eq!(read_snapshots(&snapshot_folder(&root, "shop")).len(), 1, "it stays where it was");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn names_that_could_escape_a_command_or_folder_are_refused() {
        assert!(check_name("shop_fix-login").is_ok());
        assert!(check_name("_shop").is_ok());
        for bad in ["", "../etc", "shop; DROP", "a`b", "x/y", "-e", "--all-databases", "-", &"a".repeat(64)] {
            assert!(check_name(bad).is_err(), "{bad}");
        }
    }
}
