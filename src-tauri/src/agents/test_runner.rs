//! Which test runner a project uses, so its settings can offer a check that runs the tests in
//! parallel, and how many processes each check may use. Several agents can finish their turns
//! together: checks take turns (`check_slots`) and each gets its share of the cores, so
//! together they don't ask for more processes than the Mac has.

use std::path::Path;

use serde_json::Value;

/// How many checks run at the same time, across every project, unless Settings says otherwise;
/// the rest wait their turn.
pub const DEFAULT_CHECKS_AT_ONCE: usize = 2;
/// The variable a check's command reads for how many processes it may use.
pub const PROCESSES_VARIABLE: &str = "VIXEN_TEST_PROCESSES";
/// How a suggested command spells its share of the cores.
const PROCESSES: &str = "$VIXEN_TEST_PROCESSES";
/// Variables runners read for their number of workers when the command doesn't say. Each only
/// lowers the runner's own default of every core, so a check whose command picks its own number
/// keeps it. Left alone when the user's environment sets them.
const RUNNER_VARIABLES: &[&str] = &["RUST_TEST_THREADS", "PYTEST_XDIST_AUTO_NUM_WORKERS"];
/// The cores Vixen assumes when macOS doesn't say.
const FALLBACK_CORES: usize = 4;

/// How many cores this Mac has.
pub fn cores() -> usize {
    std::thread::available_parallelism().map_or(FALLBACK_CORES, std::num::NonZero::get)
}

/// How many processes one check may use: its share of the cores when all `at_once` checks that
/// may run together do.
pub fn processes_per_check(cores: usize, at_once: usize) -> usize {
    (cores / at_once.max(1)).max(1)
}

/// Give a check's environment its share of the cores, for its command and for runners that
/// read a variable of their own.
pub fn limit_processes(env: &mut Vec<(String, String)>, cores: usize, at_once: usize) {
    let processes = processes_per_check(cores, at_once).to_string();
    env.retain(|(key, _)| key != PROCESSES_VARIABLE);
    env.push((PROCESSES_VARIABLE.to_string(), processes.clone()));
    for variable in RUNNER_VARIABLES {
        if !env.iter().any(|(key, _)| key == variable) {
            env.push(((*variable).to_string(), processes.clone()));
        }
    }
}

/// A check for the project, guessed from its files: its tests, in parallel when the runner can,
/// with no more processes than `$VIXEN_TEST_PROCESSES`. None when Vixen can't tell how it tests.
pub fn suggested_check(project: &Path) -> Option<String> {
    php(project)
        .or_else(|| ruby(project))
        .or_else(|| python(project))
        .or_else(|| project.join("mix.exs").is_file().then(|| format!("mix test --max-cases {PROCESSES}")))
        .or_else(|| project.join("go.mod").is_file().then(|| format!("go test -p {PROCESSES} ./...")))
        .or_else(|| rust(project))
        .or_else(|| javascript(project))
}

fn read(path: &Path) -> Option<String> {
    std::fs::read_to_string(path).ok()
}

fn read_json(path: &Path) -> Option<Value> {
    serde_json::from_str(&read(path)?).ok()
}

/// Laravel, Pest and `PHPUnit`: in parallel when `ParaTest` is installed, which Pest brings along.
fn php(project: &Path) -> Option<String> {
    let composer = read_json(&project.join("composer.json"))?;
    let lock = read_json(&project.join("composer.lock"));
    let requires = |name: &str| ["require", "require-dev"].iter().any(|section| composer[section].get(name).is_some());
    let locked = |name: &str| {
        lock.as_ref().is_some_and(|lock| {
            ["packages", "packages-dev"].iter().any(|section| lock[section].as_array().is_some_and(|packages| packages.iter().any(|package| package["name"] == name)))
        })
    };
    let paratest = requires("brianium/paratest") || locked("brianium/paratest");
    let parallel = |command: &str| if paratest { format!("{command} --parallel --processes={PROCESSES}") } else { command.to_string() };
    if project.join("artisan").is_file() {
        return Some(parallel("php artisan test"));
    }
    if requires("pestphp/pest") {
        return Some(parallel("vendor/bin/pest"));
    }
    if paratest {
        return Some(format!("vendor/bin/paratest --processes={PROCESSES}"));
    }
    requires("phpunit/phpunit").then(|| "vendor/bin/phpunit".to_string())
}

/// `RSpec`, in parallel with the `parallel_tests` gem, or Rails' own tests, which run in parallel
/// when `test_helper.rb` asks for every processor.
fn ruby(project: &Path) -> Option<String> {
    let gemfile = read(&project.join("Gemfile"))?;
    let has = |gem: &str| gemfile.contains(&format!("\"{gem}\"")) || gemfile.contains(&format!("'{gem}'"));
    if has("rspec-rails") || has("rspec") {
        return Some(if has("parallel_tests") { format!("bundle exec parallel_rspec -n {PROCESSES}") } else { "bundle exec rspec".to_string() });
    }
    if !project.join("bin/rails").is_file() {
        return None;
    }
    // `PARALLEL_WORKERS` overrides any number the helper sets, so only when it asks for every core.
    let parallel = read(&project.join("test/test_helper.rb")).is_some_and(|helper| helper.contains(":number_of_processors"));
    Some(if parallel { format!("PARALLEL_WORKERS={PROCESSES} bin/rails test") } else { "bin/rails test".to_string() })
}

/// pytest, in parallel with pytest-xdist, or Django's own tests, which run in parallel by themselves.
fn python(project: &Path) -> Option<String> {
    let mut dependencies = ["pyproject.toml", "setup.cfg", "Pipfile"].iter().filter_map(|file| read(&project.join(file))).collect::<Vec<_>>();
    if let Ok(entries) = std::fs::read_dir(project) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with("requirements")
                && Path::new(&name).extension().is_some_and(|extension| extension == "txt")
                && let Some(text) = read(&entry.path())
            {
                dependencies.push(text);
            }
        }
    }
    let dependencies = dependencies.join("\n").to_lowercase();
    let tool = if project.join("uv.lock").is_file() {
        Some("uv run")
    } else if project.join("poetry.lock").is_file() {
        Some("poetry run")
    } else {
        None
    };
    if dependencies.contains("pytest") {
        let pytest = tool.map_or_else(|| "python3 -m pytest".to_string(), |tool| format!("{tool} pytest"));
        return Some(if dependencies.contains("pytest-xdist") { format!("{pytest} -n {PROCESSES}") } else { pytest });
    }
    let python = tool.map_or_else(|| "python3".to_string(), |tool| format!("{tool} python"));
    project.join("manage.py").is_file().then(|| format!("{python} manage.py test --parallel {PROCESSES}"))
}

/// cargo-nextest when the project set it up, else `cargo test`, which `RUST_TEST_THREADS` limits.
fn rust(project: &Path) -> Option<String> {
    if !project.join("Cargo.toml").is_file() {
        return None;
    }
    let Some(nextest) = read(&project.join(".config/nextest.toml")) else { return Some("cargo test".to_string()) };
    // A project that chose its own number of threads, such as one for tests that share state, keeps it.
    Some(if nextest.contains("test-threads") { "cargo nextest run".to_string() } else { format!("cargo nextest run --test-threads={PROCESSES}") })
}

/// The `test` script, with a limit on workers when it is only Vitest or Jest.
fn javascript(project: &Path) -> Option<String> {
    let package = read_json(&project.join("package.json"))?;
    let script = package["scripts"]["test"].as_str()?.trim();
    if script.is_empty() || script.contains("no test specified") {
        return None;
    }
    let has = |file: &str| project.join(file).is_file();
    let (run, separator) = if has("pnpm-lock.yaml") {
        ("pnpm test", "")
    } else if has("yarn.lock") {
        ("yarn test", "")
    } else if has("bun.lock") || has("bun.lockb") {
        ("bun run test", "")
    } else {
        ("npm test", " --")
    };
    let words: Vec<&str> = script.split_whitespace().collect();
    // Flags go on the end of the script, so only when the script is the runner alone.
    let alone = !script.contains(['&', '|', ';', '>', '<']);
    let flags = match words.first().copied() {
        Some("vitest") if alone => {
            // Vitest watches for changes unless told to run once.
            let once = if words.contains(&"run") || words.contains(&"--run") { "" } else { " --run" };
            format!("{once} --maxWorkers={PROCESSES}")
        }
        Some("jest") if alone => format!(" --maxWorkers={PROCESSES}"),
        _ => return Some(run.to_string()),
    };
    Some(format!("{run}{separator}{flags}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    /// An empty project folder of its own, with these files.
    fn project(name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("vixen-test-runner-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        for (file, text) in files {
            let path = dir.join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, text).unwrap();
        }
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn suggested(name: &str, files: &[(&str, &str)]) -> Option<String> {
        let dir = project(name, files);
        let suggestion = suggested_check(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        suggestion
    }

    #[test]
    fn each_check_gets_an_equal_share_of_the_cores_and_at_least_one() {
        for at_once in 1..=8 {
            assert_eq!(processes_per_check(10, at_once), 10 / at_once);
            assert!(processes_per_check(10, at_once) * at_once <= 10, "checks running together never ask for more than every core");
        }
        assert_eq!(processes_per_check(1, 2), 1);
        assert_eq!(processes_per_check(4, 8), 1);
        assert_eq!(processes_per_check(0, 0), 1);
    }

    #[test]
    fn a_check_hears_its_share_of_the_cores_but_keeps_runner_settings_the_user_chose() {
        let mut env = vec![("VIXEN_TEST_PROCESSES".to_string(), "99".to_string()), ("RUST_TEST_THREADS".to_string(), "1".to_string())];
        limit_processes(&mut env, 8, 2);
        let value = |key: &str| env.iter().filter(|(name, _)| name == key).map(|(_, value)| value.as_str()).collect::<Vec<_>>();
        let share = processes_per_check(8, 2).to_string();
        assert_eq!(value("VIXEN_TEST_PROCESSES"), [share.as_str()], "Vixen's own is always its share");
        assert_eq!(value("RUST_TEST_THREADS"), ["1"], "the user's own number stays");
        assert_eq!(value("PYTEST_XDIST_AUTO_NUM_WORKERS"), [share.as_str()]);
    }

    #[test]
    fn a_project_vixen_cannot_read_gets_no_suggestion() {
        assert_eq!(suggested("empty", &[]), None);
        assert_eq!(suggested("npm-default", &[("package.json", r#"{"scripts":{"test":"echo \"Error: no test specified\" && exit 1"}}"#)]), None);
        assert_eq!(suggested("broken-composer", &[("composer.json", "{")]), None);
    }

    #[test]
    fn laravel_runs_in_parallel_only_when_paratest_is_installed() {
        let laravel = r#"{"require":{"laravel/framework":"^11"},"require-dev":{"phpunit/phpunit":"^11"}}"#;
        assert_eq!(suggested("laravel", &[("artisan", ""), ("composer.json", laravel)]).as_deref(), Some("php artisan test"));
        let lock = r#"{"packages":[],"packages-dev":[{"name":"brianium/paratest"}]}"#;
        assert_eq!(
            suggested("laravel-paratest", &[("artisan", ""), ("composer.json", laravel), ("composer.lock", lock)]).as_deref(),
            Some("php artisan test --parallel --processes=$VIXEN_TEST_PROCESSES")
        );
    }

    #[test]
    fn pest_and_phpunit_projects_get_their_own_runner() {
        let pest = r#"{"require-dev":{"pestphp/pest":"^3","brianium/paratest":"^7"}}"#;
        assert_eq!(suggested("pest", &[("composer.json", pest)]).as_deref(), Some("vendor/bin/pest --parallel --processes=$VIXEN_TEST_PROCESSES"));
        let paratest = r#"{"require-dev":{"phpunit/phpunit":"^11","brianium/paratest":"^7"}}"#;
        assert_eq!(suggested("paratest", &[("composer.json", paratest)]).as_deref(), Some("vendor/bin/paratest --processes=$VIXEN_TEST_PROCESSES"));
        assert_eq!(suggested("phpunit", &[("composer.json", r#"{"require-dev":{"phpunit/phpunit":"^11"}}"#)]).as_deref(), Some("vendor/bin/phpunit"));
    }

    #[test]
    fn rails_sets_its_workers_only_when_the_helper_asks_for_every_processor() {
        let gemfile = "gem \"rails\"\n";
        let every = "parallelize(workers: :number_of_processors)\n";
        assert_eq!(
            suggested("rails-parallel", &[("Gemfile", gemfile), ("bin/rails", ""), ("test/test_helper.rb", every)]).as_deref(),
            Some("PARALLEL_WORKERS=$VIXEN_TEST_PROCESSES bin/rails test")
        );
        let one = "parallelize(workers: 1)\n";
        assert_eq!(suggested("rails-serial", &[("Gemfile", gemfile), ("bin/rails", ""), ("test/test_helper.rb", one)]).as_deref(), Some("bin/rails test"));
        assert_eq!(suggested("rspec", &[("Gemfile", "gem 'rspec-rails'\n"), ("bin/rails", "")]).as_deref(), Some("bundle exec rspec"));
        assert_eq!(
            suggested("parallel-rspec", &[("Gemfile", "gem 'rspec-rails'\ngem 'parallel_tests'\n")]).as_deref(),
            Some("bundle exec parallel_rspec -n $VIXEN_TEST_PROCESSES")
        );
    }

    #[test]
    fn python_projects_run_pytest_with_xdist_or_djangos_own_parallel_tests() {
        assert_eq!(suggested("pytest", &[("requirements-dev.txt", "pytest==8\n")]).as_deref(), Some("python3 -m pytest"));
        assert_eq!(
            suggested("xdist", &[("pyproject.toml", "[dependency-groups]\ndev = [\"pytest-xdist>=3\"]\n"), ("uv.lock", "")]).as_deref(),
            Some("uv run pytest -n $VIXEN_TEST_PROCESSES")
        );
        assert_eq!(suggested("django", &[("manage.py", ""), ("requirements.txt", "Django==5\n")]).as_deref(), Some("python3 manage.py test --parallel $VIXEN_TEST_PROCESSES"));
    }

    #[test]
    fn go_elixir_and_rust_limit_their_own_parallelism() {
        assert_eq!(suggested("go", &[("go.mod", "module shop\n")]).as_deref(), Some("go test -p $VIXEN_TEST_PROCESSES ./..."));
        assert_eq!(suggested("elixir", &[("mix.exs", "")]).as_deref(), Some("mix test --max-cases $VIXEN_TEST_PROCESSES"));
        assert_eq!(suggested("cargo", &[("Cargo.toml", "")]).as_deref(), Some("cargo test"));
        assert_eq!(
            suggested("nextest", &[("Cargo.toml", ""), (".config/nextest.toml", "[profile.default]\n")]).as_deref(),
            Some("cargo nextest run --test-threads=$VIXEN_TEST_PROCESSES")
        );
        let own = "[profile.default]\ntest-threads = 1\n";
        assert_eq!(suggested("nextest-own", &[("Cargo.toml", ""), (".config/nextest.toml", own)]).as_deref(), Some("cargo nextest run"), "its own number stays");
    }

    #[test]
    fn javascript_limits_workers_only_when_the_test_script_is_the_runner_alone() {
        assert_eq!(suggested("vitest", &[("package.json", r#"{"scripts":{"test":"vitest"}}"#)]).as_deref(), Some("npm test -- --run --maxWorkers=$VIXEN_TEST_PROCESSES"));
        assert_eq!(
            suggested("vitest-pnpm", &[("package.json", r#"{"scripts":{"test":"vitest run"}}"#), ("pnpm-lock.yaml", "")]).as_deref(),
            Some("pnpm test --maxWorkers=$VIXEN_TEST_PROCESSES")
        );
        assert_eq!(suggested("jest", &[("package.json", r#"{"scripts":{"test":"jest"}}"#), ("yarn.lock", "")]).as_deref(), Some("yarn test --maxWorkers=$VIXEN_TEST_PROCESSES"));
        assert_eq!(suggested("chained", &[("package.json", r#"{"scripts":{"test":"vitest run && cargo test"}}"#)]).as_deref(), Some("npm test"));
        assert_eq!(suggested("mocha", &[("package.json", r#"{"scripts":{"test":"mocha"}}"#)]).as_deref(), Some("npm test"));
    }

    #[test]
    fn a_laravel_app_with_a_test_script_in_package_json_runs_its_php_tests() {
        let files = [("artisan", ""), ("composer.json", r#"{"require-dev":{"pestphp/pest":"^3"}}"#), ("package.json", r#"{"scripts":{"test":"vitest"}}"#)];
        assert_eq!(suggested("laravel-js", &files).as_deref(), Some("php artisan test"));
    }
}
