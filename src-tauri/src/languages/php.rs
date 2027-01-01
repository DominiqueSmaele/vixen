//! PHP's settings and extensions, for the versions Homebrew installed. They live in a folder of
//! Vixen's own per line, which PHP reads after its own files (`PHP_INI_SCAN_DIR`): nothing that
//! other tools share is changed, and only what Vixen runs on that version sees them.

use super::homebrew::{LanguageJob, TURN};
use super::{Found, Language, Languages, Source, set, shell};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Mutex;
use std::time::Duration;
use tokio::process::Command;

/// The settings that can be changed.
const LIMITS: [&str; 4] = ["memory_limit", "upload_max_filesize", "post_max_size", "max_execution_time"];
const SCAN_KEY: &str = "PHP_INI_SCAN_DIR";
/// Where extensions come from, as `pecl install` gets them.
pub(super) const PECL: &str = "https://pecl.php.net/get";
/// How long PHP may take to say what it has.
const ASK_TIMEOUT: Duration = Duration::from_secs(15);
const REASON_CHARS: usize = 300;
/// What PHP says of itself, after a marker, as warnings may come first.
const ASK: &str = r#"$limits = []; foreach (["memory_limit", "upload_max_filesize", "post_max_size"] as $key) { $limits[$key] = (string) ini_get($key); }
echo "\nvixen:", json_encode(["version" => PHP_VERSION, "loaded" => get_loaded_extensions(), "limits" => $limits]);"#;

/// An extension Vixen builds from PECL.
struct Extension {
    id: &'static str,
    name: &'static str,
    /// What loads it in an ini file.
    directive: &'static str,
    /// The Homebrew formulas it's built with, besides what every one needs.
    needs: &'static [&'static str],
}

const EXTENSIONS: [Extension; 4] = [
    Extension { id: "redis", name: "Redis", directive: "extension", needs: &[] },
    Extension { id: "xdebug", name: "Xdebug", directive: "zend_extension", needs: &[] },
    Extension { id: "imagick", name: "Imagick", directive: "extension", needs: &["pkgconf", "imagemagick"] },
    Extension { id: "pcov", name: "PCOV", directive: "extension", needs: &[] },
];

/// What the user changed for a line of PHP, saved as `settings.json` in its folder.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize, ts_rs::TS)]
#[ts(export)]
pub struct PhpSettings {
    /// By setting, as `memory_limit`; one that's left out keeps PHP's own value.
    #[serde(default)]
    pub limits: BTreeMap<String, String>,
    /// Xdebug on or off; None leaves it as PHP's own files have it.
    #[serde(default)]
    pub xdebug: Option<bool>,
}

/// A PHP version's settings and extensions, for its page.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct PhpView {
    pub version: String,
    pub settings: PhpSettings,
    /// What PHP's own files set, where that can be told.
    pub own: BTreeMap<String, String>,
    /// Those Vixen can add.
    pub extensions: Vec<ExtensionView>,
    /// Every extension that loads, Vixen's too.
    pub loaded: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
pub struct ExtensionView {
    pub id: String,
    pub name: String,
    pub state: ExtensionState,
    pub job: Option<LanguageJob>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, ts_rs::TS)]
#[serde(rename_all = "snake_case")]
pub enum ExtensionState {
    Missing,
    /// Vixen added it, so it can remove it.
    Added,
    /// PHP's own files load it.
    Own,
}

/// What PHP says it has without Vixen's folder.
#[derive(Deserialize)]
struct Said {
    version: String,
    loaded: Vec<String>,
    limits: BTreeMap<String, String>,
}

/// A folder to build in, gone when the build ends, however it ends.
struct BuildFolder(PathBuf);

impl BuildFolder {
    fn new() -> Result<Self, String> {
        let folder = std::env::temp_dir().join(format!("vixen-php-{}", crate::hub::random_token()));
        for part in ["download", "source"] {
            std::fs::create_dir_all(folder.join(part)).map_err(|e| format!("Couldn't make {}: {e}", folder.display()))?;
        }
        Ok(Self(folder))
    }
}

impl Drop for BuildFolder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Held while a line's settings and ini file are read or written, so they always agree.
static SAVING: Mutex<()> = Mutex::new(());

fn extension(id: &str) -> Result<&'static Extension, String> {
    EXTENSIONS.iter().find(|one| one.id == id).ok_or_else(|| "Vixen doesn't know that extension.".to_string())
}

/// The name a job with an extension goes by.
fn job_name(line: &str, extension: &Extension) -> String {
    format!("php {line} {}", extension.id)
}

/// Check what the user typed, so nothing but these settings gets into the ini file.
fn check(settings: &PhpSettings) -> Result<(), String> {
    for (key, value) in &settings.limits {
        if !LIMITS.contains(&key.as_str()) {
            return Err(format!("Vixen doesn't change PHP's {key}."));
        }
        let digits = value.strip_suffix(['K', 'M', 'G', 'k', 'm', 'g']).filter(|_| key != "max_execution_time").unwrap_or(value);
        let sound = (key == "memory_limit" && value == "-1") || !digits.is_empty() && digits.len() <= 12 && digits.bytes().all(|byte| byte.is_ascii_digit());
        if !sound {
            let example = if key == "max_execution_time" { "a number of seconds, such as 60" } else { "a size, such as 512M" };
            return Err(format!("{key} needs {example}."));
        }
    }
    Ok(())
}

/// Why a build failed: the last error it printed, or else its last line.
fn build_reason(lines: &[String]) -> String {
    let said = |line: &&String| !line.trim().is_empty();
    let error = lines.iter().rev().filter(said).find(|line| line.to_lowercase().contains("error:"));
    let text = error.or_else(|| lines.iter().rev().find(said)).map_or("It didn't say why.", |line| line.trim());
    let short: String = text.chars().take(REASON_CHARS).collect();
    format!("The build says: “{short}”.")
}

impl Languages {
    fn php_folder(&self, line: &str) -> PathBuf {
        self.dir.join("php").join(line)
    }

    /// The file of an extension Vixen added.
    fn added(&self, line: &str, extension: &Extension) -> PathBuf {
        self.php_folder(line).join("extensions").join(format!("{}.so", extension.id))
    }

    fn php_settings(&self, line: &str) -> Result<PhpSettings, String> {
        let path = self.php_folder(line).join("settings.json");
        match std::fs::read_to_string(&path) {
            Ok(text) => serde_json::from_str(&text).map_err(|e| format!("Vixen can't read PHP {line}'s settings in {}: {e}. Repair or delete that file.", path.display())),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(PhpSettings::default()),
            Err(e) => Err(format!("Couldn't read {}: {e}", path.display())),
        }
    }

    /// Write the ini file for what is set and added now, and give its folder; None when that's
    /// nothing. Called with `SAVING` held.
    fn write_ini(&self, line: &str) -> Result<Option<PathBuf>, String> {
        let settings = self.php_settings(line)?;
        let mut text = String::new();
        for extension in &EXTENSIONS {
            let path = self.added(line, extension);
            if !path.exists() || (extension.id == "xdebug" && settings.xdebug == Some(false)) {
                continue;
            }
            let path = path.display().to_string();
            if path.contains(['"', '$', '\\']) {
                return Err(format!("PHP can't load an extension from “{path}”."));
            }
            text += &format!("{}=\"{path}\"\n", extension.directive);
        }
        match settings.xdebug {
            Some(true) => text += "xdebug.mode=develop,debug\n",
            // For one PHP's own files load: it then does nothing.
            Some(false) => text += "xdebug.mode=off\n",
            None => {}
        }
        for (key, value) in &settings.limits {
            text += &format!("{key}={value}\n");
        }
        let folder = self.php_folder(line).join("ini");
        let file = folder.join("vixen.ini");
        if text.is_empty() && !file.exists() {
            return Ok(None);
        }
        // Also when it's empty now: something that runs may still read it.
        shell::write_once(&file, &format!("; Written by Vixen. Change these in its Services view.\n{text}"), false)?;
        Ok((!text.is_empty()).then_some(folder))
    }

    /// Have `php` read its settings from Vixen's folder too, after its own files and any others
    /// `env` names.
    pub(super) fn add_php_settings(&self, php: &Found, env: &mut Vec<(String, String)>) -> Result<(), String> {
        if php.language != Language::Php || php.source != Source::Homebrew {
            return Ok(());
        }
        let folder = {
            let _saving = SAVING.lock().unwrap();
            self.write_ini(&php.language.line(php.version))?
        };
        let Some(folder) = folder.map(|folder| folder.display().to_string()) else { return Ok(()) };
        if folder.contains(':') {
            return Err(format!("PHP can't read settings from “{folder}”: the name has a colon."));
        }
        // An empty entry stands for PHP's own folder.
        let before = env.iter().find(|(key, _)| key == SCAN_KEY).map(|(_, value)| value.clone()).unwrap_or_default();
        set(env, SCAN_KEY, format!("{before}:{folder}"));
        Ok(())
    }

    fn change_php(&self, line: &str, change: impl FnOnce(&mut PhpSettings)) -> Result<(), String> {
        let _saving = SAVING.lock().unwrap();
        let mut settings = self.php_settings(line)?;
        change(&mut settings);
        let text = serde_json::to_string_pretty(&settings).map_err(|e| format!("Couldn't save PHP's settings: {e}"))?;
        shell::write_once(&self.php_folder(line).join("settings.json"), &text, false)?;
        self.write_ini(line).map(drop)
    }

    /// The folder with the programs of a Homebrew PHP.
    fn php_programs(&self, php: &Found) -> PathBuf {
        self.places.brew.join("opt").join(php.formula.as_deref().unwrap_or("php")).join("bin")
    }

    /// What the PHP with this id says it has, without Vixen's settings.
    async fn ask_php(&self, php: &Found, env: &[(String, String)]) -> Result<Said, String> {
        let failed = |why: String| format!("PHP {} doesn't start: {why}. Reinstall it with Homebrew.", php.shown());
        let mut command = Command::new(self.php_programs(php).join("php"));
        command.args(["-r", ASK]).env_clear().envs(env.iter().cloned()).stdin(Stdio::null()).kill_on_drop(true);
        let output = tokio::time::timeout(ASK_TIMEOUT, command.output()).await.map_err(|_| failed("it takes too long".into()))?.map_err(|e| failed(e.to_string()))?;
        let text = String::from_utf8_lossy(&output.stdout);
        text.rsplit_once("vixen:").and_then(|(_, said)| serde_json::from_str(said.trim()).ok()).ok_or_else(|| {
            let error = String::from_utf8_lossy(&output.stderr);
            failed(error.lines().chain(text.lines()).find(|line| !line.trim().is_empty()).unwrap_or("it says nothing").trim().chars().take(REASON_CHARS).collect())
        })
    }

    /// A Homebrew PHP's settings and extensions. `env` is the login shell's.
    pub async fn php_view(&self, id: &str, env: &[(String, String)]) -> Result<PhpView, String> {
        let (language, php) = self.of_homebrew("php", id)?;
        let line = language.line(php.version);
        let said = self.ask_php(&php, env).await?;
        let settings = self.php_settings(&line)?;
        let has = |id: &str| said.loaded.iter().any(|name| name.eq_ignore_ascii_case(id));
        let extensions: Vec<ExtensionView> = EXTENSIONS
            .iter()
            .map(|one| ExtensionView {
                id: one.id.into(),
                name: one.name.into(),
                state: match (has(one.id), self.added(&line, one).exists()) {
                    (_, true) => ExtensionState::Added,
                    (true, false) => ExtensionState::Own,
                    (false, false) => ExtensionState::Missing,
                },
                job: self.homebrew.job_named(&job_name(&line, one)),
            })
            .collect();
        let added = extensions.iter().filter(|one| one.state == ExtensionState::Added && !has(&one.id) && !(one.id == "xdebug" && settings.xdebug == Some(false)));
        let mut loaded: Vec<String> = said.loaded.iter().cloned().chain(added.map(|one| one.id.clone())).collect();
        loaded.sort_by_key(|name| name.to_lowercase());
        Ok(PhpView { version: said.version, settings, own: said.limits, extensions, loaded })
    }

    /// Save what the user changed for a Homebrew PHP. What runs already sees it the next time
    /// PHP starts.
    pub fn save_php(&self, id: &str, settings: PhpSettings) -> Result<(), String> {
        let (language, php) = self.of_homebrew("php", id)?;
        check(&settings)?;
        self.change_php(&language.line(php.version), |saved| *saved = settings)
    }

    /// Build an extension from PECL for a Homebrew PHP and load it from Vixen's folder. Not with
    /// `pecl install`, which writes in the ini file all tools share. Nothing is added unless PHP
    /// loads what was built.
    pub async fn add_php_extension(&self, id: &str, name: &str, env: &[(String, String)]) -> Result<(), String> {
        let extension = extension(name)?;
        let (language, php) = self.of_homebrew("php", id)?;
        let line = language.line(php.version);
        let Some(claim) = self.homebrew.claim_named(job_name(&line, extension)) else { return Ok(()) };
        // With Homebrew's turn: it may be asked for what the build needs, and mustn't replace
        // this PHP meanwhile.
        let _turn = TURN.lock().await;
        let result = async {
            // As it is now that it's our turn.
            let (_, php) = self.of_homebrew("php", id)?;
            if self.added(&line, extension).exists() {
                return Ok(());
            }
            if self.ask_php(&php, env).await?.loaded.iter().any(|loaded| loaded.eq_ignore_ascii_case(extension.id)) {
                return Err("PHP's own files load it already.".to_string());
            }
            claim.is(LanguageJob::Installing(String::new()));
            self.build(&php, &line, extension, &|step| claim.is(LanguageJob::Installing(step))).await
        }
        .await;
        result.map_err(|reason| claim.failed(format!("{} wasn't added to PHP {line}. {reason}", extension.name)))
    }

    async fn build(&self, php: &Found, line: &str, extension: &Extension, step: &(dyn Fn(String) + Sync)) -> Result<(), String> {
        let opt = self.places.brew.join("opt");
        for formula in ["autoconf"].iter().chain(extension.needs) {
            if !opt.join(formula).exists() {
                step(format!("Getting {formula}"));
                self.run(&["install", "--formula", "--skip-link", formula], &|_| {}).await?;
            }
        }
        let folder = BuildFolder::new()?;
        let programs = self.php_programs(php);
        let path = [opt.join("autoconf/bin"), opt.join("pkgconf/bin"), programs.clone()].map(|folder| folder.display().to_string()).join(":");
        let in_folder = |program: &Path, arguments: &[&str], within: &Path| {
            let mut command = Command::new(program);
            command
                .args(arguments)
                .current_dir(within)
                .env_clear()
                .env("PATH", format!("{path}:/usr/bin:/bin:/usr/sbin:/sbin"))
                .env("HOME", &self.places.home)
                .env("TMPDIR", folder.0.join("download"))
                // PHP's own headers ask for this library's.
                .env("CPPFLAGS", format!("-I{}", opt.join("pcre2/include").display()))
                .env("PKG_CONFIG_PATH", opt.join("imagemagick/lib/pkgconfig"))
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped());
            command
        };
        let run = async |command: Command| super::homebrew::to_the_end(command, &|_| {}).await?.map_err(|lines| build_reason(&lines));

        step("Downloading".into());
        let (archive, source) = (folder.0.join("download/source.tgz").display().to_string(), folder.0.join("source"));
        let url = format!("{}/{}", self.pecl, extension.id);
        run(in_folder(Path::new("/usr/bin/curl"), &["-fsSL", "--max-time", "300", "-o", &archive, &url], &folder.0)).await?;
        run(in_folder(Path::new("/usr/bin/tar"), &["-xzf", &archive, "-C", &source.display().to_string()], &folder.0)).await?;
        let start = format!("{}-", extension.id);
        let source = std::fs::read_dir(&source)
            .map_err(|e| format!("Couldn't read {}: {e}", source.display()))?
            .flatten()
            .find(|entry| entry.path().is_dir() && entry.file_name().to_string_lossy().starts_with(&start))
            .map(|entry| entry.path())
            .ok_or("The download holds something else. Try again later.")?;

        step("Building".into());
        run(in_folder(&programs.join("phpize"), &[], &source)).await?;
        run(in_folder(&source.join("configure"), &[&format!("--with-php-config={}", programs.join("php-config").display())], &source)).await?;
        let jobs = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
        run(in_folder(Path::new("make"), &[&format!("-j{jobs}")], &source)).await?;

        step("Trying it".into());
        let built = source.join("modules").join(format!("{}.so", extension.id));
        let load = format!("{}={}", extension.directive, built.display());
        let asks = format!("exit(extension_loaded('{}') ? 0 : 1);", extension.id);
        run(in_folder(&programs.join("php"), &["-d", &load, "-r", &asks], &source)).await.map_err(|reason| format!("PHP doesn't load what was built. {reason}"))?;

        // Moved in whole, as PHP may start any moment.
        let to = self.added(line, extension);
        let failed = |e: std::io::Error| format!("Couldn't write {}: {e}", to.display());
        let aside = to.with_extension("new");
        std::fs::create_dir_all(to.parent().unwrap_or(&to)).map_err(failed)?;
        std::fs::copy(&built, &aside).map_err(failed)?;
        std::fs::rename(&aside, &to).map_err(failed)?;
        self.change_php(line, |settings| {
            if extension.id == "xdebug" {
                settings.xdebug = Some(true);
            }
        })
    }

    /// Remove an extension Vixen added.
    pub fn remove_php_extension(&self, id: &str, name: &str) -> Result<(), String> {
        let extension = extension(name)?;
        let (language, php) = self.of_homebrew("php", id)?;
        let line = language.line(php.version);
        // While it's being added again there's nothing to remove yet.
        let Some(_claim) = self.homebrew.claim_named(job_name(&line, extension)) else {
            return Err(format!("{} is being added. Try again once that's done.", extension.name));
        };
        let path = self.added(&line, extension);
        // Out of the ini file and off the disk as one.
        let _saving = SAVING.lock().unwrap();
        match std::fs::remove_file(&path) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(format!("Couldn't remove {}: {e}", path.display())),
            _ => self.write_ini(&line).map(drop),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::homebrew::tests::{calls, fake_homebrew};
    use super::super::tests::{Mac, picks};
    use super::super::{AS_SHELL, Picks};
    use super::*;

    /// A PHP 8.4 that says it has `json`, and the programs that build an extension for it. The
    /// built file holds the extension's name; `broken` makes the build fail.
    fn with_php(name: &str) -> Mac {
        let mac = Mac::new(name);
        fake_homebrew(&mac);
        mac.brew("php@8.4", "8.4.5", Language::Php);
        std::fs::create_dir_all(mac.folder.path().join("brew/opt/autoconf")).unwrap();
        let bin = "brew/Cellar/php@8.4/8.4.5/bin";
        let root = mac.folder.path().display().to_string();
        mac.program(
            bin,
            "php",
            &format!(
                r#"case "$*" in
  *extension=*) file=${{2#*=}}; [ -s "$file" ] && ! [ -f '{root}/unloadable' ] || {{ echo 'PHP Warning: Unable to load' >&2; exit 1; }} ;;
  *) echo 'Warning: something old'; echo; printf 'vixen:{{"version":"8.4.5","loaded":["json",%s"Core"],"limits":{{"memory_limit":"128M"}}}}' "$(cat '{root}/loaded' 2>/dev/null)" ;;
esac"#
            ),
        );
        mac.program(bin, "phpize", r#"printf '#!/bin/sh\necho "$1" > configured\n' > configure; chmod +x configure"#);
        mac.program(bin, "php-config", "");
        mac.program(
            bin,
            "make",
            &format!(
                r#"[ -f '{root}/broken' ] && {{ echo 'redis.c:1:2: error: no such thing' >&2; echo 'make: *** stopped' >&2; exit 2; }}
echo "$PWD" > '{root}/built-in'; mkdir modules; name=$(basename "$PWD"); echo built > "modules/${{name%%-*}}.so""#
            ),
        );
        for name in ["redis", "xdebug"] {
            mac.folder.write(&format!("source/{name}-1.0/config.m4"), "");
            std::fs::create_dir_all(mac.folder.path().join("pecl")).unwrap();
            let packed = std::process::Command::new("/usr/bin/tar")
                .args(["-czf", &format!("{root}/pecl/{name}"), "-C", &format!("{root}/source"), &format!("{name}-1.0")])
                .status()
                .unwrap();
            assert!(packed.success());
        }
        mac
    }

    fn languages(mac: &Mac) -> Languages {
        let mut languages = mac.languages();
        languages.pecl = format!("file://{}/pecl", mac.folder.path().display());
        languages
    }

    fn settings(limits: &[(&str, &str)], xdebug: Option<bool>) -> PhpSettings {
        PhpSettings { limits: limits.iter().map(|(key, value)| ((*key).to_string(), (*value).to_string())).collect(), xdebug }
    }

    fn scan(languages: &Languages, mac: &Mac, chosen: &Picks, env: Vec<(String, String)>) -> Option<String> {
        let env = languages.environment(chosen, &mac.project(&[]), env).unwrap();
        env.into_iter().find(|(key, _)| key == SCAN_KEY).map(|(_, value)| value)
    }

    fn ini(mac: &Mac) -> String {
        std::fs::read_to_string(mac.folder.path().join("data/php/8.4/ini/vixen.ini")).unwrap()
    }

    #[test]
    fn a_projects_php_reads_vixens_settings_after_its_own_and_others_dont() {
        let mac = with_php("php-settings");
        mac.brew("php@8.3", "8.3.1", Language::Php);
        let languages = languages(&mac);
        let own = picks(&[("php", "homebrew:8.4")]);
        assert_eq!(scan(&languages, &mac, &own, mac.env()), None, "nothing was changed yet");

        languages.save_php("homebrew:8.4", settings(&[("memory_limit", "1G")], None)).unwrap();
        let folder = mac.folder.path().join("data/php/8.4/ini").display().to_string();
        assert_eq!(scan(&languages, &mac, &own, mac.env()), Some(format!(":{folder}")), "PHP's own folder comes first");
        let mut with_more = mac.env();
        with_more.push((SCAN_KEY.into(), "/mine".into()));
        assert_eq!(scan(&languages, &mac, &own, with_more), Some(format!("/mine:{folder}")));
        assert!(ini(&mac).ends_with("memory_limit=1G\n"));
        for other in [picks(&[("php", "homebrew:8.3")]), picks(&[("php", AS_SHELL)]), Picks::new()] {
            assert_eq!(scan(&languages, &mac, &other, mac.env()), None, "{other:?}");
        }

        languages.save_php("homebrew:8.4", PhpSettings::default()).unwrap();
        assert_eq!(scan(&languages, &mac, &own, mac.env()), None);
        assert!(!ini(&mac).contains("memory_limit"), "what runs with it still sees it's gone");
    }

    #[test]
    fn vixens_settings_the_reporter_and_herds_own_folders_all_load() {
        let mac = with_php("php-reporter");
        let languages = languages(&mac);
        languages.save_php("homebrew:8.4", settings(&[("post_max_size", "64M")], None)).unwrap();
        let mut env = mac.env();
        env.push(("HERD_PHP_84_INI_SCAN_DIR".into(), "/Herd/config/php/84/".into()));
        let env = languages.environment(&picks(&[("php", "homebrew:8.4")]), &mac.project(&[]), env).unwrap();
        let reporter = mac.folder.path().join("reporter");
        let added = crate::runtime_context::reporter_env(&reporter, "http://127.0.0.1:1/runtime", "abc", &env).unwrap();
        let get = |key: &str| added.iter().find(|(known, _)| known == key).map(|(_, value)| value.clone()).unwrap();
        assert_eq!(get(SCAN_KEY), format!(":{}:{}/php", mac.folder.path().join("data/php/8.4/ini").display(), reporter.display()));
        assert_eq!(get("HERD_PHP_84_INI_SCAN_DIR"), format!("/Herd/config/php/84/:{}/php", reporter.display()));
    }

    #[test]
    fn only_sound_values_of_the_known_settings_are_saved() {
        let mac = with_php("php-check");
        let languages = languages(&mac);
        for (key, value) in [("memory_limit", "-1"), ("memory_limit", "512M"), ("post_max_size", "0"), ("max_execution_time", "60")] {
            languages.save_php("homebrew:8.4", settings(&[(key, value)], None)).unwrap();
        }
        for (key, value) in
            [("memory_limit", "lots"), ("memory_limit", ""), ("upload_max_filesize", "-1"), ("max_execution_time", "5M"), ("post_max_size", "1M\nextension=x"), ("extension", "1")]
        {
            assert!(languages.save_php("homebrew:8.4", settings(&[(key, value)], None)).is_err(), "{key}={value}");
        }
        assert!(ini(&mac).ends_with("max_execution_time=60\n"), "a refused one changes nothing");
        assert!(languages.save_php("herd:8.4", PhpSettings::default()).unwrap_err().contains("leaves it alone"));
        assert_eq!(serde_json::from_str::<PhpSettings>("{}").unwrap(), PhpSettings::default(), "an older file loads");
    }

    #[tokio::test]
    async fn an_extension_is_built_loaded_from_vixens_folder_and_removed_again() {
        let mac = with_php("php-extension");
        let languages = languages(&mac);
        languages.add_php_extension("homebrew:8.4", "redis", &mac.env()).await.unwrap();
        let file = mac.folder.path().join("data/php/8.4/extensions/redis.so");
        assert!(ini(&mac).ends_with(&format!("extension=\"{}\"\n", file.display())));
        let built_in = std::fs::read_to_string(mac.folder.path().join("built-in")).unwrap();
        assert!(!Path::new(built_in.trim()).exists(), "the build's folder is gone");
        assert!(calls(&mac).is_empty(), "Homebrew has nothing to install for it");

        let view = languages.php_view("homebrew:8.4", &mac.env()).await.unwrap();
        assert_eq!((view.version.as_str(), view.own["memory_limit"].as_str()), ("8.4.5", "128M"));
        assert_eq!(view.loaded, ["Core", "json", "redis"]);
        assert_eq!(view.extensions.iter().map(|one| one.state).collect::<Vec<_>>()[..2], [ExtensionState::Added, ExtensionState::Missing]);

        languages.remove_php_extension("homebrew:8.4", "redis").unwrap();
        assert!(!file.exists() && !ini(&mac).contains("redis"));
    }

    #[tokio::test]
    async fn xdebug_is_on_once_added_and_can_be_switched_off_wherever_it_came_from() {
        let mac = with_php("php-xdebug");
        let languages = languages(&mac);
        languages.add_php_extension("homebrew:8.4", "xdebug", &mac.env()).await.unwrap();
        assert!(ini(&mac).contains("zend_extension=") && ini(&mac).contains("xdebug.mode=develop,debug"));
        languages.save_php("homebrew:8.4", settings(&[], Some(false))).unwrap();
        assert!(!ini(&mac).contains("zend_extension") && ini(&mac).contains("xdebug.mode=off"));
        languages.remove_php_extension("homebrew:8.4", "xdebug").unwrap();

        mac.folder.write("loaded", r#""xdebug","#);
        let view = languages.php_view("homebrew:8.4", &mac.env()).await.unwrap();
        assert_eq!(view.extensions[1].state, ExtensionState::Own);
        assert!(languages.add_php_extension("homebrew:8.4", "xdebug", &mac.env()).await.unwrap_err().contains("load it already"));
    }

    #[tokio::test]
    async fn an_extension_that_fails_halfway_changes_nothing_and_says_why() {
        let mac = with_php("php-broken");
        let languages = languages(&mac);
        for (flaw, why) in [("broken", "redis.c:1:2: error: no such thing"), ("unloadable", "PHP doesn't load what was built")] {
            mac.folder.write(flaw, "");
            let error = languages.add_php_extension("homebrew:8.4", "redis", &mac.env()).await.unwrap_err();
            assert!(error.contains(why), "{error}");
            let view = languages.php_view("homebrew:8.4", &mac.env()).await.unwrap();
            assert_eq!((view.extensions[0].state, view.extensions[0].job.clone()), (ExtensionState::Missing, Some(LanguageJob::Failed(error))));
            assert_eq!(scan(&languages, &mac, &picks(&[("php", "homebrew:8.4")]), mac.env()), None);
            std::fs::remove_file(mac.folder.path().join(flaw)).unwrap();
        }
        languages.add_php_extension("homebrew:8.4", "redis", &mac.env()).await.unwrap();
    }

    #[tokio::test]
    async fn two_extensions_at_once_are_both_added() {
        let mac = with_php("php-two");
        let languages = languages(&mac);
        let env = mac.env();
        let (redis, xdebug) = tokio::join!(languages.add_php_extension("homebrew:8.4", "redis", &env), languages.add_php_extension("homebrew:8.4", "xdebug", &env));
        assert_eq!((redis, xdebug), (Ok(()), Ok(())));
        assert!(ini(&mac).contains("redis.so") && ini(&mac).contains("xdebug.so"));
    }

    #[tokio::test]
    async fn what_a_build_needs_comes_from_homebrew_without_being_linked() {
        let mac = with_php("php-needs");
        std::fs::remove_dir_all(mac.folder.path().join("brew/opt/autoconf")).unwrap();
        languages(&mac).add_php_extension("homebrew:8.4", "redis", &mac.env()).await.unwrap();
        assert_eq!(calls(&mac), ["install --formula --skip-link autoconf"]);
    }
}
