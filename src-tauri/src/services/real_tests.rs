//! Services installed with Homebrew and run for real, through Vixen's own code. They install
//! MySQL, PostgreSQL and Memcached if they're missing and take minutes, so they're ignored
//! unless asked for: `npm run test:services`.

use super::{ServiceEvents, ServiceManager, ServiceView, Status};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

struct Quiet;

impl ServiceEvents for Quiet {
    fn changed(&self, _view: &ServiceView) {}
    fn logged(&self, _id: &str, _line: &str) {}
}

/// A manager with its own config and data in a fresh folder. The name stays short because
/// MySQL's socket lives in it and macOS caps socket paths at 104 characters.
fn manager(name: &str) -> (Arc<ServiceManager>, PathBuf) {
    let dir = std::env::temp_dir().join(format!("vx-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let config = crate::config::Config::load(&dir.join("config.json"));
    (ServiceManager::new(Arc::new(Quiet), dir.join("services"), Arc::new(Mutex::new(config))), dir)
}

fn free_port() -> u16 {
    std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
}

/// Install with Homebrew if needed, move to a free port and start, failing with the service's log.
async fn running(manager: &Arc<ServiceManager>, id: &str) {
    let log = |manager: &Arc<ServiceManager>| manager.logs(id).unwrap_or_default().join("\n");
    if let Err(error) = manager.install(id).await {
        panic!("installing {id}: {error}\n{}", log(manager));
    }
    manager.set_port(id, free_port()).unwrap();
    if let Err(error) = manager.ensure_running(id).await {
        panic!("starting {id}: {error}\n{}", log(manager));
    }
}

async fn stopped(manager: &Arc<ServiceManager>, id: &str) {
    manager.stop(id).unwrap();
    let instance = manager.instance(id).unwrap();
    let deadline = Instant::now() + Duration::from_secs(20);
    while manager.status(&instance) != Status::Stopped {
        assert!(Instant::now() < deadline, "{id} didn't stop: {:?}", manager.status(&instance));
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// Run SQL in `database` with the server's own client and give back what it printed.
async fn sql(manager: &ServiceManager, id: &str, database: &str, query: &str) -> String {
    let instance = manager.instance(id).unwrap();
    let port = manager.service_config(&instance).port.to_string();
    let mut command = if instance.kind() == "mysql" {
        let mut command = tokio::process::Command::new(manager.binary_path(&instance, "mysql"));
        command.args(["-uroot", "-h127.0.0.1", &format!("-P{port}"), "-N", "-B", database, "-e", query]);
        command
    } else {
        let mut command = tokio::process::Command::new(manager.binary_path(&instance, "psql"));
        command.args(["-h", "127.0.0.1", "-p", &port, "-U", "root", "-d", database, "-At", "-c", query]);
        command
    };
    manager.run_captured(&mut command, None).await.unwrap_or_else(|error| panic!("{query}: {error}")).trim().to_string()
}

/// Make a table, snapshot it, lose its rows, restore them, then delete the database and find
/// its snapshot still listed.
async fn snapshot_round_trip(id: &str) {
    let (manager, dir) = manager(id);
    running(&manager, id).await;

    manager.create_database(id, "shop").await.unwrap();
    sql(&manager, id, "shop", "CREATE TABLE orders (id INT); INSERT INTO orders VALUES (1), (2);").await;
    let snapshot = manager.take_snapshot(id, "shop").await.unwrap();
    assert!(snapshot.size > 0, "the dump has something in it");

    sql(&manager, id, "shop", "DELETE FROM orders;").await;
    assert_eq!(sql(&manager, id, "shop", "SELECT COUNT(*) FROM orders;").await, "0");
    manager.restore_snapshot(id, "shop", &snapshot.id).await.unwrap();
    assert_eq!(sql(&manager, id, "shop", "SELECT COUNT(*) FROM orders;").await, "2", "the rows are back");

    let databases = manager.databases(id).await.unwrap();
    let shop = databases.iter().find(|database| database.name == "shop").unwrap();
    assert!(shop.size.is_some_and(|size| size > 0) && shop.snapshots.len() == 1, "{shop:?}");
    assert_eq!(databases.len(), 1, "the server's own databases aren't listed: {databases:?}");

    manager.drop_database(id, "shop").await.unwrap();
    let databases = manager.databases(id).await.unwrap();
    assert_eq!(databases.iter().map(|database| (database.name.as_str(), database.size)).collect::<Vec<_>>(), [("shop", None)], "a deleted database keeps its snapshots");

    stopped(&manager, id).await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs MySQL with Homebrew and runs it; npm run test:services"]
async fn real_services_mysql_snapshots_a_database_and_restores_it() {
    snapshot_round_trip("mysql").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs PostgreSQL with Homebrew and runs it; npm run test:services"]
async fn real_services_postgres_snapshots_a_database_and_restores_it() {
    snapshot_round_trip("postgres").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs Memcached with Homebrew and runs it; npm run test:services"]
async fn real_services_memcached_stores_and_returns_a_value() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let (manager, dir) = manager("memcached");
    running(&manager, "memcached").await;
    let instance = manager.instance("memcached").unwrap();
    let port = manager.service_config(&instance).port;

    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    writer.write_all(b"set greeting 0 0 5\r\nhello\r\n").await.unwrap();
    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("STORED"));
    writer.write_all(b"get greeting\r\n").await.unwrap();
    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("VALUE greeting 0 5"));
    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("hello"));

    stopped(&manager, "memcached").await;
    let _ = std::fs::remove_dir_all(dir);
}
