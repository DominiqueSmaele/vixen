//! Installs a real version with the real Homebrew, runs a project on it and removes it again.
//! Run with `npm run test:languages`. Only a version that isn't on this Mac yet is installed,
//! so nothing of the user's is touched. Extensions are built for a PHP that is here, in a folder
//! of the test's own.

use super::homebrew::Formula;
use super::tests::{TempFolder, picks};
use super::*;

/// The login shell's PATH and links in Homebrew's own folder, which must stay as they are.
fn linked(places: &Places) -> Vec<String> {
    let mut names: Vec<String> =
        std::fs::read_dir(places.brew.join("bin")).unwrap().flatten().map(|entry| format!("{} {:?}", entry.file_name().display(), std::fs::read_link(entry.path()).ok())).collect();
    names.sort();
    names
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs Go with Homebrew, about 200 MB, and removes it again"]
async fn real_languages_installs_runs_and_removes_a_version_and_links_nothing() {
    let folder = TempFolder::new("real");
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let languages = Languages::of_this_mac(home, folder.path().join("data"));
    let env = shell_env::login_environment();
    languages.refresh_formulas(false).await.unwrap();
    let here: Vec<String> =
        languages.found(&env).iter().filter(|one| one.source == Source::Homebrew && one.language == Language::Go).filter_map(|one| one.formula.clone()).collect();
    let formulas = languages.homebrew.formulas().unwrap();
    for language in Language::ALL {
        assert!(formulas.iter().any(|formula| formula.language == language && !formula.dropped), "Homebrew has {}", language.name());
    }
    // The smallest to install, and an older one, as its formula is never the linked `go`.
    let formula = formulas
        .iter()
        .find(|formula| formula.language == Language::Go && formula.name.contains('@') && !formula.dropped && !here.contains(&formula.name))
        .expect("a Go that isn't here yet");
    let before = linked(&languages.places);

    let line = Formula::line(formula);
    languages.install("go", &line).await.unwrap();
    assert_eq!(linked(&languages.places), before, "nothing is linked");
    let pick = format!("homebrew:{line}");
    let project = folder.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let chosen = languages.environment(&picks(&[("go", &pick)]), &project, env.clone()).unwrap();
    for shell in [["/bin/bash", "-c"], ["/bin/zsh", "-lic"]] {
        let output = Command::new(shell[0]).args([shell[1], "go version"]).env_clear().envs(chosen.iter().cloned()).output().unwrap();
        let said = String::from_utf8_lossy(&output.stdout).into_owned();
        assert!(said.contains(&format!("go{line}")), "{shell:?}: {said}");
    }

    languages.remove("go", &pick, false, Vec::new).await.unwrap();
    assert!(languages.environment(&picks(&[("go", &pick)]), &project, env).unwrap_err().contains("isn't installed any more"));
    assert_eq!(linked(&languages.places), before);
}

/// Every file in `folder`, with when it was last changed.
fn files(folder: &Path) -> Vec<(PathBuf, Option<SystemTime>)> {
    let mut all = Vec::new();
    for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
        match entry.file_type() {
            Ok(kind) if kind.is_dir() => all.extend(files(&entry.path())),
            _ => all.push((entry.path(), entry.metadata().and_then(|about| about.modified()).ok())),
        }
    }
    all.sort();
    all
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads and builds PHP extensions for a Homebrew PHP that is here, in a folder of its own"]
async fn real_languages_adds_extensions_and_limits_to_a_php_and_changes_none_of_its_files() {
    let folder = TempFolder::new("real php");
    let home = PathBuf::from(std::env::var("HOME").unwrap());
    let languages = Languages::of_this_mac(home, folder.path().join("data"));
    let env = shell_env::login_environment();
    let Some(php) = languages.found(&env).into_iter().find(|one| one.source == Source::Homebrew && one.language == Language::Php) else {
        eprintln!("Skipped: this Mac has no PHP from Homebrew.");
        return;
    };
    if !languages.places.brew.join("opt/autoconf").exists() {
        eprintln!("Skipped: building would install autoconf on this Mac.");
        return;
    }
    let (id, shared) = (php.id(), languages.places.brew.join("etc/php"));
    let before = files(&shared);
    let missing: Vec<String> = languages
        .php_view(&id, &env)
        .await
        .unwrap()
        .extensions
        .into_iter()
        .filter(|one| one.state == php::ExtensionState::Missing && one.id != "imagick")
        .map(|one| one.id)
        .collect();
    for name in &missing {
        languages.add_php_extension(&id, name, &env).await.unwrap();
    }
    languages.save_php(&id, PhpSettings { limits: [("memory_limit".to_string(), "333M".to_string())].into(), xdebug: Some(true) }).unwrap();

    let project = folder.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let chosen = languages.environment(&picks(&[("php", &id)]), &project, env).unwrap();
    let asks = "echo ini_get('memory_limit'), ' ', implode(' ', get_loaded_extensions());";
    let output = Command::new("/bin/zsh").args(["-lc", "php -r \"$0\"", asks]).env_clear().envs(chosen.iter().cloned()).output().unwrap();
    let said = String::from_utf8_lossy(&output.stdout).to_lowercase();
    assert!(said.starts_with("333m "), "{said}{}", String::from_utf8_lossy(&output.stderr));
    for name in &missing {
        assert!(said.contains(name), "{name} loads: {said}");
    }
    assert!(!missing.is_empty(), "there was something to add");
    assert_eq!(files(&shared), before, "PHP's own settings are as they were");
}
