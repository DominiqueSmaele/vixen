//! Services installed with Homebrew and run for real, through Vixen's own code. They install
//! MySQL (two versions), PostgreSQL, Redis, Memcached, Meilisearch, Typesense, MongoDB and S3 storage if
//! they're missing and take minutes, so they're ignored unless asked for: `npm run test:services`.

use super::{Created, ServiceEvents, ServiceManager, ServiceView, Status};
use crate::agents::environment::{Progress, StartSnapshot};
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

/// A key's bytes as the key list gives them, to open its value.
fn key(bytes: &[u8]) -> String {
    use base64::Engine as _;
    base64::engine::general_purpose::STANDARD.encode(bytes)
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

/// The port the service `id` runs on.
fn port(manager: &ServiceManager, id: &str) -> u16 {
    manager.service_config(&manager.instance(id).unwrap()).port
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
    // An agent never gets it, as its database is dropped with it.
    let port = port(&manager, id);
    assert_eq!(manager.create_agent_database(port, "shop").await, Ok(Created::Taken));
    assert_eq!(manager.create_agent_database(port, "shop_task").await, Ok(Created::Made));
    manager.drop_agent_database(port, "shop_task").await.unwrap();
    // What new tables get, and where they're looked for, is the database's own.
    let (set, ask, own) = if id == "mysql" {
        ("ALTER DATABASE shop CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;", "SELECT @@collation_database;", "utf8mb4_unicode_ci")
    } else {
        (
            "ALTER DATABASE shop SET search_path = \"$user\", public, extra; ALTER DATABASE shop SET app.tenant = 'a b';",
            "SELECT current_setting('search_path') || current_setting('app.tenant');",
            "\"$user\", public, extraa b",
        )
    };
    sql(&manager, id, "shop", set).await;
    sql(&manager, id, "shop", "CREATE TABLE orders (id INT); INSERT INTO orders VALUES (1), (2);").await;
    let snapshot = manager.take_snapshot(id, "shop").await.unwrap();
    assert!(snapshot.size > 0, "the dump has something in it");

    sql(&manager, id, "shop", "DELETE FROM orders;").await;
    assert_eq!(sql(&manager, id, "shop", "SELECT COUNT(*) FROM orders;").await, "0");
    manager.restore_snapshot(id, "shop", &snapshot.id).await.unwrap();
    assert_eq!(sql(&manager, id, "shop", "SELECT COUNT(*) FROM orders;").await, "2", "the rows are back");
    assert_eq!(sql(&manager, id, "shop", ask).await, own, "with the database's own settings");

    // A snapshot that doesn't load leaves the database as it was.
    let broken = format!("1000000000000.{}", snapshot.id.rsplit('.').next().unwrap());
    let folder = manager.snapshot_root(&manager.instance(id).unwrap()).join("shop");
    std::fs::write(folder.join(&broken), "this is no snapshot").unwrap();
    let error = manager.restore_snapshot(id, "shop", &broken).await.unwrap_err();
    assert!(error.ends_with("“shop” is as it was."), "{error}");
    assert_eq!(sql(&manager, id, "shop", "SELECT COUNT(*) FROM orders;").await, "2", "the rows are still there");
    manager.delete_snapshot(id, "shop", &broken).unwrap();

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

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs PostgreSQL with Homebrew and runs it; npm run test:services"]
async fn real_services_postgres_restores_a_snapshot_while_an_app_is_connected_and_its_ids_carry_on() {
    let (manager, dir) = manager("pg-restore");
    running(&manager, "postgres").await;
    manager.create_database("postgres", "shop").await.unwrap();
    sql(
        &manager,
        "postgres",
        "shop",
        "CREATE TABLE orders (id SERIAL PRIMARY KEY, total INT); CREATE INDEX by_total ON orders (total); \
         CREATE VIEW big AS SELECT * FROM orders WHERE total > 10; INSERT INTO orders (total) VALUES (5), (50);",
    )
    .await;
    let snapshot = manager.take_snapshot("postgres", "shop").await.unwrap();
    sql(&manager, "postgres", "shop", "INSERT INTO orders (total) VALUES (7); CREATE TABLE later (id INT);").await;

    // An app that keeps a connection open, as a dev server does, mustn't stop the restore.
    let mut app = tokio::process::Command::new(manager.binary_path(&manager.instance("postgres").unwrap(), "psql"))
        .args(["-h", "127.0.0.1", "-p", &port(&manager, "postgres").to_string(), "-U", "root", "-d", "shop"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while sql(&manager, "postgres", "postgres", "SELECT COUNT(*) FROM pg_stat_activity WHERE datname = 'shop';").await == "0" {
        assert!(Instant::now() < deadline, "the app never connected");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    manager.restore_snapshot("postgres", "shop", &snapshot.id).await.unwrap();
    assert_eq!(sql(&manager, "postgres", "shop", "SELECT string_agg(total::text, ',' ORDER BY id) FROM orders;").await, "5,50", "the rows are as they were");
    assert_eq!(sql(&manager, "postgres", "shop", "SELECT COUNT(*) FROM big;").await, "1", "the view came back");
    assert_eq!(sql(&manager, "postgres", "shop", "SELECT to_regclass('later') IS NULL;").await, "t", "what came after the snapshot is gone");
    assert_eq!(sql(&manager, "postgres", "shop", "SELECT COUNT(*) FROM pg_indexes WHERE indexname = 'by_total';").await, "1", "the index came back");
    assert_eq!(
        sql(&manager, "postgres", "shop", "INSERT INTO orders (total) VALUES (9) RETURNING id;").await.lines().next(),
        Some("3"),
        "new rows get the next id, not one already taken"
    );

    let _ = app.kill().await;
    stopped(&manager, "postgres").await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs PostgreSQL with Homebrew and runs it; npm run test:services"]
async fn real_services_postgres_restores_a_snapshot_to_the_role_the_app_signs_in_as() {
    let (manager, dir) = manager("pg-owner");
    running(&manager, "postgres").await;
    sql(&manager, "postgres", "postgres", "CREATE ROLE shop LOGIN").await;
    sql(&manager, "postgres", "postgres", "CREATE ROLE reports LOGIN").await;
    sql(&manager, "postgres", "postgres", "CREATE DATABASE shop OWNER shop").await;
    sql(&manager, "postgres", "postgres", "REVOKE ALL ON DATABASE shop FROM PUBLIC").await;
    sql(&manager, "postgres", "postgres", "GRANT CONNECT ON DATABASE shop TO reports").await;
    sql(&manager, "postgres", "shop", "SET ROLE shop; CREATE TABLE orders (id INT); INSERT INTO orders VALUES (1); GRANT SELECT ON orders TO reports;").await;
    let snapshot = manager.take_snapshot("postgres", "shop").await.unwrap();

    manager.restore_snapshot("postgres", "shop", &snapshot.id).await.unwrap();
    let owns = "SELECT tableowner || ' ' || (SELECT pg_get_userbyid(datdba) FROM pg_database WHERE datname = 'shop') FROM pg_tables WHERE tablename = 'orders'";
    assert_eq!(sql(&manager, "postgres", "shop", owns).await, "shop shop");
    let may = "SELECT has_table_privilege('reports', 'orders', 'SELECT')::text || has_database_privilege('reports', 'shop', 'CONNECT')::text || \
               has_database_privilege('reports', 'shop', 'TEMP')::text";
    assert_eq!(sql(&manager, "postgres", "shop", may).await, "truetruefalse", "who may use it is as it was");
    sql(&manager, "postgres", "shop", "SET ROLE shop; INSERT INTO orders VALUES (2); CREATE TABLE later (id INT);").await;

    // A role that's gone since doesn't keep the snapshot from loading.
    sql(&manager, "postgres", "shop", "DROP OWNED BY reports").await;
    sql(&manager, "postgres", "shop", "DROP ROLE reports").await;
    manager.restore_snapshot("postgres", "shop", &snapshot.id).await.unwrap();
    assert_eq!(sql(&manager, "postgres", "shop", "SELECT string_agg(id::text, ',') FROM orders").await, "1");

    stopped(&manager, "postgres").await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs PostgreSQL with Homebrew and runs it; npm run test:services"]
async fn real_services_postgres_stops_at_once_and_cleanly_while_an_app_is_connected() {
    let (manager, dir) = manager("pg-stop");
    running(&manager, "postgres").await;
    let mut app = tokio::process::Command::new(manager.binary_path(&manager.instance("postgres").unwrap(), "psql"))
        .args(["-h", "127.0.0.1", "-p", &port(&manager, "postgres").to_string(), "-U", "root", "-d", "postgres"])
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while sql(&manager, "postgres", "postgres", "SELECT COUNT(*) FROM pg_stat_activity WHERE application_name = 'psql';").await != "2" {
        assert!(Instant::now() < deadline, "the app never connected");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }

    let asked = Instant::now();
    stopped(&manager, "postgres").await;
    assert!(asked.elapsed() < Duration::from_secs(10), "it didn't wait for the app: {:?}", asked.elapsed());
    let log = manager.logs("postgres").unwrap().join("\n");
    assert!(!log.contains("forcing it"), "{log}");
    let _ = app.kill().await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs two versions of MySQL with Homebrew and runs them; npm run test:services"]
async fn real_services_two_mysql_versions_run_side_by_side_each_with_its_own_data() {
    let (manager, dir) = manager("mysql-two");
    manager.add_version("mysql@8.4").unwrap();
    running(&manager, "mysql").await;
    running(&manager, "mysql@8.4").await;
    assert_ne!(port(&manager, "mysql"), port(&manager, "mysql@8.4"));

    let latest = sql(&manager, "mysql", "mysql", "SELECT VERSION();").await;
    let older = sql(&manager, "mysql@8.4", "mysql", "SELECT VERSION();").await;
    assert!(older.starts_with("8.4."), "{older}");
    assert_ne!(latest, older, "two different servers answer");

    for id in ["mysql", "mysql@8.4"] {
        manager.create_database(id, "shop").await.unwrap();
    }
    sql(&manager, "mysql", "shop", "CREATE TABLE orders (id INT); INSERT INTO orders VALUES (1);").await;
    sql(&manager, "mysql@8.4", "shop", "CREATE TABLE customers (id INT);").await;
    assert_eq!(sql(&manager, "mysql", "shop", "SHOW TABLES;").await, "orders");
    assert_eq!(sql(&manager, "mysql@8.4", "shop", "SHOW TABLES;").await, "customers", "each keeps its own data");
    assert_ne!(manager.data_dir_of("mysql").unwrap(), manager.data_dir_of("mysql@8.4").unwrap());

    // Snapshots are kept per server, and stopping one leaves the other running.
    let snapshot = manager.take_snapshot("mysql@8.4", "shop").await.unwrap();
    assert!(manager.databases("mysql").await.unwrap().iter().all(|database| database.snapshots.is_empty()), "the other version has no snapshots");
    stopped(&manager, "mysql").await;
    assert_eq!(manager.status(&manager.instance("mysql@8.4").unwrap()), Status::Running);
    manager.restore_snapshot("mysql@8.4", "shop", &snapshot.id).await.unwrap();
    assert_eq!(sql(&manager, "mysql@8.4", "shop", "SHOW TABLES;").await, "customers");

    stopped(&manager, "mysql@8.4").await;
    manager.remove_version("mysql@8.4", true).unwrap();
    assert!(!manager.data_dir_of("mysql").unwrap().parent().unwrap().join("mysql@8.4").exists(), "its data went with it");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs Redis with Homebrew and runs it; npm run test:services"]
async fn real_services_redis_answers_and_keeps_a_value() {
    use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

    let (manager, dir) = manager("redis");
    running(&manager, "redis").await;
    let stream = tokio::net::TcpStream::connect(("127.0.0.1", port(&manager, "redis"))).await.unwrap();
    let (reader, mut writer) = stream.into_split();
    let mut lines = BufReader::new(reader).lines();
    writer.write_all(b"PING\r\n").await.unwrap();
    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("+PONG"));
    writer.write_all(b"SET greeting hello\r\nGET greeting\r\n").await.unwrap();
    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("+OK"));
    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("$5"));
    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("hello"));
    // Redis keeps its data in the service's own folder, not wherever it was started from.
    writer.write_all(b"CONFIG GET dir\r\n").await.unwrap();
    let mut answer = Vec::new();
    for _ in 0..5 {
        answer.push(lines.next_line().await.unwrap().unwrap_or_default());
    }
    assert!(answer.iter().any(|line| line.ends_with("/services/redis")), "{answer:?}");

    // Browsing it: an agent's own database, its keys, and each kind of value.
    writer.write_all(b"SELECT 3\r\nRPUSH jobs first second\r\nHSET user:1 name Ada\r\nSETEX session 600 abc\r\n").await.unwrap();
    for expected in ["+OK", ":2", ":1", "+OK"] {
        assert_eq!(lines.next_line().await.unwrap().as_deref(), Some(expected));
    }
    let databases = manager.redis_databases("redis").await.unwrap();
    assert_eq!(databases.len(), 16, "databases 0 to 15");
    assert_eq!((databases[0].keys, databases[3].keys, databases[4].keys), (1, 3, 0), "{databases:?}");
    let keys = manager.redis_keys("redis", 3, String::new()).await.unwrap();
    let listed: Vec<(&str, &str)> = keys.keys.iter().map(|key| (key.name.as_str(), key.kind.as_str())).collect();
    assert_eq!(listed, [("jobs", "list"), ("session", "string"), ("user:1", "hash")]);
    assert!(keys.keys[1].ttl > 0 && keys.keys[0].ttl == -1, "{keys:?}");
    assert_eq!(manager.redis_keys("redis", 3, "user:*".into()).await.unwrap().keys.len(), 1, "a pattern narrows the list");
    let jobs = manager.redis_value("redis", 3, key(b"jobs")).await.unwrap();
    assert_eq!((jobs.length, jobs.rows.clone(), jobs.cut), (2, vec![vec!["0".to_string(), "first".into()], vec!["1".into(), "second".into()]], false));
    let user = manager.redis_value("redis", 3, key(b"user:1")).await.unwrap();
    assert_eq!(user.rows, [["name", "Ada"]]);
    assert_eq!(manager.redis_value("redis", 0, key(b"greeting")).await.unwrap().text.as_deref(), Some("hello"));
    // Long values: only their start is read and shown.
    let long = "x".repeat(100_000);
    writer.write_all(&super::browse::resp_command(&["SET", "big", &long])).await.unwrap();
    writer.write_all(&super::browse::resp_command(&["RPUSH", "bigs", &long, "small"])).await.unwrap();
    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("+OK"));
    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some(":2"));
    let big = manager.redis_value("redis", 3, key(b"big")).await.unwrap();
    assert_eq!((big.length, big.text.as_ref().map(String::len), big.cut), (100_000, Some(64 * 1024), true));
    let bigs = manager.redis_value("redis", 3, key(b"bigs")).await.unwrap();
    assert!(bigs.cut && bigs.rows[0][1].len() < 5000 && bigs.rows[0][1].ends_with('…') && bigs.rows[1][1] == "small", "{:?}", bigs.rows[1]);
    assert!(manager.redis_value("redis", 3, key(b"nothing")).await.unwrap_err().contains("gone"));
    // A big hash or set shows its first items, however its scan comes back in batches.
    let mut fill = vec!["HSET".to_string(), "wide".into()];
    fill.extend((0..1000).flat_map(|index| [format!("field{index}"), "x".into()]));
    writer.write_all(&super::browse::resp_command(&fill)).await.unwrap();
    let mut fill = vec!["SADD".to_string(), "many".into()];
    fill.extend((0..1000).map(|index| format!("member{index}")));
    writer.write_all(&super::browse::resp_command(&fill)).await.unwrap();
    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some(":1000"));
    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some(":1000"));
    for name in [b"wide".as_slice(), b"many"] {
        let value = manager.redis_value("redis", 3, key(name)).await.unwrap();
        assert_eq!((value.length, value.rows.len(), value.cut), (1000, 200, true));
    }

    // A key whose name isn't UTF-8 is listed with its bytes, and opens by them.
    writer.write_all(&super::browse::resp_command(&[b"SET".as_slice(), b"key\xe9", b"latin"])).await.unwrap();
    assert_eq!(lines.next_line().await.unwrap().as_deref(), Some("+OK"));
    let keys = manager.redis_keys("redis", 3, "key*".into()).await.unwrap();
    assert_eq!((keys.keys[0].name.as_str(), keys.keys[0].key.as_str()), ("key\u{fffd}", key(b"key\xe9").as_str()));
    assert_eq!(manager.redis_value("redis", 3, keys.keys[0].key.clone()).await.unwrap().text.as_deref(), Some("latin"));

    stopped(&manager, "redis").await;
    let error = manager.redis_databases("redis").await.unwrap_err();
    assert!(error.contains("Start"), "a stopped Redis says to start it: {error}");
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs Typesense with Homebrew and runs it; npm run test:services"]
async fn real_services_typesense_indexes_a_document_and_finds_it_with_vixens_key() {
    let (manager, dir) = manager("typesense");
    running(&manager, "typesense").await;
    let base = format!("http://127.0.0.1:{}", port(&manager, "typesense"));
    let client = reqwest::Client::new();
    let key = manager.key(&manager.instance("typesense").unwrap()).unwrap();
    let api = |request: reqwest::RequestBuilder| request.header("X-TYPESENSE-API-KEY", &key);

    // Typesense listens before it's ready to take writes.
    let deadline = Instant::now() + Duration::from_secs(30);
    loop {
        let health = client.get(format!("{base}/health")).send().await.ok();
        if let Some(health) = health
            && health.json::<serde_json::Value>().await.is_ok_and(|body| body["ok"] == true)
        {
            break;
        }
        assert!(Instant::now() < deadline, "Typesense never said it was healthy");
        tokio::time::sleep(Duration::from_millis(250)).await;
    }

    let schema = serde_json::json!({ "name": "fruit", "fields": [{ "name": "name", "type": "string" }] });
    let created = api(client.post(format!("{base}/collections"))).json(&schema).send().await.unwrap();
    assert!(created.status().is_success(), "{}", created.text().await.unwrap());
    let added = api(client.post(format!("{base}/collections/fruit/documents"))).json(&serde_json::json!({ "name": "plum" })).send().await.unwrap();
    assert!(added.status().is_success(), "{}", added.text().await.unwrap());
    let found: serde_json::Value = api(client.get(format!("{base}/collections/fruit/documents/search?q=plu&query_by=name"))).send().await.unwrap().json().await.unwrap();
    assert_eq!(found["found"], 1, "{found}");
    assert_eq!(found["hits"][0]["document"]["name"], "plum");

    // "vixen" was every Mac's key once.
    for wrong in ["wrong", "vixen"] {
        let refused = client.get(format!("{base}/collections")).header("X-TYPESENSE-API-KEY", wrong).send().await.unwrap();
        assert_eq!(refused.status(), reqwest::StatusCode::UNAUTHORIZED, "only its own key works, not {wrong}");
    }

    stopped(&manager, "typesense").await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs Meilisearch with Homebrew and runs it; npm run test:services"]
async fn real_services_meilisearch_answers_only_with_its_key_and_keeps_what_it_held_before_it_had_one() {
    let (manager, dir) = manager("meili");
    let instance = manager.instance("meilisearch").unwrap();
    if let Err(error) = manager.install("meilisearch").await {
        panic!("installing: {error}");
    }
    let data = manager.data_dir(&instance);
    std::fs::create_dir_all(&data).unwrap();
    let client = reqwest::Client::new();

    // An index made without a key, as Vixen ran Meilisearch before.
    let old_port = free_port();
    let mut keyless = tokio::process::Command::new(manager.binary_path(&instance, "meilisearch"))
        .args(ServiceManager::start_args("meilisearch", &data, old_port))
        .current_dir(&data)
        .env_remove("MEILI_MASTER_KEY")
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    let base = format!("http://127.0.0.1:{old_port}");
    let deadline = Instant::now() + Duration::from_secs(30);
    while client.get(format!("{base}/health")).send().await.is_err() {
        assert!(Instant::now() < deadline, "Meilisearch never answered");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    client.post(format!("{base}/indexes")).json(&serde_json::json!({ "uid": "fruit" })).send().await.unwrap().error_for_status().unwrap();
    while !client.get(format!("{base}/indexes/fruit")).send().await.unwrap().status().is_success() {
        assert!(Instant::now() < deadline, "the index was never made");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    keyless.kill().await.unwrap();

    running(&manager, "meilisearch").await;
    let base = format!("http://127.0.0.1:{}", port(&manager, "meilisearch"));
    let refused = client.get(format!("{base}/indexes")).send().await.unwrap();
    assert_eq!(refused.status(), reqwest::StatusCode::UNAUTHORIZED, "no key, no answer");
    let key = manager.key(&instance).unwrap();
    let kept = client.get(format!("{base}/indexes/fruit")).bearer_auth(key).send().await.unwrap();
    assert!(kept.status().is_success(), "{}", kept.text().await.unwrap());

    stopped(&manager, "meilisearch").await;
    let _ = std::fs::remove_dir_all(dir);
}

/// A BSON value, for the few documents the MongoDB test sends.
enum Bson<'a> {
    Number(i32),
    Text(&'a str),
    Document(Vec<(&'a str, Bson<'a>)>),
    Array(Vec<Bson<'a>>),
}

fn bson(fields: &[(&str, Bson)]) -> Vec<u8> {
    let mut body = Vec::new();
    for (name, value) in fields {
        let (kind, bytes) = match value {
            Bson::Number(number) => (0x10, number.to_le_bytes().to_vec()),
            Bson::Text(text) => {
                let mut bytes = i32::try_from(text.len() + 1).unwrap().to_le_bytes().to_vec();
                bytes.extend_from_slice(text.as_bytes());
                bytes.push(0);
                (0x02, bytes)
            }
            Bson::Document(fields) => (0x03, bson(fields)),
            Bson::Array(items) => {
                let keys: Vec<String> = (0..items.len()).map(|index| index.to_string()).collect();
                let items: Vec<(&str, Bson)> = keys.iter().map(String::as_str).zip(items.iter().map(Bson::shallow)).collect();
                (0x04, bson(&items))
            }
        };
        body.push(kind);
        body.extend_from_slice(name.as_bytes());
        body.push(0);
        body.extend_from_slice(&bytes);
    }
    let mut document = i32::try_from(body.len() + 5).unwrap().to_le_bytes().to_vec();
    document.extend_from_slice(&body);
    document.push(0);
    document
}

impl Bson<'_> {
    /// The same value, borrowed again, to nest in an array.
    fn shallow(&self) -> Bson<'_> {
        match self {
            Bson::Number(number) => Bson::Number(*number),
            Bson::Text(text) => Bson::Text(text),
            Bson::Document(fields) => Bson::Document(fields.iter().map(|(name, value)| (*name, value.shallow())).collect()),
            Bson::Array(items) => Bson::Array(items.iter().map(Bson::shallow).collect()),
        }
    }
}

/// Send one command to MongoDB as an `OP_MSG` and give back the raw reply.
async fn mongo_command(stream: &mut tokio::net::TcpStream, command: &[(&str, Bson<'_>)]) -> Vec<u8> {
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    const OP_MSG: i32 = 2013;
    let document = bson(command);
    let length = i32::try_from(16 + 4 + 1 + document.len()).unwrap();
    let mut message = Vec::new();
    for field in [length, 1, 0, OP_MSG] {
        message.extend_from_slice(&field.to_le_bytes());
    }
    message.extend_from_slice(&0u32.to_le_bytes());
    message.push(0);
    message.extend_from_slice(&document);
    stream.write_all(&message).await.unwrap();

    let mut length = [0; 4];
    stream.read_exact(&mut length).await.unwrap();
    let mut reply = vec![0; usize::try_from(i32::from_le_bytes(length)).unwrap() - 4];
    stream.read_exact(&mut reply).await.unwrap();
    reply
}

/// Whether a reply holds `ok: 1.0`.
fn mongo_ok(reply: &[u8]) -> bool {
    let mut ok = b"\x01ok\x00".to_vec();
    ok.extend_from_slice(&1.0f64.to_le_bytes());
    reply.windows(ok.len()).any(|window| window == ok.as_slice())
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs MongoDB with Homebrew and runs it; npm run test:services"]
async fn real_services_mongodb_stores_a_document_and_finds_it() {
    let (manager, dir) = manager("mongodb");
    running(&manager, "mongodb").await;
    let mut stream = tokio::net::TcpStream::connect(("127.0.0.1", port(&manager, "mongodb"))).await.unwrap();

    let hello = mongo_command(&mut stream, &[("hello", Bson::Number(1)), ("$db", Bson::Text("admin"))]).await;
    assert!(mongo_ok(&hello), "MongoDB says hello: {}", String::from_utf8_lossy(&hello));
    let document = Bson::Document(vec![("word", Bson::Text("plum-42"))]);
    let inserted = mongo_command(&mut stream, &[("insert", Bson::Text("greetings")), ("documents", Bson::Array(vec![document])), ("$db", Bson::Text("shop"))]).await;
    assert!(mongo_ok(&inserted), "{}", String::from_utf8_lossy(&inserted));
    let found =
        mongo_command(&mut stream, &[("find", Bson::Text("greetings")), ("filter", Bson::Document(vec![("word", Bson::Text("plum-42"))])), ("$db", Bson::Text("shop"))]).await;
    assert!(mongo_ok(&found) && found.windows(7).any(|window| window == b"plum-42"), "it found the document: {}", String::from_utf8_lossy(&found));
    assert!(manager.data_dir_of("mongodb").unwrap().read_dir().unwrap().next().is_some(), "MongoDB keeps its data in the service's folder");

    // Stored out of order: plum-0 comes last.
    for word in ["plum-1", "plum-2", "plum-3"] {
        let document = Bson::Document(vec![("_id", Bson::Text(word))]);
        let inserted = mongo_command(&mut stream, &[("insert", Bson::Text("ordered")), ("documents", Bson::Array(vec![document])), ("$db", Bson::Text("shop"))]).await;
        assert!(mongo_ok(&inserted));
    }
    mongo_command(
        &mut stream,
        &[
            ("delete", Bson::Text("ordered")),
            ("deletes", Bson::Array(vec![Bson::Document(vec![("q", Bson::Document(vec![("_id", Bson::Text("plum-1"))])), ("limit", Bson::Number(1))])])),
            ("$db", Bson::Text("shop")),
        ],
    )
    .await;
    let document = Bson::Document(vec![("_id", Bson::Text("plum-0"))]);
    mongo_command(&mut stream, &[("insert", Bson::Text("ordered")), ("documents", Bson::Array(vec![document])), ("$db", Bson::Text("shop"))]).await;

    // Browsing it: the app's databases, their collections and a page of documents.
    let databases = manager.mongo_databases("mongodb").await.unwrap();
    assert_eq!(databases.iter().map(|db| db.name.as_str()).collect::<Vec<_>>(), ["shop"], "MongoDB's own databases stay out of the list");
    let collections = manager.mongo_collections("mongodb", "shop".into()).await.unwrap();
    assert_eq!(collections.iter().map(|c| (c.name.as_str(), c.count)).collect::<Vec<_>>(), [("greetings", 1), ("ordered", 3)]);
    // Pages follow each other in order of _id, not in the order the documents were stored.
    let ordered = manager.mongo_documents("mongodb", "shop".into(), "ordered".into(), 0).await.unwrap();
    let ids: Vec<bool> = ["plum-0", "plum-2", "plum-3"].iter().zip(&ordered.documents).map(|(id, document)| document.contains(id)).collect();
    assert_eq!(ids, [true, true, true], "{:?}", ordered.documents);

    let page = manager.mongo_documents("mongodb", "shop".into(), "greetings".into(), 0).await.unwrap();
    assert_eq!((page.total, page.documents.len()), (1, 1));
    assert!(page.documents[0].contains("\"word\": \"plum-42\"") && page.documents[0].contains("\"$oid\""), "{}", page.documents[0]);

    stopped(&manager, "mongodb").await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs VersityGW with Homebrew and runs it; npm run test:services"]
async fn real_services_s3_storage_keeps_a_file_in_a_bucket_and_refuses_other_keys() {
    let (manager, dir) = manager("s3");
    running(&manager, "s3").await;
    s3_keeps_a_file(&manager).await;
    stopped(&manager, "s3").await;
    let _ = std::fs::remove_dir_all(dir);
}

/// Put a file in the first bucket and one made later, and read it back, signing as Amazon's SDKs do.
async fn s3_keeps_a_file(manager: &Arc<ServiceManager>) {
    let base = format!("http://127.0.0.1:{}", port(manager, "s3"));
    let secret = manager.key(&manager.instance("s3").unwrap()).unwrap();
    let curl = async |secret: &str, args: &[&str]| {
        let user = format!("{}:{secret}", super::S3_ACCESS_KEY);
        // A region that isn't the server's own, as an app may come with any.
        let mut command = tokio::process::Command::new("/usr/bin/curl");
        command.args(["-s", "-w", "\n%{http_code}", "--aws-sigv4", "aws:amz:eu-west-1:s3", "--user", &user]).args(args);
        String::from_utf8(command.output().await.unwrap().stdout).unwrap()
    };

    manager.create_database("s3", "photos").await.unwrap();
    for bucket in ["app", "photos"] {
        let file = format!("{base}/{bucket}/fruit/plum.txt");
        let put = curl(&secret, &["-X", "PUT", "--data-binary", "a plum", &file]).await;
        assert!(put.ends_with("200"), "{put}\n{}", manager.logs("s3").unwrap().join("\n"));
        assert_eq!(curl(&secret, &[&file]).await, "a plum\n200");
        assert!(curl("wrong", &[&file]).await.ends_with("403"), "only its own key works");
        assert_eq!(reqwest::get(&file).await.unwrap().status(), reqwest::StatusCode::FORBIDDEN, "and no key at all doesn't");
    }
}

/// Start the service `id` with the database `shop` made by `script`, and take a snapshot of it.
async fn shop_to_copy(id: &str, name: &str, script: &str) -> (Arc<ServiceManager>, PathBuf, StartSnapshot) {
    let (manager, dir) = manager(name);
    if id.contains('@') {
        manager.add_version(id).unwrap();
    }
    running(&manager, id).await;
    manager.create_database(id, "shop").await.unwrap();
    let file = dir.join("shop.sql");
    std::fs::write(&file, script).unwrap();
    let instance = manager.instance(id).unwrap();
    let mut client = if instance.kind() == "mysql" {
        let mut client = manager.mysql_command(&instance, "mysql");
        client.args(["--default-character-set=utf8mb4", "shop"]);
        client
    } else {
        let mut client = tokio::process::Command::new(manager.binary_path(&instance, "psql"));
        client.args(["-h", "127.0.0.1", "-p", &port(&manager, id).to_string(), "-U", "root", "-d", "shop", "-v", "ON_ERROR_STOP=1", "-q"]);
        client
    };
    manager.run_captured(&mut client, Some(&file)).await.unwrap();
    let snapshot = manager.take_snapshot(id, "shop").await.unwrap();
    let start = StartSnapshot { service: id.into(), database: "shop".into(), snapshot: snapshot.id };
    manager.keep_templates(vec![start.clone()]);
    (manager, dir, start)
}

/// Copy `start` for two tasks at once; gives back how far each was said to be.
async fn copied_twice(manager: &Arc<ServiceManager>, start: &StartSnapshot) -> Vec<String> {
    let said = Arc::new(Mutex::new(Vec::new()));
    let heard = said.clone();
    let progress: Progress = Arc::new(move |far| heard.lock().unwrap().push(far.to_string()));
    let port = port(manager, &start.service);
    let (one, other) =
        tokio::join!(manager.create_filled_agent_database(port, "shop_one", start, &progress), manager.create_filled_agent_database(port, "shop_other", start, &progress));
    assert_eq!((one, other), (Ok(Created::Made), Ok(Created::Made)), "{:?}", manager.logs(&start.service));
    said.lock().unwrap().clone()
}

async fn names(manager: &ServiceManager, id: &str) -> Vec<String> {
    manager.databases(id).await.unwrap().into_iter().map(|database| database.name).collect()
}

async fn until(what: &str, mut done: impl AsyncFnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(30);
    while !done().await {
        assert!(Instant::now() < deadline, "waited too long for {what}");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs PostgreSQL with Homebrew and runs it; npm run test:services"]
async fn real_services_postgres_tasks_start_with_a_copy_of_a_snapshot() {
    let (manager, dir, start) = shop_to_copy(
        "postgres",
        "pg-copy",
        "CREATE ROLE shop LOGIN; ALTER DATABASE shop OWNER TO shop; ALTER DATABASE shop SET app.tenant = 'a b'; SET ROLE shop; \
         CREATE TABLE orders (id SERIAL PRIMARY KEY, total INT CHECK (total > 0)); INSERT INTO orders (total) SELECT 1 + i % 99 FROM generate_series(1, 50000) i; CREATE INDEX by_total ON orders (total);",
    )
    .await;
    sql(&manager, "postgres", "shop", "DELETE FROM orders WHERE id > 10").await;

    let said = copied_twice(&manager, &start).await;
    assert!(said.iter().any(|far| far.starts_with("loading it once")) && said.iter().filter(|far| *far == "copying it").count() == 2, "{said:?}");

    let marked = "SELECT COUNT(*) FROM pg_database WHERE datistemplate AND NOT datallowconn AND datname LIKE 'vixen%'";
    assert_eq!(sql(&manager, "postgres", "postgres", marked).await, "1", "both copied one template");
    for name in ["shop_one", "shop_other"] {
        assert_eq!(sql(&manager, "postgres", name, "SELECT COUNT(*) || current_setting('app.tenant') FROM orders").await, "50000a b");
        // A migration newer than the snapshot, as the role the app signs in as.
        sql(&manager, "postgres", name, "SET ROLE shop; ALTER TABLE orders ADD COLUMN note TEXT; CREATE TABLE later (id INT); INSERT INTO orders (total) VALUES (5)").await;
        assert_eq!(sql(&manager, "postgres", name, "SELECT MAX(id) FROM orders").await, "50001", "ids carry on");
    }
    assert_eq!(sql(&manager, "postgres", "shop", "SELECT COUNT(*) FROM orders").await, "10", "the user's own is as it was");
    assert_eq!(names(&manager, "postgres").await, ["shop", "shop_one", "shop_other"], "the template isn't listed");

    manager.drop_agent_database(port(&manager, "postgres"), "shop_one").await.unwrap();
    manager.keep_templates(Vec::new());
    until("the template to go", async || sql(&manager, "postgres", "postgres", marked).await == "0").await;
    assert_eq!(names(&manager, "postgres").await, ["shop", "shop_other"]);

    stopped(&manager, "postgres").await;
    let _ = std::fs::remove_dir_all(dir);
}

/// Tables of every kind that MySQL keeps in its own way, an event that empties one each second,
/// and a trigger that mustn't run as the rows are copied.
const EVERY_KIND: &str = "
ALTER DATABASE shop CHARACTER SET utf8mb4 COLLATE utf8mb4_unicode_ci;
CREATE TABLE customers (id INT PRIMARY KEY AUTO_INCREMENT, name VARCHAR(50));
INSERT INTO customers (name) VALUES ('Zoë'), ('Ann'), ('Bo');
CREATE TABLE Orders (id INT PRIMARY KEY AUTO_INCREMENT, customer_id INT, j JSON, v INT GENERATED ALWAYS AS (j->>'$.a') VIRTUAL, b VARBINARY(10), g POINT NOT NULL SRID 0,
  KEY (v), SPATIAL KEY (g), FOREIGN KEY (customer_id) REFERENCES customers (id));
INSERT INTO Orders (customer_id, j, b, g) VALUES (1, '{\"a\":5}', x'000AFF', POINT(1, 2));
CREATE TABLE parts (id INT, y INT, PRIMARY KEY (id, y)) PARTITION BY RANGE (y) (PARTITION p0 VALUES LESS THAN (10), PARTITION p1 VALUES LESS THAN MAXVALUE);
INSERT INTO parts VALUES (1, 1), (2, 20);
CREATE TABLE posts (id INT PRIMARY KEY AUTO_INCREMENT, body TEXT, FULLTEXT KEY (body));
INSERT INTO posts (body) VALUES ('hello world'), ('line\\nbreak');
CREATE TABLE log (id INT PRIMARY KEY AUTO_INCREMENT, what TEXT);
CREATE TABLE old (id INT PRIMARY KEY) ENGINE = MyISAM;
INSERT INTO old VALUES (3);
CREATE TABLE `odd-näme t` (id INT PRIMARY KEY);
INSERT INTO `odd-näme t` VALUES (7);
CREATE TABLE fleeting (x INT);
INSERT INTO fleeting VALUES (1), (1);
CREATE VIEW fives AS SELECT id FROM Orders WHERE v = 5;
DELIMITER ;;
CREATE TRIGGER after_post AFTER INSERT ON posts FOR EACH ROW INSERT INTO log (what) VALUES (NEW.body);;
CREATE PROCEDURE hello()
BEGIN
  SELECT 'hi';
END;;
CREATE EVENT wipe ON SCHEDULE EVERY 1 SECOND DO DELETE FROM fleeting;;
DELIMITER ;
";

async fn mysql_tasks_start_with_a_copy(id: &str, name: &str) {
    let (manager, dir, start) = shop_to_copy(id, name, EVERY_KIND).await;
    let file = manager.snapshot_root(&manager.instance(id).unwrap()).join("shop").join(&start.snapshot);
    let snapshot = std::fs::read(&file).unwrap();

    let said = copied_twice(&manager, &start).await;
    assert_eq!(said.iter().filter(|far| *far == "keeping it for the next tasks").count(), 1, "loaded once: {said:?}");
    let log = manager.logs(id).unwrap().join("\n");
    assert!(!log.contains("row by row"), "the files were kept: {log}");

    for name in ["shop_one", "shop_other"] {
        let counts = "SELECT (SELECT COUNT(*) FROM customers), (SELECT COUNT(*) FROM Orders), (SELECT COUNT(*) FROM parts), (SELECT COUNT(*) FROM posts), (SELECT COUNT(*) FROM log), (SELECT COUNT(*) FROM fives)";
        assert_eq!(sql(&manager, id, name, counts).await, "3\t1\t2\t2\t0\t1", "{name}: the trigger didn't run for the copied rows");
        assert_eq!(
            sql(
                &manager,
                id,
                name,
                "SELECT HEX(name) FROM customers WHERE id = 1; SELECT v, HEX(b), ST_X(g) FROM Orders; SELECT COUNT(*) FROM posts WHERE MATCH (body) AGAINST ('hello')"
            )
            .await,
            "5A6FC3AB\n5\t000AFF\t1\n1"
        );
        assert_eq!(
            sql(&manager, id, name, "SELECT id FROM `odd-n\u{e4}me t`; SELECT id FROM old; CALL hello(); SELECT @@collation_database").await,
            "7\n3\nhi\nutf8mb4_unicode_ci"
        );
        assert!(sql(&manager, id, name, "CHECK TABLE customers, Orders, parts, posts").await.lines().all(|line| line.ends_with("OK")));
        assert_eq!(
            sql(&manager, id, name, "INSERT INTO posts (body) VALUES ('new'); SELECT COUNT(*) FROM log; INSERT INTO customers (name) VALUES ('Cy'); SELECT MAX(id) FROM customers")
                .await,
            "1\n4"
        );
        let instance = manager.instance(id).unwrap();
        let orphan = manager
            .run_captured(manager.mysql_command(&instance, "mysql").args(["-e", "INSERT INTO Orders (customer_id, g) VALUES (99, POINT(1, 1))", name]), None)
            .await
            .unwrap_err();
        assert!(orphan.contains("foreign key constraint fails"), "{orphan}");
        // The event is there, and a migration newer than the snapshot runs.
        until("the event to run", async || sql(&manager, id, name, "SELECT COUNT(*) FROM fleeting").await == "0").await;
        sql(&manager, id, name, "ALTER TABLE customers ADD COLUMN note TEXT, ADD KEY (name)").await;
    }
    assert_eq!(std::fs::read(&file).unwrap(), snapshot, "the snapshot is as it was");
    assert_eq!(names(&manager, id).await, ["shop", "shop_one", "shop_other"]);

    // A copy that fails at its very end leaves nothing that looks ready, and the next task gets a new template.
    let folder = std::fs::read_dir(manager.template_root(&manager.instance(id).unwrap())).unwrap().next().unwrap().unwrap().path();
    std::fs::write(folder.join("rest.sql"), "no SQL;").unwrap();
    let quiet: Progress = Arc::new(|_| {});
    let error = manager.create_filled_agent_database(port(&manager, id), "shop_third", &start, &quiet).await.unwrap_err();
    assert!(error.contains("Take a new snapshot in Services"), "{error}");
    assert_eq!(names(&manager, id).await, ["shop", "shop_one", "shop_other"]);
    assert_eq!(manager.create_filled_agent_database(port(&manager, id), "shop_third", &start, &quiet).await, Ok(Created::Made));
    assert_eq!(sql(&manager, id, "shop_third", "SELECT COUNT(*) FROM customers").await, "3");
    // Nor is a file cut short, by a power cut say, ever imported: a server may crash on one.
    std::fs::write(folder.join("tables/customers.ibd"), "cut short").unwrap();
    assert_eq!(manager.create_filled_agent_database(port(&manager, id), "shop_fourth", &start, &quiet).await, Ok(Created::Made));
    manager.drop_agent_database(port(&manager, id), "shop_fourth").await.unwrap();

    // What a Vixen that crashed left half-filled goes when the server starts; a copy of it by another name doesn't.
    for (name, comment) in [("shop_half", "shop_half"), ("shop_mine", "shop_half")] {
        sql(&manager, id, "shop", &format!("CREATE DATABASE {name}; CREATE TABLE {name}.vixen_unfinished (id INT) COMMENT = '{comment}'")).await;
    }
    stopped(&manager, id).await;
    manager.ensure_running(id).await.unwrap();
    until("the half-filled one to go", async || !names(&manager, id).await.contains(&"shop_half".to_string())).await;
    manager.drop_agent_database(port(&manager, id), "shop_one").await.unwrap();
    manager.delete_snapshot(id, "shop", &start.snapshot).unwrap();
    until("the template to go", async || !folder.exists()).await;
    assert_eq!(names(&manager, id).await, ["shop", "shop_mine", "shop_other", "shop_third"]);

    stopped(&manager, id).await;
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs MySQL with Homebrew and runs it; npm run test:services"]
async fn real_services_mysql_tasks_start_with_a_copy_of_a_snapshot() {
    mysql_tasks_start_with_a_copy("mysql", "my-copy").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs an older MySQL with Homebrew and runs it; npm run test:services"]
async fn real_services_an_older_mysqls_tasks_start_with_a_copy_of_a_snapshot() {
    mysql_tasks_start_with_a_copy("mysql@8.4", "my84-copy").await;
}
