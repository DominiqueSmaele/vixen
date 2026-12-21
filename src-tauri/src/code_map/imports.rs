//! Which of the project's files an import names. Plain rules where the language has them:
//! relative paths in JavaScript, TypeScript and Python, Rust's modules and Go's packages. For
//! PHP's namespaces, Python's absolute imports and path aliases such as `@/components/x`, the
//! files whose path ends the way the import does, since those mostly follow the folders.

use super::languages::Lang;
use super::{Content, Snapshot, read_inside};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// Extensions a JavaScript or TypeScript import may leave out, in the order they're tried.
const SCRIPT_EXTENSIONS: &[&str] = &[".ts", ".tsx", ".d.ts", ".js", ".jsx", ".mjs", ".cjs"];
/// The extensions of the languages the map reads, each before any it ends with.
const CODE_EXTENSIONS: &[&str] = &[".d.ts", ".d.mts", ".d.cts", ".ts", ".mts", ".cts", ".tsx", ".js", ".jsx", ".mjs", ".cjs", ".php", ".py", ".pyi", ".go", ".rs"];
/// The most files one import resolves to when only the end of their path matches.
const MAX_MATCHES: usize = 3;

/// The project's files, looked up the ways imports need.
pub struct Files<'a> {
    paths: HashSet<&'a str>,
    /// Files by the last part of their module path, lowercased: `order` for `app/Models/Order.php`
    /// and `hub` for `src/hub/mod.rs`.
    by_name: HashMap<String, Vec<&'a str>>,
    /// Go's module path, from the project's `go.mod`.
    go_module: Option<String>,
    /// Each Go package's files, not its tests, in path order, by the folder they're in.
    go_packages: HashMap<&'a str, Vec<&'a str>>,
}

impl<'a> Files<'a> {
    pub fn new(snapshot: &'a Snapshot) -> Self {
        let paths: HashSet<&str> = snapshot.files.iter().map(|file| file.path.as_str()).collect();
        let mut by_name: HashMap<String, Vec<&str>> = HashMap::new();
        for path in &paths {
            let module = module_path(path).to_lowercase();
            let name = module.rsplit('/').next().unwrap_or_default().to_string();
            by_name.entry(name).or_default().push(path);
        }
        for list in by_name.values_mut() {
            list.sort_unstable();
        }
        let go_module = go_module(&snapshot.folder);
        let mut go_packages: HashMap<&str, Vec<&str>> = HashMap::new();
        if go_module.is_some() {
            for path in paths.iter().copied().filter(|path| Lang::of(path) == Some(Lang::Go) && !path.ends_with("_test.go")) {
                go_packages.entry(parent(path)).or_default().push(path);
            }
            for files in go_packages.values_mut() {
                files.sort_unstable();
            }
        }
        Self { paths, by_name, go_module, go_packages }
    }

    /// The files `import`, written in file `from`, names. Empty for one outside the project.
    pub fn resolve(&self, from: &str, lang: Lang, import: &str) -> Vec<&'a str> {
        match lang {
            Lang::Rust => self.rust(from, import).into_iter().collect(),
            Lang::TypeScript | Lang::Tsx | Lang::JavaScript => self.script(from, import),
            Lang::Php => self.php(import),
            Lang::Python => self.python(from, import),
            Lang::Go => self.go(import),
        }
    }

    fn rust(&self, from: &str, import: &str) -> Option<&'a str> {
        let segments: Vec<&str> = import.split("::").filter(|segment| !segment.is_empty() && *segment != "*").collect();
        // `self`, `super` and `crate` name a module of this crate even with nothing after them.
        let named = matches!(segments.first().copied(), Some("self" | "super" | "crate"));
        let (base, rest) = match segments.first().copied() {
            Some("self") => (rust_module_folder(from), &segments[1..]),
            Some("super") => {
                let supers = segments.iter().take_while(|segment| **segment == "super").count();
                let mut folder = rust_module_folder(from);
                for _ in 0..supers {
                    folder = parent(&folder).to_string();
                }
                (folder, &segments[supers..])
            }
            Some("crate") => (self.rust_crate_root(from)?, &segments[1..]),
            // A module of the file's own, as Rust 2018 has it; else one the crate root brought
            // in, as Rust 2015 has it; else another crate, which has no file here.
            _ => {
                return self.rust_module(&rust_module_folder(from), &segments, false).or_else(|| self.rust_module(&self.rust_crate_root(from)?, &segments, false));
            }
        };
        self.rust_module(&base, rest, named)
    }

    /// The file of module path `rest` under folder `base`. `a::b::C` is in `a/b.rs` or
    /// `a/b/mod.rs`, or `a.rs` if `b` is something `a` defines; and, when `named` lets the path
    /// be empty, in the module `base` is the folder of.
    fn rust_module(&self, base: &str, rest: &[&str], named: bool) -> Option<&'a str> {
        (usize::from(!named)..=rest.len()).rev().find_map(|count| {
            let module = join(base, &rest[..count].join("/"));
            let mut candidates = vec![format!("{module}.rs"), join(&module, "mod.rs")];
            if count == 0 {
                candidates.extend([join(&module, "lib.rs"), join(&module, "main.rs")]);
            }
            candidates.into_iter().find_map(|file| self.paths.get(file.as_str()).copied())
        })
    }

    /// The folder of the crate `from` is in: the nearest one up with a `lib.rs` or `main.rs`.
    fn rust_crate_root(&self, from: &str) -> Option<String> {
        let mut folder = parent(from);
        loop {
            if ["lib.rs", "main.rs"].iter().any(|root| self.paths.contains(join(folder, root).as_str())) {
                return Some(folder.to_string());
            }
            if folder.is_empty() {
                return None;
            }
            folder = parent(folder);
        }
    }

    fn script(&self, from: &str, import: &str) -> Vec<&'a str> {
        if import.starts_with('.') {
            let target = normalize(&join(parent(from), import));
            // ES modules in TypeScript name the `.js` the `.ts` compiles to.
            let stem = ["js", "jsx", "mjs", "cjs"].iter().find_map(|extension| target.strip_suffix(&format!(".{extension}"))).unwrap_or(&target);
            let candidates = std::iter::once(target.clone())
                .chain(SCRIPT_EXTENSIONS.iter().map(|extension| format!("{stem}{extension}")))
                .chain(SCRIPT_EXTENSIONS.iter().map(|extension| format!("{target}/index{extension}")));
            return candidates.into_iter().find_map(|file| self.paths.get(file.as_str()).copied()).into_iter().collect();
        }
        // An alias for the source folder, as bundlers set up.
        if let Some(rest) = ["@/", "~/", "#/"].iter().find_map(|alias| import.strip_prefix(alias)) {
            return self.ending_with(&strip_extension(rest));
        }
        // A package: `react`, `@scope/package`, or a file inside one.
        if import.starts_with('@') || !import.contains('/') {
            return Vec::new();
        }
        self.ending_with(&strip_extension(import))
    }

    fn php(&self, import: &str) -> Vec<&'a str> {
        let segments: Vec<&str> = import.split('\\').filter(|segment| !segment.is_empty()).collect();
        // `App\Models\Order` is in `app/Models/Order.php`; a package's namespace starts with its
        // vendor's name, which isn't a folder.
        for start in 0..segments.len().saturating_sub(1).max(1) {
            let found = self.ending_with(&segments[start..].join("/"));
            if !found.is_empty() {
                return found;
            }
        }
        Vec::new()
    }

    fn python(&self, from: &str, import: &str) -> Vec<&'a str> {
        let dots = import.chars().take_while(|character| *character == '.').count();
        let segments: Vec<&str> = import[dots..].split('.').filter(|segment| !segment.is_empty()).collect();
        if dots > 0 {
            let mut base = parent(from).to_string();
            for _ in 1..dots {
                base = parent(&base).to_string();
            }
            // `from .a.b import c` is `a/b.py`, `a/b/__init__.py`, or `a.py` if `b` is defined there.
            return (0..=segments.len())
                .rev()
                .find_map(|count| {
                    let module = join(&base, &segments[..count].join("/"));
                    [format!("{module}.py"), join(&module, "__init__.py")].into_iter().find_map(|file| self.paths.get(file.as_str()).copied())
                })
                .into_iter()
                .collect();
        }
        // A name of one part could be anything outside the project (`os`, `json`): only a file
        // at the project's top counts. Longer names may sit under a source folder.
        (1..=segments.len())
            .rev()
            .find_map(|count| {
                let wanted = segments[..count].join("/");
                let found = if count == 1 { self.exactly(&wanted) } else { self.ending_with(&wanted) };
                (!found.is_empty()).then_some(found)
            })
            .unwrap_or_default()
    }

    fn go(&self, import: &str) -> Vec<&'a str> {
        let Some(module) = &self.go_module else { return Vec::new() };
        let folder = if import == module {
            ""
        } else {
            match import.strip_prefix(module.as_str()).and_then(|rest| rest.strip_prefix('/')) {
                Some(folder) => folder,
                None => return Vec::new(),
            }
        };
        self.go_packages.get(folder).cloned().unwrap_or_default()
    }

    /// Files whose module path is `wanted` or ends with `/wanted`, ignoring case.
    fn ending_with(&self, wanted: &str) -> Vec<&'a str> {
        let wanted = wanted.to_lowercase();
        let name = wanted.rsplit('/').next().unwrap_or_default();
        let Some(files) = self.by_name.get(name) else { return Vec::new() };
        files
            .iter()
            .copied()
            .filter(|path| {
                let module = module_path(path).to_lowercase();
                module == wanted || module.ends_with(&format!("/{wanted}"))
            })
            .take(MAX_MATCHES)
            .collect()
    }

    /// Files whose module path, from the project's top, is `wanted`.
    fn exactly(&self, wanted: &str) -> Vec<&'a str> {
        let name = wanted.rsplit('/').next().unwrap_or_default().to_lowercase();
        self.by_name.get(&name).into_iter().flatten().copied().filter(|path| module_path(path).eq_ignore_ascii_case(wanted)).collect()
    }
}

/// Go's module path, from the `go.mod` in `folder`. Read the way the map reads code: never
/// through a link, nor more than a code file's worth.
fn go_module(folder: &Path) -> Option<String> {
    let root = folder.canonicalize().ok()?;
    let Content::Text(bytes) = read_inside(folder, &root, "go.mod") else { return None };
    String::from_utf8_lossy(&bytes).lines().find_map(|line| line.trim().strip_prefix("module ").map(|module| module.trim().trim_matches('"').to_string()))
}

/// A file's path as a module: without its extension, and a folder's `mod.rs`, `index.ts` or
/// `__init__.py` as the folder itself.
fn module_path(path: &str) -> &str {
    let stem = strip_extension_ref(path);
    for entry in ["/mod", "/index", "/__init__"] {
        if let Some(folder) = stem.strip_suffix(entry) {
            return folder;
        }
    }
    stem
}

/// `path` without the extension of a language the map reads: `user.service.ts` is
/// `user.service`, a file of its own beside `user.ts`.
fn strip_extension_ref(path: &str) -> &str {
    let name_start = path.rfind('/').map_or(0, |at| at + 1);
    let name = &path[name_start..];
    // A name that starts with a dot is all name.
    if name.starts_with('.') {
        return path;
    }
    CODE_EXTENSIONS.iter().find_map(|extension| name.strip_suffix(extension)).filter(|stem| !stem.is_empty()).map_or(path, |stem| &path[..name_start + stem.len()])
}

fn strip_extension(path: &str) -> String {
    strip_extension_ref(path).to_string()
}

/// The folder whose files are a Rust file's own modules: its own folder for `mod.rs`, `lib.rs`
/// and `main.rs`, else a folder named after it.
fn rust_module_folder(file: &str) -> String {
    let name = file.rsplit('/').next().unwrap_or(file);
    if matches!(name, "mod.rs" | "lib.rs" | "main.rs") { parent(file).to_string() } else { strip_extension(file) }
}

fn parent(path: &str) -> &str {
    path.rfind('/').map_or("", |at| &path[..at])
}

fn join(folder: &str, path: &str) -> String {
    match (folder.is_empty(), path.is_empty()) {
        (true, _) => path.to_string(),
        (_, true) => folder.to_string(),
        _ => format!("{folder}/{path}"),
    }
}

/// A path without `.` and `..` parts. A `..` above the top stays out.
fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            part => parts.push(part),
        }
    }
    parts.join("/")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_map::IndexedFile;
    use crate::code_map::languages::FileSymbols;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    fn snapshot(paths: &[&str]) -> Snapshot {
        let files = paths
            .iter()
            .map(|path| IndexedFile {
                path: (*path).to_string(),
                symbols: Arc::new(FileSymbols { lang: Lang::of(path).unwrap(), lines: 1, too_big: false, about: None, symbols: Vec::new(), imports: Vec::new() }),
            })
            .collect();
        Snapshot { folder: std::env::temp_dir().join("vixen-imports-nowhere"), files, left_out: 0, fresh: 0 }
    }

    #[test]
    fn rust_imports_follow_the_crates_modules() {
        let snapshot = snapshot(&["src/main.rs", "src/hub/mod.rs", "src/hub/tools.rs", "src/agents/mod.rs", "src/agents/git.rs", "src/clock.rs"]);
        let files = Files::new(&snapshot);
        assert_eq!(files.resolve("src/main.rs", Lang::Rust, "self::hub"), ["src/hub/mod.rs"], "`mod hub;` in main.rs");
        assert_eq!(files.resolve("src/hub/mod.rs", Lang::Rust, "self::tools"), ["src/hub/tools.rs"]);
        assert_eq!(files.resolve("src/hub/tools.rs", Lang::Rust, "crate::agents::git::run"), ["src/agents/git.rs"], "an item in a module is in its file");
        assert_eq!(files.resolve("src/hub/tools.rs", Lang::Rust, "crate::agents::AgentManager"), ["src/agents/mod.rs"]);
        assert_eq!(files.resolve("src/hub/tools.rs", Lang::Rust, "super::Hub"), ["src/hub/mod.rs"], "super of tools.rs is the hub module");
        assert_eq!(files.resolve("src/agents/git.rs", Lang::Rust, "super::super::clock::today"), ["src/clock.rs"]);
        assert_eq!(files.resolve("src/main.rs", Lang::Rust, "clock::Stamp"), ["src/clock.rs"], "a module the crate root declared");
        assert!(files.resolve("src/hub/tools.rs", Lang::Rust, "serde_json::Value").is_empty(), "another crate");
        assert_eq!(files.resolve("src/hub/mod.rs", Lang::Rust, "tools::Thing"), ["src/hub/tools.rs"], "a module of the file's own, without `self::`");
        assert_eq!(files.resolve("src/hub/tools.rs", Lang::Rust, "clock::Stamp"), ["src/clock.rs"], "from the crate's root, as Rust 2015 has it");
    }

    #[test]
    fn script_imports_resolve_relative_paths_aliases_and_leave_packages_out() {
        let snapshot = snapshot(&["ui/app.ts", "ui/rust/Agent.ts", "ui/lib/index.ts", "src/components/Button.tsx", "src/main.js"]);
        let files = Files::new(&snapshot);
        assert_eq!(files.resolve("ui/app.ts", Lang::TypeScript, "./rust/Agent.ts"), ["ui/rust/Agent.ts"]);
        assert_eq!(files.resolve("ui/app.ts", Lang::TypeScript, "./rust/Agent.js"), ["ui/rust/Agent.ts"], "an ES module names the compiled file");
        assert_eq!(files.resolve("ui/app.ts", Lang::TypeScript, "./lib"), ["ui/lib/index.ts"]);
        assert_eq!(files.resolve("ui/rust/Agent.ts", Lang::TypeScript, "../app"), ["ui/app.ts"]);
        assert_eq!(files.resolve("src/main.js", Lang::JavaScript, "@/components/Button"), ["src/components/Button.tsx"]);
        assert!(files.resolve("src/main.js", Lang::JavaScript, "react").is_empty());
        assert!(files.resolve("src/main.js", Lang::JavaScript, "@tauri-apps/api/core").is_empty());
    }

    #[test]
    fn files_named_after_the_same_thing_with_another_role_are_told_apart() {
        let snapshot = snapshot(&["src/user.ts", "src/user.service.ts", "src/user.spec.ts", "src/types.d.ts"]);
        let files = Files::new(&snapshot);
        assert_eq!(files.resolve("src/main.ts", Lang::TypeScript, "@/user"), ["src/user.ts"]);
        assert_eq!(files.resolve("src/main.ts", Lang::TypeScript, "@/user.service"), ["src/user.service.ts"]);
        assert_eq!(files.resolve("src/main.ts", Lang::TypeScript, "@/types"), ["src/types.d.ts"]);
        assert_eq!(module_path("src/user.service.ts"), "src/user.service");
        assert_eq!(module_path("src/types.d.ts"), "src/types");
    }

    #[test]
    fn php_namespaces_match_the_folders_they_follow() {
        let snapshot = snapshot(&["app/Models/Order.php", "app/Models/Concerns/HasUuid.php", "src/Fields/Price.php"]);
        let files = Files::new(&snapshot);
        assert_eq!(files.resolve("app/Http/Kernel.php", Lang::Php, "App\\Models\\Order"), ["app/Models/Order.php"]);
        assert_eq!(files.resolve("app/Http/Kernel.php", Lang::Php, "App\\Models\\Concerns\\HasUuid"), ["app/Models/Concerns/HasUuid.php"]);
        assert_eq!(files.resolve("x.php", Lang::Php, "Vulpo\\Shop\\Fields\\Price"), ["src/Fields/Price.php"], "a package's own namespace maps to src");
        assert!(files.resolve("x.php", Lang::Php, "Illuminate\\Support\\Collection").is_empty());
    }

    #[test]
    fn python_imports_resolve_relative_and_absolute_modules() {
        let snapshot = snapshot(&["shop/__init__.py", "shop/cart.py", "shop/utils/slug.py", "src/billing/invoice.py", "os_tools.py"]);
        let files = Files::new(&snapshot);
        assert_eq!(files.resolve("shop/cart.py", Lang::Python, ".utils.slug"), ["shop/utils/slug.py"]);
        assert_eq!(files.resolve("shop/utils/slug.py", Lang::Python, "..cart"), ["shop/cart.py"]);
        assert_eq!(files.resolve("shop/cart.py", Lang::Python, "."), ["shop/__init__.py"], "`from . import *`; `from . import x` is `.x`");
        assert_eq!(files.resolve("shop/utils/slug.py", Lang::Python, "..cart"), ["shop/cart.py"], "`from .. import cart`");
        assert_eq!(files.resolve("shop/cart.py", Lang::Python, ".helper"), ["shop/__init__.py"], "something the package's __init__.py defines");
        assert_eq!(files.resolve("main.py", Lang::Python, "billing.invoice"), ["src/billing/invoice.py"]);
        assert_eq!(files.resolve("main.py", Lang::Python, "shop"), ["shop/__init__.py"]);
        assert!(files.resolve("main.py", Lang::Python, "os").is_empty());
    }

    #[test]
    fn go_imports_name_the_packages_folders_under_the_modules_path() {
        let folder = std::env::temp_dir().join(format!("vixen-imports-go-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("go.mod"), "module example.com/shop\n\ngo 1.22\n").unwrap();
        let mut snapshot = snapshot(&["main.go", "cart/cart.go", "cart/total.go", "cart/cart_test.go", "internal/pay/pay.go"]);
        snapshot.folder.clone_from(&folder);
        let files = Files::new(&snapshot);
        assert_eq!(files.resolve("main.go", Lang::Go, "example.com/shop/cart"), ["cart/cart.go", "cart/total.go"], "a package is its folder's files, not its tests");
        assert_eq!(files.resolve("main.go", Lang::Go, "example.com/shop/internal/pay"), ["internal/pay/pay.go"]);
        assert_eq!(files.resolve("cart/cart.go", Lang::Go, "example.com/shop"), ["main.go"]);
        assert!(files.resolve("main.go", Lang::Go, "fmt").is_empty());
        assert!(files.resolve("main.go", Lang::Go, "example.com/shopping/cart").is_empty(), "another module that starts the same");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_big_go_project_resolves_its_imports_without_going_through_every_file_for_each() {
        let folder = std::env::temp_dir().join(format!("vixen-imports-go-big-{}", std::process::id()));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("go.mod"), "module example.com/big\n").unwrap();
        let paths: Vec<String> = (0..20_000).map(|index| format!("pkg{}/file{index}.go", index / 2)).collect();
        let mut snapshot = snapshot(&paths.iter().map(String::as_str).collect::<Vec<_>>());
        snapshot.folder.clone_from(&folder);
        let started = Instant::now();
        let files = Files::new(&snapshot);
        for index in 0..20_000 {
            assert_eq!(files.resolve("main.go", Lang::Go, &format!("example.com/big/pkg{}", index / 2)).len(), 2);
        }
        // Going through all 20,000 files for each of 20,000 imports takes far longer than this.
        assert!(started.elapsed() < Duration::from_secs(3), "took {:?}", started.elapsed());
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn a_go_mod_thats_a_link_or_a_pipe_is_never_read() {
        let folder = std::env::temp_dir().join(format!("vixen-imports-go-link-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&folder);
        std::fs::create_dir_all(folder.join("outside")).unwrap();
        std::fs::create_dir_all(folder.join("project")).unwrap();
        std::fs::write(folder.join("outside/go.mod"), "module example.com/shop\n").unwrap();
        std::os::unix::fs::symlink(folder.join("outside/go.mod"), folder.join("project/go.mod")).unwrap();
        let mut snapshot = snapshot(&["main.go", "cart/cart.go"]);
        snapshot.folder = folder.join("project");
        assert!(Files::new(&snapshot).resolve("main.go", Lang::Go, "example.com/shop/cart").is_empty(), "the link wasn't followed");

        std::fs::remove_file(folder.join("project/go.mod")).unwrap();
        assert!(std::process::Command::new("mkfifo").arg(folder.join("project/go.mod")).status().unwrap().success());
        assert!(Files::new(&snapshot).resolve("main.go", Lang::Go, "example.com/shop/cart").is_empty(), "a pipe nobody writes to doesn't hang the lookup");
        let _ = std::fs::remove_dir_all(&folder);
    }

    #[test]
    fn module_paths_drop_extensions_and_folder_entry_files() {
        assert_eq!(module_path("src/hub/mod.rs"), "src/hub");
        assert_eq!(module_path("ui/lib/index.d.ts"), "ui/lib");
        assert_eq!(module_path("app/Models/Order.php"), "app/Models/Order");
        assert_eq!(module_path(".eslintrc.js"), ".eslintrc.js");
        assert_eq!(normalize("ui/rust/../app"), "ui/app");
    }
}
