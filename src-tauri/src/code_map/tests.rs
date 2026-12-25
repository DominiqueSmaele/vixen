//! The code map over real git repositories: what it reads in each language, what it shares
//! between a project and its worktrees, what it saves, and the answer to each lookup.

use super::languages::{self, Kind, Lang};
use super::*;
use crate::agents::git::{self, tests::TestRepo};
use std::time::Duration;

const LIB: &str = "//! The shop: carts and orders.

mod cart;

use crate::cart::Cart;

/// The most items one cart holds.
pub const MAX_ITEMS: usize = 50;

/// An order a customer placed.
#[derive(Debug)]
pub struct Order {
    pub total: u32,
}

impl Order {
    /// What it costs, VAT included.
    pub fn total_with_vat(&self) -> u32 {
        self.total * 121 / 100
    }
}

pub fn checkout(cart: &Cart) -> Order {
    // A comment that says checkout isn't a use of it.
    let label = \"checkout\";
    Order { total: cart.total() }
}
";

const CART: &str = "//! Carts.

/// What a customer is about to buy.
pub struct Cart {
    items: Vec<u32>,
}

impl Cart {
    pub fn total(&self) -> u32 {
        self.items.iter().sum()
    }
}
";

/// A project with a small Rust crate, committed, and an ignored build folder.
fn project(name: &str) -> TestRepo {
    let test = TestRepo::new(&format!("code-map-{name}"));
    std::fs::create_dir_all(test.repo.join("src")).unwrap();
    std::fs::create_dir_all(test.repo.join("target")).unwrap();
    std::fs::write(test.repo.join("src/lib.rs"), LIB).unwrap();
    std::fs::write(test.repo.join("src/cart.rs"), CART).unwrap();
    std::fs::write(test.repo.join(".gitignore"), "target/\n").unwrap();
    std::fs::write(test.repo.join("target/generated.rs"), "pub fn generated() {}\n").unwrap();
    git::run(&test.repo, &["add", "."]).unwrap();
    git::run(&test.repo, &["commit", "--quiet", "-m", "Shop"]).unwrap();
    test
}

fn paths(snapshot: &Snapshot) -> Vec<&str> {
    snapshot.files.iter().map(|file| file.path.as_str()).collect()
}

#[test]
fn reads_definitions_docs_and_imports_in_rust() {
    let file = languages::read(Lang::Rust, LIB);
    assert_eq!(file.about.as_deref(), Some("The shop: carts and orders."));
    assert_eq!(file.imports, ["self::cart", "crate::cart::Cart"]);
    let found: Vec<(&str, Kind, u32, u32)> = file.symbols.iter().map(|symbol| (symbol.name.as_str(), symbol.kind, symbol.start, symbol.end)).collect();
    assert_eq!(
        found,
        [
            ("cart", Kind::Module, 3, 3),
            ("MAX_ITEMS", Kind::Constant, 8, 8),
            ("Order", Kind::Struct, 12, 14),
            ("Order", Kind::Impl, 16, 21),
            ("total_with_vat", Kind::Method, 18, 20),
            ("checkout", Kind::Function, 23, 27),
        ]
    );
    let order = &file.symbols[2];
    assert_eq!(order.doc.as_deref(), Some("An order a customer placed."), "the doc above its attributes");
    assert_eq!(order.signature, "pub struct Order");
    let method = &file.symbols[4];
    assert_eq!(method.signature, "pub fn total_with_vat(&self) -> u32");
    assert_eq!(method.parent, Some(3), "inside its impl");
    assert_eq!(file.symbols[5].doc, None, "the comment inside it isn't its doc");
}

#[test]
fn reads_definitions_docs_and_imports_in_php() {
    let file = languages::read(
        Lang::Php,
        "<?php\n\n/**\n * Orders placed in the webshop.\n */\n\nnamespace App\\Models;\n\nuse App\\Enums\\OrderStatus;\nuse App\\Models\\Concerns\\{HasUuid, Searchable as Search};\n\n/**\n * An order a customer placed.\n *\n * @property int $id\n */\n#[ObservedBy(OrderObserver::class)]\nclass Order extends Model\n{\n    /** The customer who placed it. */\n    public function customer(): BelongsTo\n    {\n        return $this->belongsTo(Customer::class);\n    }\n}\n",
    );
    assert_eq!(file.about.as_deref(), Some("Orders placed in the webshop."));
    assert_eq!(file.imports, ["App\\Enums\\OrderStatus", "App\\Models\\Concerns\\HasUuid", "App\\Models\\Concerns\\Searchable"]);
    let class = file.symbols.iter().find(|symbol| symbol.name == "Order").unwrap();
    assert_eq!((class.kind, class.signature.as_str(), class.doc.as_deref()), (Kind::Class, "class Order extends Model", Some("An order a customer placed.")));
    let method = file.symbols.iter().find(|symbol| symbol.name == "customer").unwrap();
    assert_eq!((method.kind, method.doc.as_deref()), (Kind::Method, Some("The customer who placed it.")));
}

#[test]
fn reads_definitions_docs_and_imports_in_typescript_and_javascript() {
    let source = "// The admin app's entry point.\nimport { api } from './lib/api';\nexport { Button } from '@/components/Button';\n\n/** A shop's settings. */\nexport interface Settings { name: string }\n\nexport type Id = string;\n\n/** Load everything. */\nexport const fetchAll = async (id: Id): Promise<void> => {\n    const inner = () => 1;\n};\n\nexport class Store {\n    /** Load it. */\n    async load(): Promise<void> {}\n}\n\nexport const VERSION = '1';\n";
    let file = languages::read(Lang::TypeScript, source);
    assert_eq!(file.about.as_deref(), Some("The admin app's entry point."));
    assert_eq!(file.imports, ["./lib/api", "@/components/Button"]);
    let found: Vec<(&str, Kind)> = file.symbols.iter().map(|symbol| (symbol.name.as_str(), symbol.kind)).collect();
    assert_eq!(
        found,
        [("Settings", Kind::Interface), ("Id", Kind::Type), ("fetchAll", Kind::Function), ("Store", Kind::Class), ("load", Kind::Method), ("VERSION", Kind::Constant)]
    );
    assert_eq!(file.symbols[2].doc.as_deref(), Some("Load everything."), "the doc above the export");
    assert_eq!(file.symbols[5].signature, "export const VERSION = '1'");

    let tsx = languages::read(Lang::Tsx, "export function App() { return <div />; }\n");
    assert_eq!(tsx.symbols[0].name, "App");
    let script = languages::read(Lang::JavaScript, "const lib = require('./lib');\nclass Cart { add() {} }\n");
    assert_eq!(script.imports, ["./lib"]);
    assert_eq!(script.symbols.iter().map(|symbol| symbol.name.as_str()).collect::<Vec<_>>(), ["lib", "Cart", "add"]);
}

const PAYING: &str = "import { test } from 'vitest';

const till = open();

// A customer who changes their mind.
test('pays back, in full: \"at once\"', async () => {
    const inner = () => 1;
});

describe('refunds', () => {
    const rate = () => 2;
    it.skip(`keeps   the receipt`, { timeout: 5 }, function () {});
    test.each([
        [1, 2],
    ])('adds %s', (a) => {});
    test.describe('late', () => {});
});

pattern.test('a string', () => {});
test('has no body');
";

#[test]
fn a_test_with_a_title_is_a_definition_and_what_groups_tests_a_module() {
    for lang in [Lang::TypeScript, Lang::Tsx, Lang::JavaScript] {
        let file = languages::read(lang, PAYING);
        let found: Vec<(&str, Kind, u32, u32, Option<u32>)> =
            file.symbols.iter().map(|symbol| (symbol.name.as_str(), symbol.kind, symbol.start, symbol.end, symbol.parent)).collect();
        assert_eq!(
            found,
            [
                ("till", Kind::Constant, 3, 3, None),
                ("pays back, in full: \"at once\"", Kind::Test, 6, 8, None),
                ("refunds", Kind::Module, 10, 17, None),
                ("rate", Kind::Function, 11, 11, Some(2)),
                ("keeps the receipt", Kind::Test, 12, 12, Some(2)),
                ("adds %s", Kind::Test, 13, 15, Some(2)),
                ("late", Kind::Module, 16, 16, Some(2)),
            ],
            "what's inside a test is left out"
        );
        assert_eq!(file.symbols[1].doc.as_deref(), Some("A customer who changes their mind."));
        assert_eq!((file.symbols[4].signature.as_str(), file.symbols[5].signature.as_str()), ("it.skip('keeps the receipt')", "test.each('adds %s')"), "without its table");
    }
    let php = languages::read(
        Lang::Php,
        "<?php\n\ndescribe('refunds', function () {\n    it('pays back', function () {\n        $sum = 1;\n    })->with([1, 2]);\n    test(\"keeps it\", fn () => expect(true)->toBeTrue());\n});\nit('has no body');\n",
    );
    let found: Vec<(&str, Kind, u32, u32)> = php.symbols.iter().map(|symbol| (symbol.name.as_str(), symbol.kind, symbol.start, symbol.end)).collect();
    assert_eq!(found, [("refunds", Kind::Module, 3, 8), ("pays back", Kind::Test, 4, 6), ("keeps it", Kind::Test, 7, 7)]);
    assert_eq!(php.symbols[1].signature, "it('pays back')");
}

#[tokio::test]
async fn a_test_is_found_by_its_title_but_never_crowds_out_what_is_named() {
    let test = project("titles");
    std::fs::create_dir_all(test.repo.join("e2e")).unwrap();
    std::fs::write(test.repo.join("e2e/pay.e2e.ts"), PAYING).unwrap();
    std::fs::write(
        test.repo.join("e2e/total.e2e.ts"),
        "import { sum } from '../src/sum';\ntest('the total is right', () => {\n    sum();\n    sum();\n});\ntest('the total is kept', () => {});\n",
    )
    .unwrap();
    std::fs::write(test.repo.join("src/sum.ts"), "export function sum() {}\n").unwrap();
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();

    for title in ["pays back, in full: \"at once\"", "Pays back, in full", "in full: \"at"] {
        let found = lookup::definitions(&snapshot, title, None).unwrap();
        assert!(found.starts_with("e2e/pay.e2e.ts:6-8\n     5\t// A customer who changes their mind.\n     6\ttest('pays back"), "{title}: {found}");
        assert!(!found.contains("Used by"), "nothing uses a test: {found}");
    }
    assert!(lookup::definitions(&snapshot, "keeps the receipt", None).unwrap().contains("it.skip(`keeps   the receipt`"), "however its title is spaced");
    let total = lookup::definitions(&snapshot, "Cart::total, total", None).unwrap();
    assert!(!total.contains("e2e"), "a common word finds what's named so: {total}");
    let titles = lookup::symbols(&snapshot, "the total", None).unwrap();
    assert_eq!(titles, "e2e/total.e2e.ts:2-5 test('the total is right')\ne2e/total.e2e.ts:6 test('the total is kept')\n");
    assert!(lookup::symbols(&snapshot, "total", Some(Kind::Test)).unwrap().contains("is kept"));

    let sum = lookup::definitions(&snapshot, "sum", None).unwrap();
    assert!(sum.contains("Tested by: e2e/total.e2e.ts: “the total is right” 3\n"), "once for each test: {sum}");
    assert!(lookup::references(&snapshot, "sum", "").unwrap().contains("  3 (in test “the total is right”): sum();\n"));
    let map = lookup::map(&snapshot, "e2e").unwrap();
    assert!(map.contains("pay.e2e.ts\n  constant till, 3 tests\n") && map.contains("total.e2e.ts\n  2 tests\n") && !map.contains("pays back"), "a map counts them: {map}");
    let outline = lookup::outline(&snapshot, "e2e/pay.e2e.ts").unwrap();
    assert!(outline.contains("10-17 describe('refunds')\n  11 const rate = () => 2\n  12 it.skip('keeps the receipt')\n"), "{outline}");
}

#[test]
fn reads_definitions_docs_and_imports_in_python_and_go() {
    let python = languages::read(
        Lang::Python,
        "\"\"\"Shop helpers.\n\nMore.\n\"\"\"\nimport os\nfrom .utils import slugify\n\nMAX = 3\n\nclass Cart(Base):\n    \"\"\"A shopping cart. It holds items.\"\"\"\n\n    def add(self, item):\n        def inner():\n            pass\n        return inner\n",
    );
    assert_eq!(python.about.as_deref(), Some("Shop helpers."));
    assert_eq!(python.imports, ["os", ".utils"]);
    let found: Vec<(&str, Kind)> = python.symbols.iter().map(|symbol| (symbol.name.as_str(), symbol.kind)).collect();
    assert_eq!(found, [("MAX", Kind::Constant), ("Cart", Kind::Class), ("add", Kind::Method)], "what's inside a function is left out");
    assert_eq!(python.symbols[1].doc.as_deref(), Some("A shopping cart."));

    let go = languages::read(
        Lang::Go,
        "// Package shop serves the storefront.\npackage shop\n\nimport (\n\t\"fmt\"\n\t\"example.com/shop/cart\"\n)\n\n// Cart holds items.\ntype Cart struct {\n\tItems []string\n}\n\n// Add puts an item in.\nfunc (c *Cart) Add(item string) {\n\tfmt.Println(item)\n}\n",
    );
    assert_eq!(go.about.as_deref(), Some("Package shop serves the storefront."));
    assert_eq!(go.imports, ["fmt", "example.com/shop/cart"]);
    assert_eq!((go.symbols[0].kind, go.symbols[0].doc.as_deref()), (Kind::Struct, Some("Cart holds items.")));
    assert_eq!((go.symbols[1].kind, go.symbols[1].signature.as_str()), (Kind::Method, "func (c *Cart) Add(item string)"));
}

#[test]
fn a_summary_runs_over_wrapped_lines_up_to_its_first_full_stop() {
    let rust = languages::read(
        Lang::Rust,
        "//! The hub: a small HTTP server that gives\n//! agents tools. More about it.\n//!\n//! A second paragraph.\n\n/// Where the hub listens unless\n/// that port is taken.\nconst PORT: u16 = 2580;\n",
    );
    assert_eq!(rust.about.as_deref(), Some("The hub: a small HTTP server that gives agents tools."));
    assert_eq!(rust.symbols[0].doc.as_deref(), Some("Where the hub listens unless that port is taken."));
    let script = languages::read(Lang::JavaScript, "// Licensed under the MIT license.\n\n// The admin app's\n// entry point.\nimport x from './x';\n");
    assert_eq!(script.about.as_deref(), Some("The admin app's entry point."), "past the licence");
}

#[test]
fn each_constant_of_a_declaration_that_defines_several_is_listed() {
    let names = |file: &languages::FileSymbols| file.symbols.iter().map(|symbol| (symbol.name.clone(), symbol.kind, symbol.parent)).collect::<Vec<_>>();
    let php = languages::read(Lang::Php, "<?php\n\nconst A = 1, B = 2;\n\nclass Order\n{\n    /** Statuses. */\n    public const OPEN = 'open', PAID = 'paid';\n}\n");
    assert_eq!(
        names(&php),
        [
            ("A".into(), Kind::Constant, None),
            ("B".into(), Kind::Constant, None),
            ("Order".into(), Kind::Class, None),
            ("OPEN".into(), Kind::Constant, Some(2)),
            ("PAID".into(), Kind::Constant, Some(2)),
        ],
        "side by side, neither inside the other"
    );
    assert_eq!(php.symbols[4].doc.as_deref(), Some("Statuses."), "the declaration's doc is each one's");
    let go = languages::read(Lang::Go, "package shop\n\nconst A, B = 1, 2\n\nconst (\n\tC = 3\n\tD, E = 4, 5\n\tF int = C\n)\n");
    assert_eq!(go.symbols.iter().map(|symbol| symbol.name.as_str()).collect::<Vec<_>>(), ["A", "B", "C", "D", "E", "F"], "not the C its value names");
    assert!(go.symbols.iter().all(|symbol| symbol.parent.is_none()));
}

#[test]
fn a_python_import_from_its_own_package_names_the_modules_it_imports() {
    let source = "from . import utils, money as m\nfrom .. import *\nfrom .cart import Cart\n";
    assert_eq!(languages::read(Lang::Python, source).imports, [".utils", ".money", "..", ".cart"]);

    let file = |path: &str, source: &str| IndexedFile { path: path.into(), symbols: Arc::new(languages::read(Lang::Python, source)) };
    let snapshot = Snapshot {
        folder: PathBuf::from("/nowhere"),
        files: vec![file("shop/__init__.py", "def helper(): pass\n"), file("shop/checkout.py", "from . import utils, helper\n"), file("shop/utils.py", "")],
        left_out: 0,
        fresh: 0,
    };
    let links: Vec<(u32, u32, Vec<String>)> = graph::graph(&snapshot).imports.into_iter().map(|import| (import.from, import.to, import.names)).collect();
    assert_eq!(links, [(1, 0, vec!["helper".to_string()]), (1, 2, vec!["utils".to_string()])], "the module, or what the package's __init__.py defines");
}

#[test]
fn finding_definitions_stops_at_its_time_limit_and_then_keeps_none_of_them() {
    let source = format!("// Brackets.\nfunction a() {{}}\n{}", "(".repeat(8_000));
    let (cut, finished) = languages::read_within(Lang::JavaScript, &source, Duration::ZERO);
    assert!(!finished);
    assert_eq!((cut.about.as_deref(), cut.symbols.len(), cut.imports.len(), cut.lines), (Some("Brackets."), 0, 0, 3), "what it's for, not some of what it defines");

    // Hours without a limit.
    let started = Instant::now();
    let (_, finished) = languages::read_within(Lang::JavaScript, &"(".repeat(500_000), Duration::from_secs(1));
    assert!(!finished && started.elapsed() < Duration::from_secs(60), "took {:?}", started.elapsed());

    let (whole, finished) = languages::read_within(Lang::Rust, LIB, languages::MAX_QUERY_TIME);
    assert!(finished && whole == languages::read(Lang::Rust, LIB));
}

#[test]
fn a_python_docstring_after_a_licence_comment_is_what_the_file_is_for() {
    let python = languages::read(Lang::Python, "# Copyright 2026 Vulpo. Licensed under the MIT license.\n\n\"\"\"Import the shop's orders.\"\"\"\nimport os\n");
    assert_eq!(python.about.as_deref(), Some("Import the shop's orders."));
}

#[test]
fn a_scripts_shebang_line_isnt_what_the_file_is_for() {
    let python = languages::read(Lang::Python, "#!/usr/bin/env python3\n\"\"\"Import the shop's orders.\"\"\"\nimport os\n");
    assert_eq!(python.about.as_deref(), Some("Import the shop's orders."));
    let commented = languages::read(Lang::Python, "#!/usr/bin/env python3\n# Import the shop's orders.\nimport os\n");
    assert_eq!(commented.about.as_deref(), Some("Import the shop's orders."));
    let script = languages::read(Lang::JavaScript, "#!/usr/bin/env node\n// Build the admin app.\nimport x from './x';\n");
    assert_eq!(script.about.as_deref(), Some("Build the admin app."));
}

#[test]
fn knows_each_language_by_its_files_and_leaves_templates_out() {
    assert_eq!(Lang::of("src/main.rs"), Some(Lang::Rust));
    assert_eq!(Lang::of("ui/app.tsx"), Some(Lang::Tsx));
    assert_eq!(Lang::of("vite.config.mjs"), Some(Lang::JavaScript));
    assert_eq!(Lang::of("app/Models/Order.php"), Some(Lang::Php));
    assert_eq!(Lang::of("resources/views/order.blade.php"), None);
    assert_eq!(Lang::of("README.md"), None);
    assert_eq!(Lang::of("Makefile"), None);
}

#[tokio::test]
async fn maps_committed_changed_and_new_files_but_not_ignored_or_deleted_ones() {
    let test = project("files");
    let maps = CodeMaps::new(test.root.join("maps"));
    let first = maps.snapshot("shop", &test.repo).await.unwrap();
    assert_eq!(paths(&first), ["src/cart.rs", "src/lib.rs"], "readme.md isn't code and target/ is ignored");

    std::fs::write(test.repo.join("src/cart.rs"), format!("{CART}\npub fn empty() -> Cart {{ Cart {{ items: Vec::new() }} }}\n")).unwrap();
    std::fs::write(test.repo.join("src/payment.rs"), "pub struct Payment;\n").unwrap();
    std::fs::remove_file(test.repo.join("src/lib.rs")).unwrap();
    let later = maps.snapshot("shop", &test.repo).await.unwrap();
    assert_eq!(paths(&later), ["src/cart.rs", "src/payment.rs"]);
    assert_eq!(later.fresh, 2, "only the changed and the new file are read");
    assert!(later.files[0].symbols.symbols.iter().any(|symbol| symbol.name == "empty"), "the uncommitted change is in the map");
}

#[tokio::test]
async fn a_worktree_shares_its_projects_map_and_only_new_content_is_read() {
    let test = project("worktree");
    let maps = CodeMaps::new(test.root.join("maps"));
    assert_eq!(maps.snapshot("shop", &test.repo).await.unwrap().fresh, 2);

    let worktree = test.worktree("agent");
    git::create_worktree(&test.repo, &worktree, "vixen/agent", "main").unwrap();
    let shared = maps.snapshot("shop", &worktree).await.unwrap();
    assert_eq!((shared.fresh, paths(&shared)), (0, vec!["src/cart.rs", "src/lib.rs"]), "the same content is known already");

    std::fs::write(worktree.join("src/lib.rs"), format!("{LIB}\npub fn refund() {{}}\n")).unwrap();
    let changed = maps.snapshot("shop", &worktree).await.unwrap();
    assert_eq!(changed.fresh, 1);
    let project = maps.snapshot("shop", &test.repo).await.unwrap();
    assert_eq!(project.fresh, 0);
    assert!(!project.files[1].symbols.symbols.iter().any(|symbol| symbol.name == "refund"), "the project's own folder doesn't see the worktree's change");
}

#[tokio::test]
async fn a_saved_map_is_used_after_a_restart_and_one_in_another_format_is_read_again() {
    let test = project("saved");
    let folder = test.root.join("maps");
    assert_eq!(CodeMaps::new(folder.clone()).snapshot("shop", &test.repo).await.unwrap().fresh, 2);
    assert!(folder.join("shop.json").is_file());
    assert_eq!(CodeMaps::new(folder.clone()).snapshot("shop", &test.repo).await.unwrap().fresh, 0, "Vixen restarted");

    std::fs::write(folder.join("shop.json"), r#"{"format": 0, "files": {}}"#).unwrap();
    assert_eq!(CodeMaps::new(folder.clone()).snapshot("shop", &test.repo).await.unwrap().fresh, 2);
    std::fs::write(folder.join("shop.json"), "not json").unwrap();
    assert_eq!(CodeMaps::new(folder).snapshot("shop", &test.repo).await.unwrap().fresh, 2, "a damaged map is made again");
}

#[tokio::test]
async fn hashing_new_files_runs_no_filter_the_repository_sets_and_keeps_what_it_read() {
    let test = project("filters");
    let ran = test.root.join("filter-ran");
    let git = |args: &[&str]| assert!(std::process::Command::new("git").args(args).current_dir(&test.repo).status().unwrap().success());
    git(&["config", "filter.mark.clean", &format!("touch '{}'; cat", ran.display())]);
    std::fs::write(test.repo.join(".gitattributes"), "src/shipping.rs filter=mark\n").unwrap();
    std::fs::write(test.repo.join("src/shipping.rs"), "pub fn ship() {}\n").unwrap();
    let folder = test.root.join("maps");
    let first = CodeMaps::new(folder.clone()).snapshot("shop", &test.repo).await.unwrap();
    assert!(paths(&first).contains(&"src/shipping.rs"));
    assert!(!ran.exists(), "the clean filter ran");
    assert_eq!(CodeMaps::new(folder).snapshot("shop", &test.repo).await.unwrap().fresh, 0, "the new file was kept");
}

#[tokio::test]
async fn a_folder_outside_git_gets_a_message_that_says_why() {
    let folder = std::env::temp_dir().join(format!("vixen-code-map-no-git-{}", std::process::id()));
    std::fs::create_dir_all(&folder).unwrap();
    let error = CodeMaps::new(folder.join("maps")).snapshot("loose", &folder).await.err().unwrap();
    assert!(error.starts_with("Vixen's code map needs the project to be a git repository"), "{error}");
    let _ = std::fs::remove_dir_all(&folder);
}

#[tokio::test]
async fn the_map_lists_folders_and_files_with_what_they_are_for() {
    let test = project("map");
    std::fs::create_dir_all(test.repo.join("ui/views")).unwrap();
    std::fs::write(test.repo.join("ui/index.ts"), "// The window's code.\nexport function start() {}\n").unwrap();
    std::fs::write(test.repo.join("ui/views/cart.ts"), "export class CartView {}\n").unwrap();
    let maps = CodeMaps::new(test.root.join("maps"));
    let first = lookup::map(&maps.snapshot("shop", &test.repo).await.unwrap(), "").unwrap();
    assert!(first.starts_with("The project: 4 files (Rust 2, TypeScript 2)\nVixen read 4 files just now;"), "{first}");
    let snapshot = maps.snapshot("shop", &test.repo).await.unwrap();

    let whole = lookup::map(&snapshot, "").unwrap();
    assert!(whole.starts_with("The project: 4 files (Rust 2, TypeScript 2)\n\nFolders:"), "{whole}");
    assert!(whole.contains("src/ (2 files): The shop: carts and orders.\n"), "a folder says what its lib.rs says: {whole}");
    assert!(whole.contains("ui/ (2 files): The window's code.\n  views/ (1 file)\n"), "{whole}");

    let src = lookup::map(&snapshot, "./src/").unwrap();
    assert!(src.contains("lib.rs: The shop: carts and orders.\n  struct Order, constant MAX_ITEMS, function checkout\n"), "types first, no modules or impls: {src}");
    assert!(src.contains("cart.rs: Carts.\n  struct Cart\n"), "{src}");
    let absolute = lookup::map(&snapshot, &test.repo.join("src").display().to_string()).unwrap();
    assert_eq!(absolute, src, "the folder's own path works too");

    assert!(lookup::map(&snapshot, "src/lib.rs").unwrap().starts_with("src/lib.rs (Rust, 27 lines)"), "a file's map is its outline");
    let missing = lookup::map(&snapshot, "docs").unwrap_err();
    assert!(missing.starts_with("The code map has nothing at docs."), "{missing}");
}

#[tokio::test]
async fn a_php_class_is_one_line_in_the_map_and_a_variable_of_the_same_name_is_no_use_of_it() {
    let test = TestRepo::new("code-map-php");
    std::fs::create_dir_all(test.repo.join("app/Models")).unwrap();
    std::fs::write(
        test.repo.join("app/Models/Order.php"),
        "<?php\n\nnamespace App\\Models;\n\n/** An order a customer placed. */\nclass Order\n{\n    public function customerName(): string\n    {\n        return 'Ann';\n    }\n}\n",
    )
    .unwrap();
    std::fs::write(
        test.repo.join("app/Receipt.php"),
        "<?php\n\nnamespace App;\n\nuse App\\Models\\Order;\n\nfunction receipt(Order $order): string\n{\n    $customerName = $order->customerName();\n    return $customerName;\n}\n",
    )
    .unwrap();
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    let models = lookup::map(&snapshot, "app/Models").unwrap();
    assert!(models.contains("\nOrder.php: class Order // An order a customer placed.\n"), "{models}");
    let uses = lookup::references(&snapshot, "customerName", "").unwrap();
    assert!(uses.starts_with("“customerName” is used once in 1 file") && uses.contains("  9 (in function receipt): $customerName = $order->customerName();"), "{uses}");
    assert_eq!(
        lookup::related(&snapshot, "app/Receipt.php").unwrap(),
        "app/Receipt.php imports from 1 file in the project:\n  app/Models/Order.php (Order)\nNo file in the project imports it."
    );
}

#[tokio::test]
async fn an_outline_nests_definitions_with_their_lines_and_docs() {
    let test = project("outline");
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    let outline = lookup::outline(&snapshot, "src/lib.rs").unwrap();
    assert_eq!(
        outline,
        "src/lib.rs (Rust, 27 lines): The shop: carts and orders.\n\
         3 mod cart\n\
         8 pub const MAX_ITEMS: usize = 50 // The most items one cart holds.\n\
         12-14 pub struct Order // An order a customer placed.\n\
         16-21 impl Order\n  18-20 pub fn total_with_vat(&self) -> u32 // What it costs, VAT included.\n\
         23-27 pub fn checkout(cart: &Cart) -> Order\n"
    );
}

#[tokio::test]
async fn an_outline_shows_a_files_module_of_tests_as_one_line() {
    let test = project("outline-tests");
    std::fs::write(test.repo.join("src/sum.rs"), "pub fn sum() {}\n\nmod tests {\n    fn one() {}\n    mod deeper {\n        fn two() {}\n    }\n}\n\npub fn after() {}\n")
        .unwrap();
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    assert_eq!(lookup::outline(&snapshot, "src/sum.rs").unwrap(), "src/sum.rs (Rust, 10 lines)\n1 pub fn sum()\n3-8 mod tests (3 definitions, not listed)\n10 pub fn after()\n");
    assert!(lookup::symbols(&snapshot, "two", None).unwrap().contains("src/sum.rs:6"), "each is still found by name");
}

#[tokio::test]
async fn a_lookup_stands_in_for_reading_the_file_it_describes_or_the_files_its_definitions_are_in() {
    let test = project("stands-in");
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    assert_eq!(lookup::stands_in_for(&snapshot, "code_outline", "./src/lib.rs", "", None), ["src/lib.rs"]);
    assert_eq!(lookup::stands_in_for(&snapshot, "code_related", "src/cart.rs", "", None), ["src/cart.rs"]);
    assert_eq!(lookup::stands_in_for(&snapshot, "code_symbols", "", "total", None), ["src/cart.rs"], "only the best match's file: the one it would have opened");
    assert_eq!(lookup::stands_in_for(&snapshot, "code_symbols", "", "Order", Some(Kind::Struct)), ["src/lib.rs"]);
    assert_eq!(lookup::stands_in_for(&snapshot, "code_symbols", "", "Order, Cart, checkout", None), ["src/lib.rs"], "one file for a search of several names");
    assert!(lookup::stands_in_for(&snapshot, "code_outline", "src", "", None).is_empty(), "an outline of a folder is its map");
    assert!(lookup::stands_in_for(&snapshot, "code_map", "", "", None).is_empty());
    assert!(lookup::stands_in_for(&snapshot, "code_references", "", "Cart", None).is_empty(), "grepping costs about as much");
}

#[tokio::test]
async fn symbols_are_found_by_name_part_of_one_their_type_or_their_kind() {
    let test = project("symbols");
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    let total = lookup::symbols(&snapshot, "total", None).unwrap();
    assert_eq!(
        total, "src/cart.rs:9-11 pub fn total(&self) -> u32 (in impl Cart)\nsrc/lib.rs:18-20 pub fn total_with_vat(&self) -> u32 (in impl Order) // What it costs, VAT included.\n",
        "the exact name first"
    );
    assert!(lookup::symbols(&snapshot, "Order::total", None).unwrap().starts_with("src/lib.rs:18-20 pub fn total_with_vat"), "only Order's");
    assert_eq!(lookup::symbols(&snapshot, "order", Some(Kind::Struct)).unwrap(), "src/lib.rs:12-14 pub struct Order // An order a customer placed.\n");
    assert!(lookup::symbols(&snapshot, "refund", None).unwrap().starts_with("Nothing named like “refund” is defined"));
}

#[tokio::test]
async fn definitions_answer_with_the_code_of_several_names_at_once() {
    let test = project("definitions");
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    assert_eq!(
        lookup::definitions(&snapshot, "MAX_ITEMS, Order::total_with_vat, refund", None).unwrap(),
        "src/lib.rs:8\n     7\t/// The most items one cart holds.\n     8\tpub const MAX_ITEMS: usize = 50;\nUsed by: nothing found by its name.\n\n\
         src/lib.rs:18-20 (in impl Order)\n    17\t    /// What it costs, VAT included.\n    18\t    pub fn total_with_vat(&self) -> u32 {\n    19\t        self.total * 121 / 100\n    20\t    }\nUsed by: nothing found by its name.\n\n\
         Nothing named like “refund” is defined in the mapped files. Grep finds it in other files and in text.\n"
    );
    let order = lookup::definitions(&snapshot, "Order", None).unwrap();
    assert!(order.contains("    11\t#[derive(Debug)]\n    12\tpub struct Order {"), "with its attributes: {order}");
    assert!(order.contains("Named alike:\nsrc/lib.rs:16-21 impl Order\n") && !order.contains("121 / 100"), "its impl is listed, not shown: {order}");
    assert!(lookup::definitions(&snapshot, "Order", Some(Kind::Impl)).unwrap().contains("121 / 100"), "unless asked for by kind");
    let again = lookup::definitions(&snapshot, "checkout, checkout", None).unwrap();
    assert_eq!(again.matches("let label").count(), 1, "code is shown once: {again}");
    assert!(again.ends_with("src/lib.rs:23-27 is in the code above.\n"), "{again}");
    assert!(lookup::definitions(&snapshot, " , ", None).is_err());
}

#[tokio::test]
async fn definitions_list_what_a_vague_name_finds_and_show_a_part_of_one_only_a_single_definition_has() {
    let test = project("definitions-vague");
    let many: String = (0..4).map(|at| format!("pub struct S{at};\nimpl S{at} {{\n    pub fn new() -> Self {{ Self }}\n}}\n")).collect();
    std::fs::write(test.repo.join("src/many.rs"), many).unwrap();
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    let vague = lookup::definitions(&snapshot, "new", None).unwrap();
    assert!(!vague.contains("{ Self }") && vague.ends_with("Give a whole name, or Type::name, to get its code.\n"), "{vague}");
    assert!(lookup::definitions(&snapshot, "S2::new", None).unwrap().contains("{ Self }"));
    assert!(lookup::definitions(&snapshot, "total", None).unwrap().contains("self.items.iter().sum()"));
    assert!(lookup::definitions(&snapshot, "with_vat", None).unwrap().contains("121 / 100"), "the only one named so");
}

#[tokio::test]
async fn definitions_stop_at_a_limit_and_say_where_to_read_on() {
    let test = project("definitions-long");
    let long = |name: &str| format!("pub fn {name}() {{\n{}}}\n", "    // One more line of what this step does.\n".repeat(400));
    let class = format!("export class Till {{\n{}}}\n", (0..60).map(|at| format!("    pay{at}() {{\n{}    }}\n", "        this.count += 1;\n".repeat(10))).collect::<String>());
    std::fs::write(test.repo.join("src/long.rs"), ["one", "two", "three"].map(long).concat()).unwrap();
    std::fs::write(test.repo.join("src/till.ts"), class).unwrap();
    std::fs::write(test.repo.join("src/wide.rs"), format!("pub const WIDE: &str = \"{}\";\n", "x".repeat(50_000))).unwrap();
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();

    let one = lookup::definitions(&snapshot, "one", None).unwrap();
    assert!(one.chars().count() < 8_200, "{}", one.chars().count());
    let last: usize = one.lines().rfind(|line| line.contains('\t')).unwrap().split_whitespace().next().unwrap().parse().unwrap();
    assert!(one.contains(&format!("… {} more lines. Read on with offset {}.\n", 402 - last, last + 1)), "{one}");
    let all = lookup::definitions(&snapshot, "one, two, three", None).unwrap();
    assert!(all.chars().count() < 16_600, "{}", all.chars().count());
    assert!(all.contains("src/long.rs:805-1206"), "one there's no room for still says where it is: {all}");

    let till = lookup::definitions(&snapshot, "Till", None).unwrap();
    assert!(till.contains("It's too long to show here. It has:\n") && till.contains("pay0()") && till.contains("… and 20 more."), "a long class lists its methods: {till}");
    assert!(!till.contains("this.count"));
    assert!(lookup::definitions(&snapshot, "WIDE", None).unwrap().chars().count() < 700, "a very long line is cut");
}

#[tokio::test]
async fn several_definitions_share_the_room_so_a_long_one_leaves_the_others_theirs() {
    let test = project("definitions-share");
    let long = |name: &str, lines: usize| format!("pub fn {name}() {{\n{}}}\n", "    // One more line of what this step does.\n".repeat(lines));
    std::fs::write(test.repo.join("src/long.rs"), [long("huge", 400), long("vast", 400), long("middle", 60), long("small", 5)].concat()).unwrap();
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    let all = lookup::definitions(&snapshot, "huge, vast, huge, middle, small", None).unwrap();
    assert!(!all.contains("no room left") && all.chars().count() < 16_800, "{all}");
    let shown = |name: &str| all.split("\n\n").find(|part| part.contains(&format!("pub fn {name}()"))).unwrap();
    assert!(!shown("middle").contains("more lines") && !shown("small").contains("more lines"), "what fits is whole, even asked for last: {all}");
    let lines = |name: &str| shown(name).matches("One more line").count();
    assert!(lines("huge") > 100 && lines("huge").abs_diff(lines("vast")) <= 1, "the long ones get the rest: {} and {}", lines("huge"), lines("vast"));
}

#[tokio::test]
async fn definitions_never_show_another_definitions_lines_after_the_file_changed() {
    let test = project("definitions-changed");
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    std::fs::write(test.repo.join("src/cart.rs"), format!("{}{CART}", "// New.\n".repeat(9))).unwrap();
    let moved = lookup::definitions(&snapshot, "Cart::total", None).unwrap();
    assert!(moved.contains("Look it up again") && !moved.contains('\t'), "{moved}");
    std::fs::remove_file(test.repo.join("src/cart.rs")).unwrap();
    assert!(lookup::definitions(&snapshot, "Cart::total", None).unwrap().contains("Look it up again"), "nor when it's gone");
}

const REFUNDS: &str = "use crate::cart::Cart;

pub struct Till;

impl Till {
    /// Pays a customer back.
    pub fn refund(&self, cart: &Cart) -> u32 {
        let list = Vec::new();
        list.push(1);
        self.note(cart.total());
        round_up(cart.total())
    }

    fn note(&self, amount: u32) {}
}

fn round_up(amount: u32) -> u32 {
    amount
}

mod tests {
    fn refunds_the_total() {
        Till.refund(&cart);
    }
}
";

#[tokio::test]
async fn a_definition_says_what_uses_and_tests_it_and_what_it_calls() {
    let test = project("links");
    std::fs::create_dir_all(test.repo.join("tests")).unwrap();
    std::fs::write(test.repo.join("src/refunds.rs"), REFUNDS).unwrap();
    std::fs::write(test.repo.join("tests/shop.rs"), "fn pays_back() {\n    till.refund(&cart);\n}\n").unwrap();
    // Another language's code of the same name is no use of it.
    std::fs::write(test.repo.join("src/till.ts"), "export function pay() {\n    refund();\n}\n").unwrap();
    // Nor is another type's.
    std::fs::write(test.repo.join("src/other.rs"), "pub struct Bank;\nimpl Bank {\n    pub fn push() {}\n}\nfn later() {\n    Bank::refund();\n}\n").unwrap();
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();

    let refund = lookup::definitions(&snapshot, "Till::refund", None).unwrap();
    assert!(refund.contains("\nUsed by: only tests.\nTested by: src/refunds.rs: refunds_the_total 23; tests/shop.rs: pays_back 2\n"), "{refund}");
    assert!(refund.contains("\nCalls: src/refunds.rs: Till::note 14, round_up 17; src/cart.rs: Cart::total 9\n"), "each once, and no list's own push: {refund}");
    let total = lookup::definitions(&snapshot, "Cart::total", None).unwrap();
    assert!(total.contains("\nUsed by: src/lib.rs: checkout 26; src/refunds.rs: Till::refund 10\n") && !total.contains("Calls:"), "{total}");
    let cart = lookup::definitions(&snapshot, "Cart", Some(Kind::Struct)).unwrap();
    assert!(cart.contains("Used by: src/cart.rs: Cart 8; src/lib.rs: checkout 23; src/refunds.rs: Till::refund 7\n"), "not where it's imported: {cart}");
    assert!(lookup::definitions(&snapshot, "Till::note, pay", None).unwrap().contains("Used by: nothing found by its name.\n"), "pay is used nowhere");
}

#[tokio::test]
async fn a_definition_used_in_many_places_names_a_few_and_counts_the_rest() {
    let test = project("links-many");
    let users: String = (0..30).map(|at| format!("fn user_{at}(cart: Cart) {{}}\n")).collect();
    std::fs::write(test.repo.join("src/users.rs"), format!("{users}pub struct Order;\n")).unwrap();
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    let cart = lookup::definitions(&snapshot, "Cart", None).unwrap();
    assert!(cart.contains("user_5 6; and 24 more\n"), "{cart}");
    let order = lookup::definitions(&snapshot, "Order", None).unwrap();
    assert!(order.contains("Used by (or another of the 2 named Order): "), "a name two share says so: {order}");
}

#[tokio::test]
async fn calls_are_found_in_every_language_and_only_when_one_definition_can_be_meant() {
    let test = project("links-languages");
    let write = |path: &str, text: &str| std::fs::write(test.repo.join(path), text).unwrap();
    write("src/a.ts", "class Till {\n    pay() {\n        this.note();\n        helper();\n        twice();\n    }\n    note() {}\n}\nfunction helper() {}\n");
    write("src/b.ts", "export function twice() {}\n");
    write("src/c.ts", "export function twice() {}\n");
    write(
        "src/Till.php",
        "<?php\nclass Till {\n    public function charge() {\n        $this->write_down();\n        Money::round_off();\n    }\n    private function write_down() {}\n}\nclass Money {\n    public static function round_off() {}\n}\n",
    );
    write("src/till.py", "class Till:\n    def settle(self):\n        self.note_it()\n        close_up()\n\n    def note_it(self):\n        pass\n\ndef close_up():\n    pass\n");
    write("src/till.go", "package shop\n\nfunc Settle() {\n\tcloseUp()\n}\n\nfunc closeUp() {}\n");
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    for (name, calls) in [
        ("pay", "Calls: src/a.ts: Till::note 7, helper 9\n"),
        ("charge", "Calls: src/Till.php: Till::write_down 7, Money::round_off 10\n"),
        ("Till::settle", "Calls: src/till.py: Till::note_it 6, close_up 9\n"),
    ] {
        let answer = lookup::definitions(&snapshot, name, None).unwrap();
        assert!(answer.contains(calls), "{name}: {answer}");
    }
    assert!(lookup::definitions(&snapshot, "Settle", None).unwrap().contains("Calls: src/till.go: closeUp 7\n"));
}

#[tokio::test]
async fn a_name_that_only_looks_the_same_is_no_call_or_use() {
    let test = project("links-lookalikes");
    let write = |path: &str, text: &str| std::fs::write(test.repo.join(path), text).unwrap();
    write("src/tools.rs", "pub fn settle() {}\npub fn index() {}\npub fn wrap_up() {}\npub fn shut() {}\n");
    write(
        "src/desk.rs",
        "use crate::tools::{self, wrap_up};\n\npub struct Desk;\nimpl Desk {\n    pub fn tidy(&self) {\n        let index = |at| at;\n        index(1);\n        list.settle();\n        // Then the rest.\n        wrap_up();\n        tools::shut();\n    }\n}\nfn later() {\n    let tidy = 1;\n    show(tidy);\n}\nfn now() {\n    desk\n        .tidy();\n}\n",
    );
    write("src/some.test.ts", "function some() {}\nfunction every() {}\n");
    write("src/graph-logic.ts", "export function layOut() {}\n");
    write("src/view.ts", "import * as GraphLogic from './graph-logic';\nexport function draw() {\n    list.some();\n    every();\n    GraphLogic.layOut();\n}\n");
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    let answer = |name: &str| lookup::definitions(&snapshot, name, None).unwrap();

    let tidy = answer("tidy");
    assert!(tidy.contains("\nCalls: src/tools.rs: wrap_up 3, shut 4\n"), "not a local function nor a list's method, and a comment's full stop is no dot: {tidy}");
    assert!(tidy.contains("\nUsed by: src/desk.rs: now 20\n"), "a variable of that name is no use of a method: {tidy}");
    assert!(answer("settle").contains("Used by: nothing found by its name.\n"), "a method call is no use of a function");
    let draw = answer("draw");
    assert!(draw.contains("\nCalls: src/graph-logic.ts: layOut 1\n"), "only what it imports, by its module's name too: {draw}");
}

#[tokio::test]
async fn a_question_finds_the_code_it_is_about_and_lists_what_else_is_likely() {
    let test = project("search");
    std::fs::create_dir_all(test.repo.join("tests")).unwrap();
    std::fs::write(test.repo.join("src/refunds.rs"), REFUNDS).unwrap();
    std::fs::write(test.repo.join("tests/refund.rs"), "/// Pays a customer back.\nfn customer_refund() {}\n").unwrap();
    let many: String = (0..12).map(|at| format!("/// Ships parcels.\nfn ship_{at}() {{}}\n")).collect();
    std::fs::write(test.repo.join("src/shipping.rs"), many).unwrap();
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();

    let refund = search::search(&snapshot, "How are customers paid back in a refund?", "").unwrap();
    assert!(refund.starts_with("src/refunds.rs:7-12 (in impl Till)\n     6\t    /// Pays a customer back.\n"), "the code before its test: {refund}");
    assert!(refund.contains("Calls: src/refunds.rs: Till::note 14") && refund.contains("tests/refund.rs:2"), "{refund}");
    let tests = search::search(&snapshot, "test of a customer refund", "").unwrap();
    assert!(tests.starts_with("tests/refund.rs:2"), "unless it asks for tests: {tests}");
    let shipping = search::search(&snapshot, "shipping parcels", "").unwrap();
    let (code, listed) = shipping.split_once("Also likely").unwrap();
    assert_eq!((code.matches("Ships parcels").count(), listed.matches("fn ship_").count()), (3, 9), "one file doesn't fill the answer: {shipping}");
    assert!(!search::search(&snapshot, "customer refund", "src/cart.rs").unwrap().contains("refunds.rs"), "only in the path asked for");
    assert!(search::search(&snapshot, "espresso machine", "").unwrap().starts_with("No definition"));
    assert!(search::search(&snapshot, "how does it do that?", "").is_err());
}

#[tokio::test]
async fn an_answer_to_a_question_stays_short_however_long_the_code_is() {
    let test = project("search-long");
    for at in 0..8 {
        let body = "    refund(customer, amount);\n".repeat(900);
        std::fs::write(test.repo.join(format!("src/long_{at}.rs")), format!("fn refund_{at}() {{\n{body}}}\n")).unwrap();
    }
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    let answer = search::search(&snapshot, "refund customer amount", "").unwrap();
    assert!(answer.chars().count() < 14_000 && answer.contains("more lines. Read on with offset"), "{}", answer.chars().count());
}

#[tokio::test]
async fn references_leave_out_comments_strings_and_definitions() {
    let test = project("references");
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    let total = lookup::references(&snapshot, "total", "").unwrap();
    assert_eq!(
        total,
        "“total” is used 3 times in 1 file (comments, strings and its definitions left out):\nsrc/lib.rs\n  13 (in struct Order): pub total: u32,\n  19 (in method total_with_vat): self.total * 121 / 100\n  26 (in function checkout): Order { total: cart.total() }\n"
    );
    let checkout = lookup::references(&snapshot, "checkout", "").unwrap();
    assert!(checkout.starts_with("“checkout” isn't used in code"), "{checkout}");
    assert!(lookup::references(&snapshot, "Cart", "src/cart.rs").unwrap().contains("in 1 file"), "only where it was asked");
    assert!(lookup::references(&snapshot, "a b", "").is_err());
}

#[tokio::test]
async fn references_leave_out_a_definition_with_an_attribute_or_decorator_above_its_name() {
    let test = TestRepo::new("code-map-attributes");
    std::fs::create_dir_all(test.repo.join("app")).unwrap();
    std::fs::write(test.repo.join("app/Invoice.php"), "<?php\n\nnamespace App;\n\n#[Entity]\nclass Invoice\n{\n}\n\nfunction bill(): Invoice\n{\n    return new Invoice();\n}\n")
        .unwrap();
    std::fs::write(test.repo.join("app/widget.ts"), "@Component({ selector: 'widget' })\nexport class Widget {}\n\nexport const made = new Widget();\n").unwrap();
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    let invoice = lookup::references(&snapshot, "Invoice", "").unwrap();
    assert!(invoice.starts_with("“Invoice” is used 2 times in 1 file") && !invoice.contains("  6 "), "{invoice}");
    let widget = lookup::references(&snapshot, "Widget", "").unwrap();
    assert!(widget.starts_with("“Widget” is used once in 1 file") && widget.contains("  4 ") && !widget.contains("  2 "), "{widget}");
}

#[tokio::test]
async fn related_lists_what_a_file_imports_and_what_imports_it() {
    let test = project("related");
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    assert_eq!(lookup::related(&snapshot, "src/lib.rs").unwrap(), "src/lib.rs imports from 1 file in the project:\n  src/cart.rs (cart, Cart)\nNo file in the project imports it.");
    assert_eq!(lookup::related(&snapshot, "src/cart.rs").unwrap(), "src/cart.rs imports nothing.\nImported by 1 file:\n  src/lib.rs");
}

#[tokio::test]
async fn a_link_to_a_file_outside_the_project_is_never_read_tracked_or_not() {
    let test = project("links");
    let secret = test.root.join("credentials.py");
    std::fs::write(&secret, "aws_secret_access_key = \"AKIA-NEVER-SHOWN\"\n").unwrap();
    let outside = test.root.join("outside");
    std::fs::create_dir_all(&outside).unwrap();
    std::fs::write(outside.join("keys.py"), "aws_secret_access_key = \"AKIA-NEVER-SHOWN\"\n").unwrap();
    // Making a link doesn't read what it points to, so an agent in the sandbox can make one.
    std::os::unix::fs::symlink(&secret, test.repo.join("x.py")).unwrap();
    std::fs::remove_file(test.repo.join("src/cart.rs")).unwrap();
    std::os::unix::fs::symlink(&secret, test.repo.join("src/cart.rs")).unwrap();
    std::os::unix::fs::symlink(&outside, test.repo.join("linked")).unwrap();

    let folder = test.root.join("maps");
    let snapshot = CodeMaps::new(folder.clone()).snapshot("shop", &test.repo).await.unwrap();
    assert_eq!(paths(&snapshot), ["src/lib.rs"]);
    let answers = [
        lookup::map(&snapshot, "").unwrap_or_else(|error| error),
        lookup::outline(&snapshot, "x.py").unwrap_or_else(|error| error),
        lookup::outline(&snapshot, "src/cart.rs").unwrap_or_else(|error| error),
        lookup::symbols(&snapshot, "aws_secret_access_key", None).unwrap_or_else(|error| error),
        lookup::references(&snapshot, "aws_secret_access_key", "").unwrap_or_else(|error| error),
    ];
    for answer in answers {
        assert!(!answer.contains("AKIA"), "{answer}");
    }
    assert!(!std::fs::read_to_string(folder.join("shop.json")).unwrap().contains("AKIA"), "nor is it saved");

    // A file the snapshot listed that became a link since isn't read by references either.
    let listed = CodeMaps::new(test.root.join("maps-2")).snapshot("shop", &test.repo).await.unwrap();
    std::fs::remove_file(test.repo.join("src/lib.rs")).unwrap();
    std::os::unix::fs::symlink(&secret, test.repo.join("src/lib.rs")).unwrap();
    assert!(!lookup::references(&listed, "aws_secret_access_key", "").unwrap().contains("AKIA"));

    // Nor is one whose folder became a link to a folder outside with a file of that name.
    std::fs::rename(test.repo.join("src"), test.root.join("src-moved")).unwrap();
    std::fs::rename(&outside, test.root.join("src-outside")).unwrap();
    std::fs::rename(test.root.join("src-outside/keys.py"), test.root.join("src-outside/lib.rs")).unwrap();
    std::os::unix::fs::symlink(test.root.join("src-outside"), test.repo.join("src")).unwrap();
    let root = test.repo.canonicalize().unwrap();
    assert!(matches!(crate::code_map::read_inside(&test.repo, &root, "src/lib.rs"), crate::code_map::Content::Unreadable));
    assert!(!lookup::references(&listed, "aws_secret_access_key", "").unwrap().contains("AKIA"));
}

#[tokio::test]
async fn a_file_whose_name_on_disk_differs_from_gits_in_case_or_accents_is_still_mapped() {
    let test = project("names");
    std::fs::write(test.repo.join("src/Money.rs"), "pub fn total() {}\n").unwrap();
    // "é" as "e" and a combining accent, as some tools write it; git lists it composed.
    std::fs::write(test.repo.join("src/cafe\u{301}.rs"), "pub fn espresso() {}\n").unwrap();
    git::run(&test.repo, &["add", "."]).unwrap();
    git::run(&test.repo, &["commit", "--quiet", "-m", "Names"]).unwrap();
    // Renamed in case only, which git doesn't notice on a Mac.
    std::fs::rename(test.repo.join("src/Money.rs"), test.repo.join("src/money-tmp.rs")).unwrap();
    std::fs::rename(test.repo.join("src/money-tmp.rs"), test.repo.join("src/money.rs")).unwrap();

    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    assert!(lookup::symbols(&snapshot, "total", None).unwrap().starts_with("src/Money.rs:1 pub fn total()"), "{:?}", paths(&snapshot));
    assert!(lookup::symbols(&snapshot, "espresso", None).unwrap().contains("pub fn espresso()"), "{:?}", paths(&snapshot));
}

#[tokio::test]
async fn an_empty_file_says_so_and_one_too_big_is_left_out_of_every_lookup() {
    let test = project("sizes");
    std::fs::write(test.repo.join("src/empty.rs"), "").unwrap();
    let padded = |times| format!("pub fn checkout_twice() {{ checkout(); }}\n{}", "// padding padding padding padding padding padding padding\n".repeat(times));
    std::fs::write(test.repo.join("src/big.rs"), padded(40_000)).unwrap();
    let maps = CodeMaps::new(test.root.join("maps"));
    let snapshot = maps.snapshot("shop", &test.repo).await.unwrap();
    assert_eq!(snapshot.fresh, 3, "the big file isn't read");

    assert_eq!(lookup::outline(&snapshot, "src/empty.rs").unwrap(), "src/empty.rs (Rust, 0 lines)\nIt's empty.\n");
    assert_eq!(lookup::outline(&snapshot, "src/big.rs").unwrap(), "src/big.rs (Rust, 0 lines)\nThe code map leaves out files this big. Read the part you need.\n");
    let uses = lookup::references(&snapshot, "checkout", "").unwrap();
    assert!(uses.starts_with("“checkout” isn't used in code"), "the big file's use isn't read: {uses}");
    assert!(lookup::symbols(&snapshot, "checkout_twice", None).unwrap().ends_with("in text. It may be in a file too big for the code map: src/big.rs."), "says where else to look");
    assert_eq!(maps.snapshot("shop", &test.repo).await.unwrap().fresh, 0, "and it isn't counted as read again");

    // Over half a megabyte, as a long file of tests can be.
    std::fs::write(test.repo.join("src/big.rs"), padded(10_000)).unwrap();
    let snapshot = maps.snapshot("shop", &test.repo).await.unwrap();
    assert!(lookup::symbols(&snapshot, "checkout_twice", None).unwrap().starts_with("src/big.rs:1 "), "a long file someone wrote is read");
    std::fs::write(test.repo.join("src/bundle.js"), "function squeezed(){return 1}".repeat(20_000)).unwrap();
    let snapshot = maps.snapshot("shop", &test.repo).await.unwrap();
    assert!(lookup::symbols(&snapshot, "squeezed", None).unwrap().ends_with("too big for the code map: src/bundle.js."), "a bundle of that size isn't");
}

#[tokio::test]
async fn a_project_with_more_files_than_the_map_holds_says_how_many_are_left_out() {
    let test = project("limit");
    let maps = CodeMaps { max_files: 1, ..CodeMaps::new(test.root.join("maps")) };
    let snapshot = maps.snapshot("shop", &test.repo).await.unwrap();
    assert_eq!((paths(&snapshot), snapshot.left_out), (vec!["src/cart.rs"], 1), "the first in path order");
    let map = lookup::map(&snapshot, "").unwrap();
    assert!(map.contains("The project has more files than the code map holds, so it leaves out the last 1 file in path order.\n"), "{map}");
}

#[tokio::test]
async fn staged_changes_and_files_in_a_merge_conflict_are_mapped_as_they_are_on_disk() {
    let test = project("staged");
    std::fs::write(test.repo.join("src/cart.rs"), format!("{CART}\npub fn empty() {{}}\n")).unwrap();
    git::run(&test.repo, &["add", "src/cart.rs"]).unwrap();
    let maps = CodeMaps::new(test.root.join("maps"));
    let staged = maps.snapshot("shop", &test.repo).await.unwrap();
    assert!(staged.files[0].symbols.symbols.iter().any(|symbol| symbol.name == "empty"), "staged, not committed");

    git::run(&test.repo, &["commit", "--quiet", "-am", "Empty"]).unwrap();
    git::run(&test.repo, &["checkout", "--quiet", "-b", "other", "HEAD~1"]).unwrap();
    std::fs::write(test.repo.join("src/cart.rs"), format!("{CART}\npub fn full() {{}}\n")).unwrap();
    git::run(&test.repo, &["commit", "--quiet", "-am", "Full"]).unwrap();
    git::run(&test.repo, &["checkout", "--quiet", "main"]).unwrap();
    assert!(git::run(&test.repo, &["merge", "--quiet", "other"]).is_err(), "the two sides conflict");
    let conflicted = maps.snapshot("shop", &test.repo).await.unwrap();
    assert_eq!(paths(&conflicted), ["src/cart.rs", "src/lib.rs"], "once, though git has a stage per side");
    let cart = &conflicted.files[0].symbols;
    assert!(cart.symbols.iter().any(|symbol| symbol.name == "Cart"), "read from disk, markers and all: {cart:?}");
}

#[test]
fn what_was_read_is_kept_under_the_key_of_the_content_read_not_the_one_git_listed() {
    let test = project("keys");
    let root = test.repo.canonicalize().unwrap();
    let hash = git::run(&test.repo, &["hash-object", "src/cart.rs"]).unwrap().trim().to_string();
    assert_eq!(blob_hash(CART.as_bytes()), hash, "git's own name for it");
    let listed = |path: &str, indexed: &str| Listed { path: path.into(), lang: Lang::Rust, indexed: Some(indexed.into()) };
    let (known, none) = (HashMap::new(), HashSet::new());
    let reading = |known| Reading { known, too_slow: &none, query_time: languages::MAX_QUERY_TIME };

    let read = read_file(&test.repo, &root, &listed("src/cart.rs", &format!("{hash} Rust")), &reading(&known));
    assert!(matches!(&read.outcome, Outcome::Parsed(key, _) if *key == format!("{hash} Rust")));
    // The file changed after git listed it: what was read is kept as what it is.
    let changed = read_file(&test.repo, &root, &listed("src/cart.rs", "0123456789012345678901234567890123456789 Rust"), &reading(&known));
    assert!(matches!(&changed.outcome, Outcome::Parsed(key, _) if *key == format!("{hash} Rust")));
    // Content the map knows already isn't parsed again.
    let known = HashMap::from([(format!("{hash} Rust"), Arc::new(languages::read(Lang::Rust, CART)))]);
    assert!(matches!(read_file(&test.repo, &root, &listed("src/cart.rs", "0123456789012345678901234567890123456789 Rust"), &reading(&known)).outcome, Outcome::Known(_)));
    // Gone since git listed it: left out, not kept as empty.
    let gone = read_file(&test.repo, &root, &listed("src/gone.rs", &format!("{hash} Rust")), &reading(&known));
    assert!(matches!(gone.outcome, Outcome::Gone));
}

#[test]
fn a_file_deleted_after_git_listed_it_leaves_the_rest_of_the_lookup_whole() {
    let test = project("vanished");
    std::fs::write(test.repo.join("src/draft.rs"), "pub fn draft() {}\n").unwrap();
    std::fs::write(test.repo.join("src/cart.rs"), format!("{CART}\npub fn empty() {{}}\n")).unwrap();
    let (listed, _) = list(&test.repo, MAX_FILES).unwrap();
    std::fs::remove_file(test.repo.join("src/draft.rs")).unwrap();
    let to_read: Vec<&Listed> = listed.iter().collect();
    let read = parse_all(&test.repo, &to_read, &Reading { known: &HashMap::new(), too_slow: &HashSet::new(), query_time: languages::MAX_QUERY_TIME });
    let outcome = |path: &str| &read.iter().find(|file| file.path == path).unwrap().outcome;
    assert!(matches!(outcome("src/draft.rs"), Outcome::Gone));
    assert!(matches!(outcome("src/cart.rs"), Outcome::Parsed(_, symbols) if symbols.symbols.iter().any(|symbol| symbol.name == "empty")));
}

#[tokio::test]
async fn new_files_with_quotes_or_line_breaks_in_their_names_are_mapped() {
    let test = project("odd-names");
    std::fs::write(test.repo.join("src/\"quoted.rs"), "pub fn quoted() {}\n").unwrap();
    std::fs::write(test.repo.join("src/two\nlines.rs"), "pub fn two_lines() {}\n").unwrap();
    let snapshot = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    assert_eq!(paths(&snapshot), ["src/\"quoted.rs", "src/cart.rs", "src/lib.rs", "src/two\nlines.rs"]);
    assert!(lookup::symbols(&snapshot, "two_lines", None).unwrap().contains("pub fn two_lines()"));
}

#[tokio::test]
async fn a_changed_or_new_file_isnt_read_again_until_its_size_or_times_change() {
    let test = project("stamps");
    std::fs::write(test.repo.join("src/payment.rs"), "pub struct Payment;\n").unwrap();
    let maps = CodeMaps { settled_after: Duration::ZERO, ..CodeMaps::new(test.root.join("maps")) };
    maps.snapshot("shop", &test.repo).await.unwrap();
    let slot = maps.projects.lock().unwrap().get("shop").cloned().unwrap();
    // Say it held the cart's content: only a lookup that doesn't read it again believes that.
    let cart = key(&blob_hash(CART.as_bytes()), Lang::Rust);
    slot.store.lock().await.stamped.get_mut(&test.repo).unwrap().get_mut("src/payment.rs").unwrap().1.clone_from(&cart);
    let again = maps.snapshot("shop", &test.repo).await.unwrap();
    assert!(lookup::symbols(&again, "Cart", None).unwrap().contains("src/payment.rs:"), "not read again");

    std::fs::write(test.repo.join("src/payment.rs"), "pub struct Payment;\npub struct Refund;\n").unwrap();
    let changed = maps.snapshot("shop", &test.repo).await.unwrap();
    assert!(lookup::symbols(&changed, "Refund", None).unwrap().starts_with("src/payment.rs:2"), "read again once it changed");
    assert!(!lookup::symbols(&changed, "Cart", None).unwrap().contains("src/payment.rs:"));
}

#[tokio::test]
async fn a_file_written_just_now_is_read_again_however_its_times_look() {
    let test = project("unsettled");
    std::fs::write(test.repo.join("src/payment.rs"), "pub struct Payment;\n").unwrap();
    let maps = CodeMaps::new(test.root.join("maps"));
    maps.snapshot("shop", &test.repo).await.unwrap();
    let slot = maps.projects.lock().unwrap().get("shop").cloned().unwrap();
    // On a disk that keeps times to the second, a second write within it would look unchanged.
    assert!(slot.store.lock().await.stamped[&test.repo].is_empty());
    assert!(Stamp::of(&std::fs::metadata(test.repo.join("src/payment.rs")).unwrap()).settled(SystemTime::now() + SETTLED_AFTER, SETTLED_AFTER));
}

#[tokio::test]
async fn a_file_that_takes_too_long_isnt_kept_nor_tried_again_until_vixen_restarts() {
    let test = project("too-slow");
    std::fs::write(test.repo.join("src/deep.js"), format!("function a() {{}}\n{}", "(".repeat(8_000))).unwrap();
    // So short that only a file with much to look through runs out of it.
    let mut maps = CodeMaps { query_time: Duration::from_nanos(1), ..CodeMaps::new(test.root.join("maps")) };
    let first = maps.snapshot("shop", &test.repo).await.unwrap();
    assert_eq!(paths(&first), ["src/cart.rs", "src/deep.js", "src/lib.rs"]);
    assert_eq!((first.fresh, first.files[1].symbols.lines, first.files[1].symbols.symbols.len()), (2, 2, 0), "listed, with nothing found in it");

    // Time enough now, but the same content isn't parsed again: it would take as long.
    maps.query_time = languages::MAX_QUERY_TIME;
    let again = maps.snapshot("shop", &test.repo).await.unwrap();
    assert_eq!((again.fresh, again.files[1].symbols.symbols.len()), (0, 0));
    let slot = maps.projects.lock().unwrap().get("shop").cloned().unwrap();
    assert!(!slot.store.lock().await.files.values().any(|file| file.lang == Lang::JavaScript), "not kept, where a busy Mac would make it stick");

    let restarted = CodeMaps::new(test.root.join("maps")).snapshot("shop", &test.repo).await.unwrap();
    assert_eq!(restarted.files[1].symbols.symbols[0].name, "a", "tried again after a restart");
}

#[tokio::test]
async fn a_file_git_converts_on_checkout_is_parsed_once_not_at_every_lookup() {
    let test = project("crlf");
    std::fs::write(test.repo.join(".gitattributes"), "*.rs text eol=crlf\n").unwrap();
    git::run(&test.repo, &["add", ".gitattributes"]).unwrap();
    git::run(&test.repo, &["commit", "--quiet", "-m", "Windows line endings"]).unwrap();
    std::fs::remove_file(test.repo.join("src/cart.rs")).unwrap();
    git::run(&test.repo, &["checkout", "--", "src/cart.rs"]).unwrap();
    assert!(std::fs::read_to_string(test.repo.join("src/cart.rs")).unwrap().contains("\r\n"), "checked out with CRLF");
    assert_eq!(git::run(&test.repo, &["status", "--porcelain"]).unwrap(), "", "and unchanged to git");

    let maps = CodeMaps { settled_after: Duration::ZERO, ..CodeMaps::new(test.root.join("maps")) };
    assert_eq!(maps.snapshot("shop", &test.repo).await.unwrap().fresh, 2);
    let again = maps.snapshot("shop", &test.repo).await.unwrap();
    assert_eq!(again.fresh, 0, "known by what's on disk");
    assert!(lookup::symbols(&again, "total", None).unwrap().starts_with("src/cart.rs:"));
    let slot = maps.projects.lock().unwrap().get("shop").cloned().unwrap();
    assert!(slot.store.lock().await.stamped[&test.repo].contains_key("src/cart.rs"), "and not even read while it stays the same");
}

#[test]
fn a_saved_map_reads_back_as_it_was_written() {
    let folder = std::env::temp_dir().join(format!("vixen-code-map-round-trip-{}", std::process::id()));
    let saved = folder.join("shop.json");
    let mut store = Store::default();
    store.files.insert(key(&blob_hash(LIB.as_bytes()), Lang::Rust), Arc::new(languages::read(Lang::Rust, LIB)));
    store.files.insert(key(&blob_hash(CART.as_bytes()), Lang::Rust), Arc::new(languages::read(Lang::Rust, CART)));
    store.save(&saved, &AtomicBool::new(false));
    let back = load(&saved);
    assert_eq!(back.len(), 2);
    assert!(store.files.iter().all(|(key, symbols)| back.get(key) == Some(symbols)));
    let _ = std::fs::remove_dir_all(&folder);
}

#[test]
fn a_map_is_saved_once_enough_is_new_or_enough_time_has_passed() {
    assert!(save_due(1, None), "a map never saved");
    assert!(!save_due(0, None));
    assert!(!save_due(1, Some(Duration::from_secs(5))), "one edit right after a save");
    assert!(save_due(1, Some(SAVE_INTERVAL)));
    assert!(save_due(SAVE_AFTER_FILES, Some(Duration::from_secs(5))));
}

#[tokio::test]
async fn an_edit_doesnt_save_the_map_again_and_a_removed_worktrees_files_are_dropped() {
    let test = project("pruning");
    let maps = CodeMaps::new(test.root.join("maps"));
    let saved = test.root.join("maps/shop.json");
    maps.snapshot("shop", &test.repo).await.unwrap();
    let first = std::fs::read_to_string(&saved).unwrap();

    let worktree = test.worktree("agent");
    git::create_worktree(&test.repo, &worktree, "vixen/agent", "main").unwrap();
    std::fs::write(worktree.join("src/lib.rs"), format!("{LIB}\npub fn refund() {{}}\n")).unwrap();
    assert_eq!(maps.snapshot("shop", &worktree).await.unwrap().fresh, 1);
    assert_eq!(std::fs::read_to_string(&saved).unwrap(), first, "one edit right after a save waits");

    let slot = maps.projects.lock().unwrap().get("shop").cloned().unwrap();
    let knows_refund = |store: &Store| store.files.values().any(|file| file.symbols.iter().any(|symbol| symbol.name == "refund"));
    assert!(knows_refund(&*slot.store.lock().await));
    git::run(&test.repo, &["worktree", "remove", "--force", &worktree.display().to_string()]).unwrap();
    // Long enough since the last save that this lookup saves what it reads.
    slot.store.lock().await.saved_at = Instant::now().checked_sub(SAVE_INTERVAL);
    std::fs::write(test.repo.join("src/cart.rs"), format!("{CART}\npub fn empty() {{}}\n")).unwrap();
    maps.snapshot("shop", &test.repo).await.unwrap();
    assert!(!knows_refund(&*slot.store.lock().await), "the discarded worktree's version is gone from memory");
    let now = std::fs::read_to_string(&saved).unwrap();
    assert!(now.contains("\"empty\"") && !now.contains("\"refund\""), "and from the saved map: {now}");
}

#[tokio::test]
async fn a_project_removed_during_a_lookup_doesnt_get_its_map_back() {
    let test = project("forget");
    let maps = CodeMaps::new(test.root.join("maps"));
    maps.snapshot("shop", &test.repo).await.unwrap();
    let saved = maps.saved("shop");
    assert!(saved.is_file());

    let slot = maps.projects.lock().unwrap().get("shop").cloned().unwrap();
    // A lookup that was already running, about to save.
    let mut store = slot.store.lock().await;
    maps.forget("shop");
    store.unsaved = 1;
    store.save(&saved, &slot.forgotten);
    assert!(!saved.exists());
}

#[tokio::test]
async fn thousands_of_new_files_are_hashed_without_git_and_vixen_waiting_on_each_other() {
    let test = project("many");
    let folder = test.repo.join("generated");
    std::fs::create_dir_all(&folder).unwrap();
    // More than a pipe holds of git's answers, written before any is read.
    for index in 0..15_000 {
        std::fs::write(folder.join(format!("file_{index}.rs")), format!("pub fn f{index}() {{}}\n")).unwrap();
    }
    let maps = CodeMaps::new(test.root.join("maps"));
    let snapshot = tokio::time::timeout(Duration::from_secs(120), maps.snapshot("shop", &test.repo)).await.expect("the map doesn't hang").unwrap();
    assert_eq!(snapshot.files.len(), 15_002);
    assert!(lookup::symbols(&snapshot, "f14999", None).unwrap().starts_with("generated/file_14999.rs:1 pub fn f14999()"));
}

#[tokio::test]
async fn a_map_no_lookup_used_for_a_while_leaves_memory_and_comes_back_from_disk() {
    let test = project("unload");
    let maps = CodeMaps { unload_after: Duration::ZERO, ..CodeMaps::new(test.root.join("maps")) };
    maps.snapshot("shop", &test.repo).await.unwrap();
    // Read just now and not saved yet: an edit right after the first save.
    std::fs::write(test.repo.join("src/cart.rs"), format!("{CART}\npub fn empty() {{}}\n")).unwrap();
    assert_eq!(maps.snapshot("shop", &test.repo).await.unwrap().fresh, 1);
    let slot = maps.projects.lock().unwrap().get("shop").cloned().unwrap();

    {
        // A lookup that is using the map keeps it.
        let _busy = slot.store.lock().await;
        maps.unload_idle();
    }
    assert!(slot.store.lock().await.loaded);
    maps.unload_idle();
    let store = slot.store.lock().await;
    assert!(!store.loaded && store.files.is_empty(), "nothing held");
    drop(store);
    assert!(std::fs::read_to_string(test.root.join("maps/shop.json")).unwrap().contains("\"empty\""), "what was new is saved first");
    assert_eq!(maps.snapshot("shop", &test.repo).await.unwrap().fresh, 0, "read back from disk, not parsed again");
}

#[tokio::test]
async fn a_broken_repository_or_a_folder_thats_gone_says_what_happened() {
    let test = project("broken");
    let maps = CodeMaps::new(test.root.join("maps"));
    std::fs::write(test.repo.join(".git/index"), "not an index").unwrap();
    let broken = maps.snapshot("shop", &test.repo).await.err().unwrap();
    assert!(broken.starts_with("Vixen's code map couldn't list this folder's files. Git said:"), "it is a repository: {broken}");
    let gone = maps.snapshot("shop", &test.root.join("worktrees/discarded")).await.err().unwrap();
    assert!(gone.starts_with("Vixen's code map can't find ") && gone.ends_with("the folder is gone."), "{gone}");
}
