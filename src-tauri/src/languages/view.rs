//! What the screen shows of languages: the versions on this Mac and in Homebrew, and what each
//! project runs with.

use super::homebrew::LanguageJob;
use super::versions::Fit;
use super::{Choice, Found, Language, Languages, Outcome, Picks, Source};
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

/// What a project runs with of one language, for its settings.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct ProjectLanguage {
    pub id: String,
    pub name: String,
    pub asked: Option<AskedView>,
    /// What the user picked; None follows what the project asks for.
    pub pick: Option<String>,
    pub state: ProjectLanguageState,
    /// The version it runs with, when Vixen knows.
    pub version: Option<String>,
    /// The versions to pick from.
    pub options: Vec<PickView>,
    /// The line to install when what's asked or picked isn't here.
    pub install: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
pub struct AskedView {
    /// The file that asks, as `.nvmrc`.
    pub file: String,
    pub text: String,
    /// Vixen knows what it means.
    pub understood: bool,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
pub struct PickView {
    pub id: String,
    /// `22.14.0 from nvm`.
    pub label: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum ProjectLanguageState {
    /// The login shell's, as nothing asks for another.
    Shell,
    /// The login shell's, which is one the project takes.
    ShellFits,
    /// A version of its own.
    Own,
    /// None here fits what it asks for, so the login shell's.
    NoneFits,
    /// The one picked is gone, so nothing runs.
    Gone,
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

    /// What the project in `folder` runs with, for its settings. Asks Homebrew for its list when
    /// something is missing, to offer it.
    pub async fn project_view(&self, picks: &Picks, folder: &Path, env: &[(String, String)]) -> Vec<ProjectLanguage> {
        let choices = self.choices(picks, folder, env);
        let missing = choices.iter().any(|choice| matches!(choice.outcome, Outcome::NoneFits | Outcome::Gone(_)));
        if missing && self.has_homebrew() && self.homebrew.formulas().is_none() {
            // Without the list there's nothing to offer; what is missing is still said.
            let _ = self.refresh_formulas(false).await;
        }
        let found = self.found(env);
        choices.iter().map(|choice| self.project_language(choice, picks, &found)).collect()
    }

    fn project_language(&self, choice: &Choice, picks: &Picks, found: &[Found]) -> ProjectLanguage {
        let language = choice.language;
        let label = |one: &Found| format!("{} from {}", one.shown(), one.source.name());
        let (state, version) = match &choice.outcome {
            Outcome::AsShell => (ProjectLanguageState::Shell, None),
            Outcome::ShellFits(version, one) => (ProjectLanguageState::ShellFits, Some(one.as_ref().map_or_else(|| version.clone(), Found::shown))),
            Outcome::Found(one) => (ProjectLanguageState::Own, Some(label(one))),
            Outcome::NoneFits => (ProjectLanguageState::NoneFits, None),
            Outcome::Gone(_) => (ProjectLanguageState::Gone, None),
        };
        let mut options: Vec<PickView> = found.iter().filter(|one| one.language == language).map(|one| PickView { id: one.id(), label: label(one) }).collect();
        if let Outcome::Gone(pick) = &choice.outcome {
            // Kept in the menu, so saving the rest of the settings doesn't change it.
            let (source, version) = pick.split_once(':').unwrap_or(("", pick));
            let known = Source::from_id(source).map(Source::name);
            let from = known.unwrap_or(source);
            options.insert(0, PickView { id: pick.clone(), label: format!("{version} from {from} (missing)") });
        }
        ProjectLanguage {
            id: language.id().into(),
            name: language.name().into(),
            asked: choice.asked.as_ref().map(|asked| AskedView { file: asked.file.into(), text: asked.text.clone(), understood: asked.wanted.is_some() }),
            pick: picks.get(language.id()).cloned(),
            state,
            version,
            options,
            install: self.to_install(choice),
        }
    }

    /// The line of Homebrew's that gives a project what it misses: the one picked, or the newest
    /// that fits what it asks for.
    fn to_install(&self, choice: &Choice) -> Option<String> {
        let formulas = self.homebrew.formulas()?;
        let offered = formulas.iter().filter(|formula| formula.language == choice.language && !formula.dropped);
        match (&choice.outcome, &choice.asked) {
            (Outcome::Gone(pick), _) => {
                let line = pick.strip_prefix("homebrew:")?;
                offered.map(super::homebrew::Formula::line).find(|offered| offered == line)
            }
            (Outcome::NoneFits, Some(asked)) => {
                let wanted = asked.wanted.as_ref()?;
                let fit = |formula: &super::homebrew::Formula| -> Option<Fit> { wanted.fit(formula.version, choice.language.line_parts()) };
                offered.filter_map(|formula| Some((fit(formula)?, formula))).max_by_key(|(fit, formula)| (*fit, formula.version)).map(|(_, formula)| formula.line())
            }
            _ => None,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::AS_SHELL;
    use super::super::homebrew::tests::fake_homebrew;
    use super::super::tests::{Mac, picks};
    use super::*;

    fn of(view: &[ProjectLanguage], id: &str) -> ProjectLanguage {
        view.iter().find(|one| one.id == id).unwrap().clone()
    }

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

    #[tokio::test]
    async fn a_projects_settings_say_what_was_asked_what_runs_and_what_to_install() {
        let mac = Mac::new("project-view");
        fake_homebrew(&mac);
        mac.brew("php@8.3", "8.3.1", Language::Php);
        let languages = mac.languages();
        let folder = mac.project(&[(".nvmrc", "22.1.0"), ("composer.json", r#"{"require": {"php": "^8.2"}}"#), (".python-version", "pypy3.10")]);
        let view = languages.project_view(&Picks::new(), &folder, &mac.env()).await;
        let node = of(&view, "node");
        assert_eq!((node.state, node.install.as_deref()), (ProjectLanguageState::NoneFits, Some("22")));
        let php = of(&view, "php");
        assert_eq!((php.state, php.version.as_deref()), (ProjectLanguageState::Own, Some("8.3.1 from Homebrew")));
        assert_eq!(php.asked, Some(AskedView { file: "composer.json".into(), text: "^8.2".into(), understood: true }));
        let python = of(&view, "python");
        assert_eq!((python.state, python.asked.map(|asked| asked.understood)), (ProjectLanguageState::Shell, Some(false)));

        let view = languages.project_view(&picks(&[("node", "homebrew:20"), ("php", AS_SHELL)]), &folder, &mac.env()).await;
        let node = of(&view, "node");
        assert_eq!((node.state, node.install), (ProjectLanguageState::Gone, None), "Homebrew has no 20 any more");
        assert_eq!(node.options[0], PickView { id: "homebrew:20".into(), label: "20 from Homebrew (missing)".into() });
        assert_eq!(of(&view, "php").state, ProjectLanguageState::Shell);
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
