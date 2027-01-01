//! Finds the versions of each language on this Mac, whoever installed them. It only looks:
//! at folder names and links, running nothing, so a slow or broken install can't hold it up.

use super::Language;
use super::versions::Version;
use std::collections::HashSet;
use std::path::{Path, PathBuf};

/// Above any patch a language gets to.
const UNKNOWN_PATCH: u32 = 999;

/// Where things are on this Mac; tests point it at a folder of their own.
#[derive(Debug, Clone)]
pub struct Places {
    pub home: PathBuf,
    /// Homebrew's prefix, such as `/opt/homebrew`.
    pub brew: PathBuf,
    /// The root of the disk, for what macOS and installers put there.
    pub root: PathBuf,
}

/// Who installed a version.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Source {
    /// The only one Vixen installs, updates and removes versions of.
    Homebrew,
    Herd,
    Nvm,
    Fnm,
    Volta,
    Asdf,
    Mise,
    Rbenv,
    Pyenv,
    Uv,
    /// macOS itself, or an installer that puts it in a system folder.
    System,
}

impl Source {
    const ALL: [Self; 11] = [Self::Homebrew, Self::Herd, Self::Nvm, Self::Fnm, Self::Volta, Self::Asdf, Self::Mise, Self::Rbenv, Self::Pyenv, Self::Uv, Self::System];

    /// How a saved pick names it.
    pub fn id(self) -> &'static str {
        match self {
            Self::Homebrew => "homebrew",
            Self::Herd => "herd",
            Self::Nvm => "nvm",
            Self::Fnm => "fnm",
            Self::Volta => "volta",
            Self::Asdf => "asdf",
            Self::Mise => "mise",
            Self::Rbenv => "rbenv",
            Self::Pyenv => "pyenv",
            Self::Uv => "uv",
            Self::System => "system",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|source| source.id() == id)
    }

    /// What the user calls it.
    pub fn name(self) -> &'static str {
        match self {
            Self::Homebrew => "Homebrew",
            Self::Herd => "Herd",
            Self::Volta => "Volta",
            Self::System => "macOS",
            other => other.id(),
        }
    }
}

/// How a version's programs get on the PATH.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Programs {
    /// Folders that hold this version's programs and little else.
    Folders(Vec<PathBuf>),
    /// Programs by the name to give them, where they have another name or share their folder
    /// with everything else on the system: Vixen makes a folder with only these.
    Named(Vec<(&'static str, PathBuf)>),
}

/// A version of a language on this Mac.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub language: Language,
    pub version: Version,
    pub source: Source,
    /// The folder or program to show as where it is.
    pub path: PathBuf,
    /// Homebrew's name for it, such as `php@8.3`.
    pub formula: Option<String>,
    pub programs: Programs,
}

impl Found {
    /// What a project's settings save for it. Homebrew and Herd keep one release of each line
    /// and replace it as they update, so a pick of theirs is a line: `homebrew:8.3`.
    pub fn id(&self) -> String {
        let version = match self.source {
            Source::Homebrew => self.language.line(self.version),
            // The line alone for Herd's PHP.
            _ => self.shown(),
        };
        format!("{}:{version}", self.source.id())
    }

    /// Its version as people write it. Herd's file names only tell the line.
    pub fn shown(&self) -> String {
        if self.line_only() { self.language.line(self.version) } else { self.version.to_string() }
    }

    /// Whether only the line is known, as for Herd's `php83` and the system's own.
    fn line_only(&self) -> bool {
        matches!(self.programs, Programs::Named(_))
    }

    /// The version to hold against what a project asks for: the newest of its line when its
    /// patch isn't known, as what comes with an app that updates itself nearly is.
    pub fn to_fit(&self) -> Version {
        let [major, minor, patch] = self.version.0;
        Version([major, minor, if self.line_only() { UNKNOWN_PATCH } else { patch }])
    }

    /// The language's own program.
    pub fn program(&self) -> Option<PathBuf> {
        let name = self.language.program();
        match &self.programs {
            Programs::Folders(folders) => folders.iter().map(|folder| folder.join(name)).find(|program| program.exists()),
            Programs::Named(programs) => programs.iter().find(|(known, _)| *known == name).map(|(_, program)| program.clone()),
        }
    }
}

/// Every version on this Mac, newest first; Homebrew's first of two that are the same. `env`
/// is the login shell's environment, which may say where a version manager keeps its versions.
pub fn all(places: &Places, env: &[(String, String)]) -> Vec<Found> {
    let mut found = Vec::new();
    for language in Language::ALL {
        found.extend(homebrew(places, language));
    }
    let variable = |key: &str| env.iter().find(|(known, value)| known == key && !value.is_empty()).map(|(_, value)| PathBuf::from(value));
    let folder = |key: &str, usual: &str| variable(key).unwrap_or_else(|| places.home.join(usual));
    let herd = places.home.join("Library/Application Support/Herd");
    found.extend(herd_php(&herd.join("bin")));

    let mut kept = |source, language, versions: PathBuf, inside: &'static [&'static str]| found.extend(version_folders(source, language, &versions, inside));
    // Before nvm's own: inside Herd, NVM_DIR names this same folder.
    kept(Source::Herd, Language::Node, herd.join("config/nvm/versions/node"), &["bin"]);
    kept(Source::Nvm, Language::Node, folder("NVM_DIR", ".nvm").join("versions/node"), &["bin"]);
    for fnm in [folder("FNM_DIR", ".local/share/fnm"), places.home.join("Library/Application Support/fnm"), places.home.join(".fnm")] {
        kept(Source::Fnm, Language::Node, fnm.join("node-versions"), &["installation/bin"]);
    }
    kept(Source::Volta, Language::Node, folder("VOLTA_HOME", ".volta").join("tools/image/node"), &["bin"]);
    for (source, installs) in [(Source::Asdf, folder("ASDF_DATA_DIR", ".asdf")), (Source::Mise, folder("MISE_DATA_DIR", ".local/share/mise"))] {
        let installs = installs.join("installs");
        for (name, language) in [
            ("php", Language::Php),
            ("nodejs", Language::Node),
            ("node", Language::Node),
            ("python", Language::Python),
            ("ruby", Language::Ruby),
            ("golang", Language::Go),
            ("go", Language::Go),
        ] {
            kept(source, language, installs.join(name), &["bin", "go/bin"]);
        }
    }
    kept(Source::Rbenv, Language::Ruby, folder("RBENV_ROOT", ".rbenv").join("versions"), &["bin"]);
    kept(Source::Pyenv, Language::Python, folder("PYENV_ROOT", ".pyenv").join("versions"), &["bin"]);
    kept(Source::Uv, Language::Python, folder("UV_PYTHON_INSTALL_DIR", ".local/share/uv/python"), &["bin"]);
    kept(Source::System, Language::Python, places.root.join("Library/Frameworks/Python.framework/Versions"), &["bin"]);
    found.extend(system(places));

    let mut seen = HashSet::new();
    found.retain(|one| one.program().is_some_and(|program| seen.insert((one.language, std::fs::canonicalize(&program).unwrap_or(program)))));
    found.sort_by_key(|one| std::cmp::Reverse(one.version));
    found
}

/// The folders of `folder`, by name; links, which name another version there, are left out.
fn folders_in(folder: &Path) -> Vec<(String, PathBuf)> {
    let entries = std::fs::read_dir(folder).into_iter().flatten().flatten();
    let mut folders: Vec<(String, PathBuf)> =
        entries.filter(|entry| entry.file_type().is_ok_and(|kind| kind.is_dir())).map(|entry| (entry.file_name().to_string_lossy().into_owned(), entry.path())).collect();
    folders.sort();
    folders
}

/// Homebrew's versions, by what `opt` links to: that link stays as a formula is updated. One
/// formula can have several names there, such as `node` and `node@26`.
fn homebrew(places: &Places, language: Language) -> Vec<Found> {
    let opt = places.brew.join("opt");
    let formula = language.formula();
    let names = std::fs::read_dir(&opt).into_iter().flatten().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned());
    let mut found: Vec<Found> = names
        .filter(|name| name == formula || name.strip_prefix(formula).is_some_and(|rest| rest.starts_with('@')))
        .filter_map(|name| {
            // `Cellar/php@8.3/8.3.14`: the formula's real name, and its version.
            let keg = std::fs::canonicalize(opt.join(&name)).ok()?;
            let (version, _) = Version::read(&keg.file_name()?.to_string_lossy())?;
            let formula = keg.parent()?.file_name()?.to_string_lossy().into_owned();
            // By the formula's own link, which is there as long as it's installed.
            let path = if opt.join(&formula).exists() { opt.join(&formula) } else { opt.join(&name) };
            let folders = match language {
                // `bin` only has `python3.12`; the plain names are beside it.
                Language::Python => vec![path.join("libexec/bin"), path.join("bin")],
                Language::Php => vec![path.join("bin"), path.join("sbin")],
                // Commands that gems install go to a folder of the line's own.
                Language::Ruby => vec![path.join("bin"), places.brew.join("lib/ruby/gems").join(format!("{}.0", language.line(version))).join("bin")],
                Language::Node | Language::Go => vec![path.join("bin")],
            };
            Some(Found { language, version, source: Source::Homebrew, path, formula: Some(formula), programs: Programs::Folders(folders) })
        })
        .filter(|found| found.program().is_some())
        .collect();
    found.sort_by(|a, b| a.formula.cmp(&b.formula));
    found.dedup_by(|a, b| a.formula == b.formula);
    found
}

/// Herd's PHP, one program per line: `php83`.
fn herd_php(bin: &Path) -> Vec<Found> {
    let names = std::fs::read_dir(bin).into_iter().flatten().flatten().map(|entry| entry.file_name().to_string_lossy().into_owned());
    names
        .filter_map(|name| {
            let digits = name.strip_prefix("php").filter(|digits| digits.len() == 2 && digits.chars().all(|c| c.is_ascii_digit()))?;
            let (major, minor) = digits.split_at(1);
            let program = bin.join(&name);
            Some(Found {
                language: Language::Php,
                version: Version([major.parse().ok()?, minor.parse().ok()?, 0]),
                source: Source::Herd,
                path: program.clone(),
                formula: None,
                programs: Programs::Named(vec![("php", program)]),
            })
        })
        .collect()
}

/// Versions a version manager keeps in folders named after them, with their programs in the
/// first of `inside` that has any.
fn version_folders(source: Source, language: Language, versions: &Path, inside: &[&str]) -> Vec<Found> {
    folders_in(versions)
        .into_iter()
        .filter_map(|(name, path)| {
            // uv's are named `cpython-3.14.0-macos-aarch64-none`.
            let name = if source == Source::Uv { name.strip_prefix("cpython-")?.split('-').next()? } else { &name };
            let (version, _) = Version::read(name)?;
            let bin = inside.iter().map(|folder| path.join(folder)).find(|bin| bin.join(language.program()).exists())?;
            Some(Found { language, version, source, path, formula: None, programs: Programs::Folders(vec![bin]) })
        })
        .collect()
}

/// What macOS and Apple's command line tools bring, and Go's own installer. Their programs are
/// among the system's, so only the language's own are taken from there.
fn system(places: &Places) -> Vec<Found> {
    let usr = places.root.join("usr/bin");
    let named = |language, version, path: PathBuf, names: &[&'static str]| Found {
        language,
        version,
        source: Source::System,
        path,
        formula: None,
        programs: Programs::Named(names.iter().map(|name| (*name, usr.join(name))).filter(|(_, program)| program.exists()).collect()),
    };
    let mut found = Vec::new();
    let ruby = places.root.join("System/Library/Frameworks/Ruby.framework/Versions");
    if let Some((_, (version, _))) = folders_in(&ruby).into_iter().filter_map(|(name, path)| Some((path, Version::read(&name)?))).next_back() {
        found.push(named(Language::Ruby, version, usr.join("ruby"), &["ruby", "gem", "bundle", "bundler", "irb", "rake", "erb"]));
    }
    // `/usr/bin/python3` is there without the tools too, and then asks to install them.
    let tools = places.root.join("Library/Developer/CommandLineTools/Library/Frameworks/Python3.framework/Versions");
    if let Some((_, (version, _))) = folders_in(&tools).into_iter().filter_map(|(name, path)| Some((path, Version::read(&name)?))).next_back() {
        let mut python = named(Language::Python, version, usr.join("python3"), &["python3", "pip3"]);
        if let Programs::Named(programs) = &mut python.programs {
            programs.push(("python", usr.join("python3")));
        }
        found.push(python);
    }
    let go = places.root.join("usr/local/go");
    if let Some((version, _)) = std::fs::read_to_string(go.join("VERSION")).ok().and_then(|text| Version::read(text.lines().next()?.strip_prefix("go")?)) {
        found.push(Found { language: Language::Go, version, source: Source::System, path: go.clone(), formula: None, programs: Programs::Folders(vec![go.join("bin")]) });
    }
    found
}

#[cfg(test)]
mod tests {
    use super::super::tests::Mac;
    use super::*;

    fn ids(found: &[Found], language: Language) -> Vec<String> {
        found.iter().filter(|one| one.language == language).map(Found::id).collect()
    }

    #[test]
    fn finds_every_tools_versions_newest_first_and_runs_none_of_them() {
        let mac = Mac::new("found");
        mac.brew("php@8.3", "8.3.14_1", Language::Php);
        mac.brew("python@3.13", "3.13.2", Language::Python);
        let bin = |path: &str, name: &str| mac.program(path, name, "touch \"$0.ran\"");
        bin("home/Library/Application Support/Herd/bin", "php84");
        bin("home/Library/Application Support/Herd/bin", "php84-fpm");
        bin("home/Library/Application Support/Herd/config/nvm/versions/node/v22.14.0/bin", "node");
        bin("home/.nvm/versions/node/v20.11.0/bin", "node");
        bin("home/.local/share/fnm/node-versions/v18.20.8/installation/bin", "node");
        bin("home/.volta/tools/image/node/24.1.0/bin", "node");
        bin("home/.asdf/installs/golang/1.25.1/go/bin", "go");
        bin("home/.local/share/mise/installs/ruby/3.4.1/bin", "ruby");
        bin("home/.rbenv/versions/3.3.0/bin", "ruby");
        bin("home/.pyenv/versions/3.12.4/bin", "python3");
        bin("home/.pyenv/versions/my-venv/bin", "python3");
        bin("home/.local/share/uv/python/cpython-3.14.0-macos-aarch64-none/bin", "python3");
        bin("usr/local/go/bin", "go");
        mac.folder.write("usr/local/go/VERSION", "go1.24.2\ntime 2025\n");
        // Names for a version that's there already.
        std::os::unix::fs::symlink("3.4.1", mac.folder.path().join("home/.local/share/mise/installs/ruby/latest")).unwrap();

        let found = all(&mac.places(), &[]);
        assert_eq!(ids(&found, Language::Php), ["herd:8.4", "homebrew:8.3"]);
        assert_eq!(ids(&found, Language::Node), ["volta:24.1.0", "herd:22.14.0", "nvm:20.11.0", "fnm:18.20.8"]);
        assert_eq!(ids(&found, Language::Python), ["uv:3.14.0", "homebrew:3.13", "pyenv:3.12.4"]);
        assert_eq!(ids(&found, Language::Ruby), ["mise:3.4.1", "rbenv:3.3.0"]);
        assert_eq!(ids(&found, Language::Go), ["asdf:1.25.1", "system:1.24.2"]);
        let ran = std::process::Command::new("find").arg(mac.folder.path()).args(["-name", "*.ran"]).output().unwrap();
        assert!(ran.stdout.is_empty(), "nothing was run");
    }

    #[test]
    fn one_formula_with_two_names_is_one_version_under_its_own_name() {
        let mac = Mac::new("aliases");
        mac.brew("node", "26.15.0", Language::Node);
        std::os::unix::fs::symlink("../Cellar/node/26.15.0", mac.folder.path().join("brew/opt/node@26")).unwrap();
        mac.brew("node@22", "22.14.0", Language::Node);
        let found = all(&mac.places(), &[]);
        assert_eq!(ids(&found, Language::Node), ["homebrew:26", "homebrew:22"]);
        assert_eq!(found[0].formula.as_deref(), Some("node"));
        assert!(found[0].path.ends_with("opt/node"), "a path that stays as Homebrew updates it: {:?}", found[0].path);
    }

    #[test]
    fn a_version_manager_may_keep_its_versions_elsewhere() {
        let mac = Mac::new("elsewhere");
        mac.program("custom/versions/node/v22.1.0/bin", "node", "");
        let env = [("NVM_DIR".to_string(), mac.folder.path().join("custom").display().to_string())];
        assert_eq!(ids(&all(&mac.places(), &env), Language::Node), ["nvm:22.1.0"]);
        assert!(all(&mac.places(), &[]).is_empty());
    }

    #[test]
    fn a_half_made_install_is_not_a_version() {
        let mac = Mac::new("half");
        mac.folder.write("brew/Cellar/node@22/22.1.0/README.md", "");
        std::fs::create_dir_all(mac.folder.path().join("brew/opt")).unwrap();
        std::os::unix::fs::symlink("../Cellar/node@22/22.1.0", mac.folder.path().join("brew/opt/node@22")).unwrap();
        mac.folder.write("home/.nvm/versions/node/v20.0.0/README.md", "");
        assert!(all(&mac.places(), &[]).is_empty());
    }

    #[test]
    fn of_macos_only_the_languages_own_programs_are_taken() {
        let mac = Mac::new("system");
        for name in ["ruby", "gem", "git", "python3"] {
            mac.program("usr/bin", name, "");
        }
        assert!(all(&mac.places(), &[]).is_empty(), "python3 without the command line tools only asks to install them");
        mac.folder.write("System/Library/Frameworks/Ruby.framework/Versions/2.6/x", "");
        mac.folder.write("Library/Developer/CommandLineTools/Library/Frameworks/Python3.framework/Versions/3.9/x", "");
        let found = all(&mac.places(), &[]);
        assert_eq!(ids(&found, Language::Python), ["system:3.9"]);
        let Programs::Named(programs) = &found.iter().find(|one| one.language == Language::Ruby).unwrap().programs else { panic!("not the whole of /usr/bin") };
        assert_eq!(programs.iter().map(|(name, _)| *name).collect::<Vec<_>>(), ["ruby", "gem"]);
    }
}
