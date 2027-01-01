//! Copies of snapshots for new tasks, on a PostgreSQL made of shell scripts: what's made, what's
//! dropped, and what never is. The real servers' side is in `real_tests.rs`.

use super::super::tests::FakeHomebrew;
use super::*;
use std::sync::atomic::{AtomicUsize, Ordering};

/// A PostgreSQL that keeps each database as the files `<name>` (what it holds), `<name>.comment`
/// and `<name>.sealed` in `databases`. A snapshot with "broken" in it doesn't load.
fn postgres(brew: &FakeHomebrew) -> u16 {
    let port = brew.listening_postgres();
    let (there, calls) = (brew.dir.join("databases"), brew.calls_file());
    std::fs::create_dir_all(&there).unwrap();
    let there = there.display();
    let program = |name: &str, script: &str| brew.program("postgresql@18", name, &format!("cd {there}\nfor last in \"$@\"; do :; done\n{script}"));
    program("createdb", r#"(set -C; : > "$last") 2>/dev/null || { echo "ERROR:  database \"$last\" already exists" >&2; exit 1; }"#);
    program(
        "dropdb",
        &format!(r#"if [ -f "$last.sealed" ]; then echo "ERROR:  cannot drop a template database" >&2; exit 1; fi; rm -f "$last" "$last.comment"; echo "drop $last" >> {calls}"#),
    );
    program(
        "pg_restore",
        &format!(
            r#"echo load >> {calls}
while [ -f ../hold-load ]; do sleep 0.02; done
while [ "$1" != -d ]; do shift; done
echo half > "$2"
if grep -q broken "$last"; then echo "pg_restore: error: could not read from input file" >&2; exit 1; fi
cat "$last" > "$2""#
        ),
    );
    program(
        "psql",
        &format!(
            r#"while [ $# -gt 0 ]; do
  if [ "$1" != -c ]; then shift; continue; fi
  name=$(echo "$2" | cut -d '"' -f 2)
  case "$2" in
    COMMENT*) echo "$2" | cut -d "'" -f 2 > "$name.comment"; case "$2" in *"IS_TEMPLATE true"*) touch "$name.sealed" ;; esac ;;
    *"IS_TEMPLATE false") rm -f "$name.sealed" ;;
    "CREATE DATABASE"*)
      from=$(echo "$2" | cut -d '"' -f 4)
      if [ ! -f "$from.sealed" ]; then echo "ERROR:  source database is being accessed by other users" >&2; exit 1; fi
      while [ -f ../hold-copy ]; do sleep 0.02; done
      (set -C; cat "$from" > "$name") 2>/dev/null || {{ echo "ERROR:  database \"$name\" already exists" >&2; exit 1; }}
      echo "copy $name" >> {calls} ;;
    "SELECT datname, datistemplate"*)
      list=$(for comment in *.comment; do
        [ -f "$comment" ] || continue
        name=${{comment%.comment}}; sealed=f; [ -f "$name.sealed" ] && sealed=t
        printf '%s\t%s\t%s\n' "$name" "$sealed" "$(cat "$comment")"
      done)
      if [ -f ../hold-list ]; then touch ../listed; fi
      while [ -f ../hold-list ]; do sleep 0.02; done
      echo "$list" ;;
    "SELECT datname, pg_database_size"*)
      for name in *; do case "$name" in *.*) ;; *) [ -f "$name.sealed" ] || printf '%s\t1\n' "$name" ;; esac; done ;;
  esac
  shift 2
done"#
        ),
    );
    port
}

/// A snapshot of `database` holding `rows`, as a project picks it.
fn snapshot(brew: &FakeHomebrew, database: &str, rows: &str) -> StartSnapshot {
    let folder = brew.dir.join("services/snapshots/postgres").join(database);
    std::fs::create_dir_all(&folder).unwrap();
    std::fs::write(folder.join("1765880000000.dump"), rows).unwrap();
    StartSnapshot { service: "postgres".into(), database: database.into(), snapshot: "1765880000000.dump".into() }
}

/// What the server holds, by name, without the comments and seals.
fn held(brew: &FakeHomebrew) -> Vec<(String, String)> {
    let files = std::fs::read_dir(brew.dir.join("databases")).unwrap().flatten().filter(|file| !file.file_name().to_string_lossy().contains('.'));
    let mut held: Vec<_> = files.map(|file| (file.file_name().to_string_lossy().into_owned(), std::fs::read_to_string(file.path()).unwrap())).collect();
    held.sort();
    held
}

fn templates(brew: &FakeHomebrew) -> usize {
    held(brew).iter().filter(|(name, _)| name.starts_with(TEMPLATE_PREFIX)).count()
}

fn count(brew: &FakeHomebrew, call: &str) -> usize {
    brew.calls().iter().filter(|line| line.as_str() == call).count()
}

fn quiet() -> Progress {
    Arc::new(|_| {})
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn two_tasks_at_once_load_the_snapshot_once_and_each_get_a_copy() {
    let brew = FakeHomebrew::new("tpl-two");
    let port = postgres(&brew);
    std::fs::write(brew.dir.join("databases/shop"), "the user's").unwrap();
    let start = snapshot(&brew, "shop", "rows");
    brew.manager.keep_templates(vec![start.clone()]);

    let progress = quiet();
    let (one, other) = tokio::join!(
        brew.manager.create_filled_agent_database(port, "shop_one", &start, &progress),
        brew.manager.create_filled_agent_database(port, "shop_other", &start, &progress)
    );

    assert_eq!((one, other), (Ok(Created::Made), Ok(Created::Made)));
    assert_eq!(count(&brew, "load"), 1);
    let held = held(&brew);
    assert_eq!(held[..3], [("shop".into(), "the user's".into()), ("shop_one".into(), "rows".into()), ("shop_other".into(), "rows".into())]);
    assert_eq!(held.len(), 4, "and the template: {held:?}");
    assert_eq!(std::fs::read_to_string(brew.dir.join("services/snapshots/postgres/shop/1765880000000.dump")).unwrap(), "rows", "the snapshot is as it was");

    // A later task finds the template there.
    brew.manager.create_filled_agent_database(port, "shop_later", &start, &progress).await.unwrap();
    assert_eq!(count(&brew, "load"), 1);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_name_thats_taken_is_left_as_it_is() {
    let brew = FakeHomebrew::new("tpl-taken");
    let port = postgres(&brew);
    std::fs::write(brew.dir.join("databases/shop_one"), "the user's").unwrap();
    let start = snapshot(&brew, "shop", "rows");

    assert_eq!(brew.manager.create_filled_agent_database(port, "shop_one", &start, &quiet()).await, Ok(Created::Taken));

    assert!(held(&brew).contains(&("shop_one".into(), "the user's".into())));
    assert_eq!(count(&brew, "drop shop_one"), 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_snapshot_that_fails_halfway_leaves_nothing_and_says_what_to_do() {
    let brew = FakeHomebrew::new("tpl-half");
    let port = postgres(&brew);
    let start = snapshot(&brew, "shop", "broken");

    let error = brew.manager.create_filled_agent_database(port, "shop_one", &start, &quiet()).await.unwrap_err();

    assert!(error.contains("could not read from input file") && error.ends_with("Take a new snapshot in Services and pick it in the project's settings."), "{error}");
    assert_eq!(held(&brew), [], "neither half a template nor half a database");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_snapshot_that_cant_be_used_says_why_before_anything_is_made() {
    let brew = FakeHomebrew::new("tpl-cant");
    let port = postgres(&brew);
    let start = snapshot(&brew, "shop", "rows");
    let refused = async |start: StartSnapshot| brew.manager.create_filled_agent_database(port, "shop_one", &start, &quiet()).await.unwrap_err();

    let other = refused(StartSnapshot { service: "mysql@8.4".into(), ..start.clone() }).await;
    assert!(other.contains("taken on MySQL 8.4, but the project uses PostgreSQL now. Pick another one"), "{other}");
    let outside = refused(StartSnapshot { snapshot: "../shop/1765880000000.dump".into(), ..start.clone() }).await;
    assert!(outside.contains("isn't there anymore"), "{outside}");
    std::fs::remove_file(brew.dir.join("services/snapshots/postgres/shop/1765880000000.dump")).unwrap();
    let gone = refused(start).await;
    assert_eq!(gone, "The snapshot of “shop” isn't there anymore. Pick another one in the project's settings.");
    assert_eq!(held(&brew), []);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_service_that_cant_start_says_to_start_it() {
    let brew = FakeHomebrew::new("tpl-stopped");
    let port = postgres(&brew);
    let start = snapshot(&brew, "shop", "rows");
    brew.program("postgresql@18", "initdb", "exit 1");

    let error = brew.manager.create_filled_agent_database(port, "shop_one", &start, &quiet()).await.unwrap_err();

    assert!(error.ends_with("Start PostgreSQL in Services, then start a new task."), "{error}");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_copy_nobody_waits_for_anymore_is_dropped() {
    let brew = FakeHomebrew::new("tpl-gone");
    let port = postgres(&brew);
    let start = snapshot(&brew, "shop", "rows");
    std::fs::write(brew.dir.join("hold-copy"), "").unwrap();
    let (manager, told) = (brew.manager.clone(), Arc::new(AtomicUsize::new(0)));
    let heard = told.clone();
    let progress: Progress = Arc::new(move |far| {
        heard.fetch_add(usize::from(far == "copying it"), Ordering::SeqCst);
    });
    let asked = tokio::spawn(async move { manager.create_filled_agent_database(port, "shop_one", &start, &progress).await });
    brew.wait_until("the copy to start", || told.load(Ordering::SeqCst) == 1).await;

    asked.abort();
    let _ = asked.await;
    std::fs::remove_file(brew.dir.join("hold-copy")).unwrap();

    brew.wait_until("it to be dropped", || count(&brew, "drop shop_one") == 1).await;
    assert_eq!((held(&brew).len(), templates(&brew)), (1, 1), "only the template is left");
}

#[tokio::test(flavor = "multi_thread")]
async fn templates_go_once_no_project_needs_them_and_nothing_else_does() {
    let brew = FakeHomebrew::new("tpl-clean");
    let port = postgres(&brew);
    let there = brew.dir.join("databases");
    // The user's own, however it's called, and one a Vixen that crashed was still loading.
    std::fs::write(there.join("vixen_template_mine"), "the user's").unwrap();
    std::fs::write(there.join("vixen_template_left"), "half").unwrap();
    std::fs::write(there.join("vixen_template_left.comment"), format!("{MARK}{UNFINISHED}")).unwrap();
    let (shop, blog) = (snapshot(&brew, "shop", "rows"), snapshot(&brew, "blog", "posts"));
    brew.manager.keep_templates(vec![shop.clone(), blog.clone()]);
    for (name, start) in [("shop_one", &shop), ("blog_one", &blog)] {
        brew.manager.create_filled_agent_database(port, name, start, &quiet()).await.unwrap();
    }
    brew.wait_until("what the crash left to go", || !there.join("vixen_template_left").exists()).await;
    assert_eq!(templates(&brew), 3);

    // The project picks another.
    brew.manager.keep_templates(vec![blog.clone()]);
    brew.wait_until("shop's template to go", || templates(&brew) == 2).await;
    // The snapshot is deleted.
    brew.manager.delete_snapshot("postgres", "blog", &blog.snapshot).unwrap();
    brew.wait_until("blog's template to go", || templates(&brew) == 1).await;

    let held = held(&brew);
    assert_eq!(held.iter().map(|(name, _)| name.as_str()).collect::<Vec<_>>(), ["blog_one", "shop_one", "vixen_template_mine"]);
}

#[tokio::test(flavor = "multi_thread")]
async fn a_template_isnt_removed_while_its_loaded_or_copied() {
    let brew = FakeHomebrew::new("tpl-busy");
    let port = postgres(&brew);
    let start = snapshot(&brew, "shop", "rows");
    std::fs::write(brew.dir.join("hold-load"), "").unwrap();
    let (manager, from) = (brew.manager.clone(), start.clone());
    let asked = tokio::spawn(async move { manager.create_filled_agent_database(port, "shop_one", &from, &quiet()).await });
    brew.wait_until("the load to start", || count(&brew, "load") == 1).await;

    // Nobody wants it anymore, while a task still waits for it.
    brew.manager.keep_templates(Vec::new());
    brew.manager.clean_templates(&brew.manager.instance("postgres").unwrap()).await.unwrap();
    assert_eq!(templates(&brew), 1);
    assert!(brew.manager.databases("postgres").await.unwrap().iter().all(|database| !database.name.starts_with(TEMPLATE_PREFIX)), "the user doesn't see it");
    std::fs::remove_file(brew.dir.join("hold-load")).unwrap();

    assert_eq!(asked.await.unwrap(), Ok(Created::Made));
    brew.wait_until("the template to go after the copy", || templates(&brew) == 0).await;
    assert_eq!(held(&brew), [("shop_one".to_string(), "rows".to_string())]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn what_was_finished_since_the_cleaning_up_looked_isnt_taken_for_left_over() {
    let brew = FakeHomebrew::new("tpl-since");
    let port = postgres(&brew);
    let start = snapshot(&brew, "shop", "rows");
    std::fs::write(brew.dir.join("hold-load"), "").unwrap();
    let (manager, from) = (brew.manager.clone(), start.clone());
    let asked = tokio::spawn(async move { manager.create_filled_agent_database(port, "shop_one", &from, &quiet()).await });
    brew.wait_until("the load to start", || count(&brew, "load") == 1).await;
    // The cleaning up sees the template unfinished, and goes on only once it's finished and copied.
    std::fs::write(brew.dir.join("hold-list"), "").unwrap();
    let manager = brew.manager.clone();
    let cleaning = tokio::spawn(async move { manager.clean_templates(&manager.instance("postgres").unwrap()).await });
    brew.wait_until("the list to be made", || brew.dir.join("listed").exists()).await;
    std::fs::remove_file(brew.dir.join("hold-load")).unwrap();
    assert_eq!(asked.await.unwrap(), Ok(Created::Made));
    std::fs::remove_file(brew.dir.join("hold-list")).unwrap();
    cleaning.await.unwrap().unwrap();

    assert_eq!(templates(&brew), 1);
    brew.manager.create_filled_agent_database(port, "shop_two", &start, &quiet()).await.unwrap();
    assert_eq!(count(&brew, "load"), 1, "it's still used");
}

#[tokio::test]
async fn a_project_is_offered_the_snapshots_on_its_own_service_its_own_database_first() {
    let brew = FakeHomebrew::new("tpl-offer");
    let port = brew.free_port("postgres");
    for database in ["blog", "shop"] {
        snapshot(&brew, database, "rows");
    }
    std::fs::create_dir_all(brew.dir.join("services/snapshots/mysql/old")).unwrap();
    std::fs::write(brew.dir.join("services/snapshots/mysql/old/1765880000000.sql"), "").unwrap();

    let offered = brew.manager.start_snapshots(port, "shop").unwrap();

    assert_eq!(offered.service, "PostgreSQL");
    assert_eq!(
        offered.snapshots.iter().map(|one| (one.pick.service.as_str(), one.pick.database.as_str(), one.size)).collect::<Vec<_>>(),
        [("postgres", "shop", 4), ("postgres", "blog", 4)]
    );
    assert_eq!(brew.manager.start_snapshots(1, "shop"), None, "no service of Vixen's there");
}

const DUMP: &str = "-- MySQL dump\n/*!40014 SET @OLD=1 */;\n\n--\n-- Table structure for table `a`\n--\nCREATE TABLE a (id INT);\nINSERT INTO a VALUES ('\\n-- Dumping events for database');\n\n--\n-- Dumping events for database 'shop'\n--\nCREATE EVENT wipe;\n-- Dump completed on 2027-01-01\n";

#[tokio::test]
async fn a_mysql_snapshot_is_split_after_its_tables_wherever_it_is_cut_into_chunks() {
    let file = std::env::temp_dir().join(format!("vixen-split-{}.sql", std::process::id()));
    let chunk = usize::try_from(CHUNK).unwrap();
    for padding in [0, chunk - 220, chunk - 200, chunk - 180, chunk - 160, 3 * chunk] {
        let dump = DUMP.replace("(id INT)", &format!("(id INT{})", " ".repeat(padding)));
        std::fs::write(&file, &dump).unwrap();
        let mut tables = Vec::new();
        let rest = String::from_utf8(feed_tables(&file, &mut tables, &quiet()).await.unwrap()).unwrap();
        let tables = String::from_utf8(tables).unwrap();
        assert!(dump.starts_with(&tables) && tables.ends_with("');\n\n--\n"), "{padding}");
        assert!(rest.starts_with("-- MySQL dump\n/*!40014 SET @OLD=1 */;") && !rest.contains("CREATE TABLE") && rest.contains("CREATE EVENT wipe"), "{rest}");
    }
    assert!(is_whole(&file).unwrap());
    std::fs::write(&file, &DUMP[..DUMP.len() - 60]).unwrap();
    assert!(!is_whole(&file).unwrap(), "one cut short");
    std::fs::write(&file, "-- MySQL dump\nCREATE TABLE a (id INT);\n").unwrap();
    assert!(feed_tables(&file, &mut Vec::new(), &quiet()).await.is_err());
    std::fs::remove_file(&file).unwrap();
}

#[test]
fn tables_are_shared_out_by_size() {
    let tables = [("a", 1), ("big", 100), ("b", 2), ("c", 3), ("d", 4)].map(|(name, size)| (name.to_string(), size));
    assert_eq!(shared_out(tables.to_vec()), [vec!["big"], vec!["d"], vec!["c"], vec!["b", "a"]]);
    assert!(shared_out(Vec::new()).is_empty());
}
