//! Which version of each language a project asks for, read from the files at its top: a version
//! manager's own file first, as those name one version, then what its package file allows.

use super::Language;
use super::versions::{Dialect, Version, Wanted};
use std::path::Path;

/// The biggest file looked into: these are all small, and one that isn't is something else.
const MAX_FILE: u64 = 1024 * 1024;

/// What a project asks for, and where it says so.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    /// The file it's in, as `.nvmrc`.
    pub file: &'static str,
    /// What it says there, as `^8.2`.
    pub text: String,
    /// What that means; None when Vixen can't read it.
    pub wanted: Option<Wanted>,
}

impl Ask {
    fn pinned(file: &'static str, text: &str) -> Self {
        Self { file, text: text.trim().to_string(), wanted: Wanted::pinned(text) }
    }

    fn ranges(file: &'static str, text: &str, dialect: Dialect) -> Self {
        Self { file, text: text.trim().to_string(), wanted: Wanted::ranges(text, dialect) }
    }
}

/// What the project in `folder` asks for of `language`, if it does.
pub fn asked(language: Language, folder: &Path) -> Option<Ask> {
    let text = |file: &str| read(folder, file);
    // The first line that says something: these files may hold comments.
    let line =
        |file: &'static str| text(file)?.lines().map(|line| line.split('#').next().unwrap_or_default().trim()).find(|line| !line.is_empty()).map(|line| Ask::pinned(file, line));
    let own = match language {
        Language::Node => line(".nvmrc").or_else(|| line(".node-version")),
        Language::Python => line(".python-version"),
        Language::Ruby => line(".ruby-version"),
        Language::Php | Language::Go => None,
    };
    own.or_else(|| tool_versions(language, &text(".tool-versions")?)).or_else(|| mise(language, folder)).or_else(|| match language {
        Language::Php => composer(&text("composer.json")?),
        Language::Node => package_json(&text("package.json")?),
        Language::Python => pyproject(&text("pyproject.toml")?),
        Language::Ruby => gemfile(&text("Gemfile")?),
        Language::Go => go_mod(&text("go.mod")?),
    })
}

/// The text of `file` in `folder`; None when it isn't a small file there.
fn read(folder: &Path, file: &str) -> Option<String> {
    let path = folder.join(file);
    let about = path.metadata().ok()?;
    (about.is_file() && about.len() <= MAX_FILE).then(|| std::fs::read_to_string(&path).ok()).flatten()
}

/// What asdf and mise call a language.
fn tool_names(language: Language) -> &'static [&'static str] {
    match language {
        Language::Php => &["php"],
        Language::Node => &["nodejs", "node"],
        Language::Python => &["python"],
        Language::Ruby => &["ruby"],
        Language::Go => &["golang", "go"],
    }
}

/// `nodejs 22.14.0` in `.tool-versions`; the first of several counts.
fn tool_versions(language: Language, text: &str) -> Option<Ask> {
    text.lines().find_map(|line| {
        let mut words = line.split('#').next()?.split_whitespace();
        let name = words.next()?;
        tool_names(language).contains(&name).then(|| words.next().map(|version| Ask::pinned(".tool-versions", version))).flatten()
    })
}

/// `node = "22"` under `[tools]` in mise's file, or `{ version = "22" }`, or a list.
fn mise(language: Language, folder: &Path) -> Option<Ask> {
    ["mise.toml", ".mise.toml", ".config/mise.toml", ".config/mise/config.toml"].into_iter().find_map(|file| {
        let config: toml::Table = read(folder, file)?.parse().ok()?;
        let tools = config.get("tools")?;
        let tool = tool_names(language).iter().find_map(|name| tools.get(name))?;
        let first = tool.as_array().map_or(Some(tool), |several| several.first())?;
        let version = first.get("version").unwrap_or(first);
        let version = version.as_str().map(str::to_string).or_else(|| version.as_integer().map(|n| n.to_string())).or_else(|| version.as_float().map(|n| n.to_string()))?;
        Some(Ask::pinned(file, &version))
    })
}

/// The platform Composer is told to install for, else what the project requires.
fn composer(text: &str) -> Option<Ask> {
    let json: serde_json::Value = serde_json::from_str(text).ok()?;
    if let Some(platform) = json["config"]["platform"]["php"].as_str() {
        return Some(Ask::pinned("composer.json", platform));
    }
    json["require"]["php"].as_str().map(|required| Ask::ranges("composer.json", required, Dialect::Other))
}

/// The version Volta pins, else what `engines` takes.
fn package_json(text: &str) -> Option<Ask> {
    let json: serde_json::Value = serde_json::from_str(text).ok()?;
    if let Some(pinned) = json["volta"]["node"].as_str() {
        return Some(Ask::pinned("package.json", pinned));
    }
    json["engines"]["node"].as_str().map(|engine| Ask::ranges("package.json", engine, Dialect::Npm))
}

/// `requires-python`, or the `python` Poetry depends on.
fn pyproject(text: &str) -> Option<Ask> {
    let toml: toml::Table = text.parse().ok()?;
    if let Some(required) = toml.get("project").and_then(|project| project.get("requires-python")?.as_str()) {
        return Some(Ask::ranges("pyproject.toml", required, Dialect::Other));
    }
    let poetry = toml.get("tool")?.get("poetry")?.get("dependencies")?.get("python")?.as_str()?;
    Some(Ask::ranges("pyproject.toml", poetry, Dialect::Npm))
}

/// `ruby "3.3.0"` or `ruby ">= 3.1", "< 3.4"`. One that reads another file asks for nothing
/// here: that file was looked at already.
fn gemfile(text: &str) -> Option<Ask> {
    let line = text.lines().map(str::trim).find_map(|line| line.strip_prefix("ruby").filter(|rest| rest.starts_with([' ', '('])))?;
    let line = line.split('#').next()?.trim().trim_start_matches('(').trim();
    let mut required = Vec::new();
    // Up to the first argument that isn't a quoted version, such as `engine: "jruby"`.
    for argument in line.trim_end_matches(')').split(',').map(str::trim) {
        let quoted = argument.strip_prefix(['"', '\'']).and_then(|rest| rest.strip_suffix(['"', '\'']));
        let Some(quoted) = quoted else { break };
        required.push(quoted);
    }
    (!required.is_empty()).then(|| Ask::ranges("Gemfile", &required.join(", "), Dialect::Other))
}

/// The `go` line, which is the oldest Go the module takes.
fn go_mod(text: &str) -> Option<Ask> {
    let version = text.lines().find_map(|line| line.split("//").next()?.trim().strip_prefix("go ")).map(str::trim)?;
    Some(Ask { file: "go.mod", text: version.to_string(), wanted: Version::read(version).map(|(version, _)| Wanted::at_least(version)) })
}

#[cfg(test)]
mod tests {
    use super::super::tests::TempFolder;
    use super::*;

    fn with(files: &[(&str, &str)]) -> TempFolder {
        let folder = TempFolder::new("asked");
        for (file, text) in files {
            folder.write(file, text);
        }
        folder
    }

    /// The file and text of what's asked, when Vixen can read it.
    fn ask(language: Language, files: &[(&str, &str)]) -> Option<(&'static str, String)> {
        let folder = with(files);
        asked(language, folder.path()).filter(|ask| ask.wanted.is_some()).map(|ask| (ask.file, ask.text))
    }

    #[test]
    fn each_language_is_asked_for_in_its_own_files() {
        let found = |language, file: &'static str, content: &str, text: &str| assert_eq!(ask(language, &[(file, content)]), Some((file, text.to_string())), "{file}: {content}");
        found(Language::Php, "composer.json", r#"{"require": {"php": "^8.2"}}"#, "^8.2");
        found(Language::Php, "composer.json", r#"{"require": {"php": "^8.2"}, "config": {"platform": {"php": "8.2.10"}}}"#, "8.2.10");
        found(Language::Node, ".nvmrc", "# what we deploy\nv22.14.0\n", "v22.14.0");
        found(Language::Node, ".node-version", "20\n", "20");
        found(Language::Node, "package.json", r#"{"engines": {"node": ">=18 <23"}}"#, ">=18 <23");
        found(Language::Python, ".python-version", "3.12\n3.11\n", "3.12");
        found(Language::Python, "pyproject.toml", "[project]\nrequires-python = \">=3.9,<3.13\"\n", ">=3.9,<3.13");
        found(Language::Python, "pyproject.toml", "[tool.poetry.dependencies]\npython = \"^3.10\"\n", "^3.10");
        found(Language::Ruby, ".ruby-version", "ruby-3.3.0", "ruby-3.3.0");
        found(Language::Ruby, "Gemfile", "source 'x'\nruby '>= 3.1', '< 3.4' # soon\n", ">= 3.1, < 3.4");
        found(Language::Go, "go.mod", "module shop\n\ngo 1.24.2 // at least\n\ntoolchain go1.25.1\n", "1.24.2");
        found(Language::Go, ".tool-versions", "nodejs 22.1.0\ngolang 1.25.1 1.24\n", "1.25.1");
        found(Language::Php, "mise.toml", "[tools]\nphp = { version = \"8.3\" }\n", "8.3");
        found(Language::Node, ".mise.toml", "[tools]\nnode = [\"22\", \"20\"]\n", "22");
    }

    #[test]
    fn a_version_managers_file_goes_before_the_package_file() {
        let files = [("package.json", r#"{"engines": {"node": ">=18"}}"#), (".tool-versions", "nodejs 20.1.0"), (".nvmrc", "22")];
        assert_eq!(ask(Language::Node, &files), Some((".nvmrc", "22".into())));
        assert_eq!(ask(Language::Node, &files[..2]), Some((".tool-versions", "20.1.0".into())));
    }

    #[test]
    fn a_project_that_says_nothing_asks_for_nothing() {
        let files = [
            ("composer.json", "{}"),
            ("package.json", r#"{"name": "shop"}"#),
            ("Gemfile", "ruby file: \".ruby-version\"\ngem \"ruby-lsp\"\n"),
            ("go.mod", "module shop\n"),
            ("pyproject.toml", "[project]\n"),
        ];
        let folder = with(&files);
        for language in Language::ALL {
            assert_eq!(asked(language, folder.path()), None, "{language:?}");
        }
    }

    #[test]
    fn what_cant_be_read_is_told_and_broken_files_are_left_alone() {
        let folder = with(&[(".python-version", "pypy3.10"), ("composer.json", "{not json"), ("mise.toml", "= = =")]);
        let python = asked(Language::Python, folder.path()).unwrap();
        assert_eq!((python.file, python.text.as_str(), python.wanted), (".python-version", "pypy3.10", None));
        assert_eq!(asked(Language::Php, folder.path()), None);
    }
}
