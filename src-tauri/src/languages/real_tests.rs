//! Installs a real version with the real Homebrew, runs a project on it and removes it again.
//! Run with `npm run test:languages`. Only a version that isn't on this Mac yet is installed,
//! so nothing of the user's is touched.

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
