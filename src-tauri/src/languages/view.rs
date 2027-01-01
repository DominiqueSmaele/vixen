//! What the screen shows of languages: the versions on this Mac and in Homebrew, and what runs
//! on them.

use super::homebrew::LanguageJob;
use super::{Choice, Found, Language, Languages, Outcome, Source};
use serde::Serialize;
use std::collections::HashMap;
use std::path::Path;

/// The Services view's Languages part.
#[derive(Debug, Clone, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct LanguagesView {
    /// Whether this Mac has Homebrew, which installs them.
    pub homebrew: bool,
    /// Whether Homebrew's list was read: until then, what can be installed isn't known.
    pub listed: bool,
    pub languages: Vec<LanguageView>,
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
pub struct LanguageView {
    pub id: String,
    pub name: String,
    /// On this Mac, newest first.
    pub versions: Vec<VersionView>,
    /// In Homebrew and not on this Mac, newest first.
    pub available: Vec<AvailableView>,
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
pub struct VersionView {
    /// What a project's settings save to pick it: `homebrew:22`.
    pub id: String,
    pub version: String,
    /// Who installed it, as the user calls it.
    pub source: String,
    pub path: String,
    /// Homebrew installed it, so Vixen can update and remove it.
    pub managed: bool,
    /// The newer version an update brings.
    pub update: Option<String>,
    /// The line an update moves it to, when that's another: Node 25 to 26.
    pub moves_to: Option<String>,
    /// Homebrew has no updates for it any more.
    pub dropped: bool,
    /// The day Homebrew drops it, once that's known.
    pub drops_on: Option<String>,
    /// The projects that run with it, and the login shell.
    pub used_by: Vec<String>,
    pub job: Option<LanguageJob>,
}

#[derive(Debug, Clone, Serialize, ts_rs::TS)]
pub struct AvailableView {
    /// The line to install: `22`.
    pub line: String,
    pub version: String,
    pub drops_on: Option<String>,
    pub job: Option<LanguageJob>,
}

/// What uses a version, by language and id.
pub type Users = HashMap<(Language, String), Vec<String>>;

/// Note in `users` that `name` runs with these choices.
pub fn note_users(users: &mut Users, name: &str, choices: &[Choice]) {
    for choice in choices {
        if let Outcome::Found(found) | Outcome::ShellFits(_, Some(found)) = &choice.outcome {
            let names = users.entry((choice.language, found.id())).or_default();
            if !names.iter().any(|known| known == name) {
                names.push(name.to_string());
            }
        }
    }
}

impl Languages {
    /// The version of each language the login shell runs, when it's one Vixen found.
    pub fn in_login_shell(&self, env: &[(String, String)]) -> Vec<Found> {
        let found = self.found(env);
        let real = |path: &Path| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let on_path = |language: Language| crate::agents::shell_env::find_executable(language.program(), env, &[]).map(|program| real(&program));
        let running: Vec<_> = Language::ALL.into_iter().filter_map(|language| Some((language, on_path(language)?))).collect();
        found.into_iter().filter(|one| one.program().is_some_and(|program| running.contains(&(one.language, real(&program))))).collect()
    }

    /// Everything the Services view shows of languages.
    pub fn view(&self, env: &[(String, String)], users: &Users) -> LanguagesView {
        let found = self.found(env);
        let formulas = self.homebrew.formulas();
        let known = formulas.clone().unwrap_or_default();
        let languages = Language::ALL.into_iter().map(|language| {
            let versions: Vec<&Found> = found.iter().filter(|one| one.language == language).collect();
            let has =
                |line: &str, name: &str| versions.iter().any(|one| one.source == Source::Homebrew && (language.line(one.version) == line || one.formula.as_deref() == Some(name)));
            let mut available: Vec<_> = known.iter().filter(|formula| formula.language == language && !formula.dropped && !has(&formula.line(), &formula.name)).collect();
            available.sort_by_key(|formula| std::cmp::Reverse(formula.version));
            LanguageView {
                id: language.id().into(),
                name: language.name().into(),
                versions: versions.iter().map(|one| self.version_view(one, formulas.as_deref(), users)).collect(),
                available: available
                    .into_iter()
                    .map(|formula| AvailableView {
                        line: formula.line(),
                        version: formula.version.to_string(),
                        drops_on: formula.drops_on.clone(),
                        job: self.homebrew.job(language, &formula.line()),
                    })
                    .collect(),
            }
        });
        LanguagesView { homebrew: self.has_homebrew(), listed: formulas.is_some(), languages: languages.collect() }
    }

    fn version_view(&self, found: &Found, formulas: Option<&[super::homebrew::Formula]>, users: &Users) -> VersionView {
        let line = found.language.line(found.version);
        let managed = found.source == Source::Homebrew;
        let formula = formulas.unwrap_or_default().iter().find(|formula| managed && found.formula.as_deref() == Some(&formula.name));
        let newer = formula.filter(|formula| !formula.dropped && formula.version > found.version);
        VersionView {
            id: found.id(),
            version: found.shown(),
            source: found.source.name().into(),
            path: found.path.display().to_string(),
            managed,
            update: newer.map(|formula| formula.version.to_string()),
            moves_to: newer.map(super::homebrew::Formula::line).filter(|to| *to != line),
            dropped: managed && formulas.is_some() && formula.is_none_or(|formula| formula.dropped),
            drops_on: formula.and_then(|formula| formula.drops_on.clone()),
            used_by: users.get(&(found.language, found.id())).cloned().unwrap_or_default(),
            job: managed.then(|| self.homebrew.job(found.language, &line)).flatten(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::homebrew::tests::fake_homebrew;
    use super::super::tests::{Mac, picks};
    use super::*;

    #[tokio::test]
    async fn lists_what_is_here_with_its_updates_and_users_and_what_homebrew_has_besides() {
        let mac = Mac::new("view");
        fake_homebrew(&mac);
        mac.brew("node", "25.9.0", Language::Node);
        mac.brew("node@20", "20.20.2", Language::Node);
        mac.brew("php@8.3", "8.3.1", Language::Php);
        mac.program("home/.nvm/versions/node/v22.14.0/bin", "node", "");
        let languages = mac.languages();
        let before = languages.view(&mac.env(), &Users::new());
        assert!(before.homebrew && !before.listed && before.languages.iter().all(|language| language.available.is_empty()));

        languages.refresh_formulas(false).await.unwrap();
        let mut users = Users::new();
        note_users(&mut users, "Shop", &languages.choices(&picks(&[("node", "nvm:22.14.0")]), &mac.project(&[]), &mac.env()));
        let view = languages.view(&mac.env(), &users);
        let node = view.languages.iter().find(|language| language.id == "node").unwrap();
        let shown: Vec<_> = node.versions.iter().map(|one| (one.id.as_str(), one.managed, one.update.as_deref(), one.moves_to.as_deref(), one.dropped)).collect();
        assert_eq!(shown, [("homebrew:25", true, Some("26.1.0"), Some("26"), false), ("nvm:22.14.0", false, None, None, false), ("homebrew:20", true, None, None, true)]);
        assert_eq!(node.versions[1].used_by, ["Shop"]);
        assert_eq!(node.available.iter().map(|one| one.line.as_str()).collect::<Vec<_>>(), ["22"], "26 comes with an update, 20 is gone from Homebrew");
        let php = view.languages.iter().find(|language| language.id == "php").unwrap();
        assert_eq!((php.versions[0].update.as_deref(), php.versions[0].moves_to.as_deref(), php.versions[0].drops_on.as_deref()), (Some("8.3.20"), None, Some("2028-12-31")));
    }

    #[test]
    fn a_version_the_login_shell_runs_is_known() {
        let mac = Mac::new("in-shell");
        mac.brew("go", "1.27.1", Language::Go);
        mac.brew("go@1.25", "1.25.1", Language::Go);
        std::fs::create_dir_all(mac.folder.path().join("shell/bin")).unwrap();
        std::os::unix::fs::symlink(mac.folder.path().join("brew/opt/go/bin/go"), mac.folder.path().join("shell/bin/go")).unwrap();
        assert_eq!(mac.languages().in_login_shell(&mac.env()).iter().map(Found::id).collect::<Vec<_>>(), ["homebrew:1.27"]);
    }
}
