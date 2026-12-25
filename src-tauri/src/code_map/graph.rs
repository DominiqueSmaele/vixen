//! The code map as a graph to look at: the project's files, what each defines, and which files
//! import which, for the code map view.

use super::Snapshot;
use super::imports::Files;
use super::languages::Kind;
use serde::Serialize;
use std::collections::{BTreeMap, HashMap};

/// The most files the graph shows: the best connected, past this.
const MAX_FILES: usize = 1500;
/// The most definitions one file shows.
const MAX_DEFINITIONS: usize = 30;

/// One file in the graph.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct GraphFile {
    /// Relative to the project, with `/` between its parts.
    pub path: String,
    /// Its language, as people write it.
    pub lang: String,
    pub lines: u32,
    /// What the file says it is for.
    pub about: Option<String>,
    /// Its own definitions, not what's inside them, nor tests with a title.
    pub definitions: Vec<GraphDefinition>,
}

/// A definition in a file.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct GraphDefinition {
    pub name: String,
    /// `function`, `struct`, `class` and so on.
    pub kind: String,
    pub line: u32,
}

/// One file importing another: indices into the graph's files.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct GraphImport {
    pub from: u32,
    pub to: u32,
    /// What it takes from it, as the import names it.
    pub names: Vec<String>,
}

/// A project's code as a graph.
#[derive(Debug, Clone, PartialEq, Serialize, ts_rs::TS)]
#[ts(export)]
pub struct CodeGraph {
    pub files: Vec<GraphFile>,
    pub imports: Vec<GraphImport>,
    /// The project's files the graph leaves out: too many to show, or more than the map holds.
    pub left_out: u32,
}

/// The last part of an import: the name it brings in.
fn last_part(import: &str) -> &str {
    import.rsplit(['/', '\\', ':', '.']).find(|part| !part.is_empty()).unwrap_or(import)
}

/// The graph of `snapshot`: its files, their definitions and the imports between them.
pub fn graph(snapshot: &Snapshot) -> CodeGraph {
    graph_of(snapshot, MAX_FILES)
}

fn graph_of(snapshot: &Snapshot, most: usize) -> CodeGraph {
    let files = Files::new(snapshot);
    // Every import between two of the project's files, with what it names.
    let mut links: BTreeMap<(usize, usize), Vec<String>> = BTreeMap::new();
    let index: HashMap<&str, usize> = snapshot.files.iter().enumerate().map(|(at, file)| (file.path.as_str(), at)).collect();
    for (from, file) in snapshot.files.iter().enumerate() {
        for import in &file.symbols.imports {
            for target in files.resolve(&file.path, file.symbols.lang, import) {
                let Some(&to) = index.get(target) else { continue };
                if to == from {
                    continue;
                }
                let names = links.entry((from, to)).or_default();
                let name = last_part(import).to_string();
                if !names.contains(&name) {
                    names.push(name);
                }
            }
        }
    }
    // Too many files to show: the best connected ones, in path order.
    let mut kept: Vec<usize> = (0..snapshot.files.len()).collect();
    if kept.len() > most {
        let mut degree = vec![0usize; snapshot.files.len()];
        for &(from, to) in links.keys() {
            degree[from] += 1;
            degree[to] += 1;
        }
        kept.sort_by(|a, b| degree[*b].cmp(&degree[*a]).then(a.cmp(b)));
        kept.truncate(most);
        kept.sort_unstable();
    }
    let position: HashMap<usize, u32> = kept.iter().enumerate().filter_map(|(at, &file)| Some((file, u32::try_from(at).ok()?))).collect();
    let graph_files = kept
        .iter()
        .map(|&at| {
            let file = &snapshot.files[at];
            GraphFile {
                path: file.path.clone(),
                lang: file.symbols.lang.name().to_string(),
                lines: file.symbols.lines,
                about: file.symbols.about.clone(),
                definitions: file
                    .symbols
                    .symbols
                    .iter()
                    .filter(|symbol| symbol.parent.is_none() && symbol.kind != Kind::Test)
                    .take(MAX_DEFINITIONS)
                    .map(|symbol| GraphDefinition { name: symbol.name.clone(), kind: symbol.kind.name().to_string(), line: symbol.name_line.max(symbol.start) })
                    .collect(),
            }
        })
        .collect();
    let imports = links.into_iter().filter_map(|((from, to), names)| Some(GraphImport { from: *position.get(&from)?, to: *position.get(&to)?, names })).collect();
    let left_out = snapshot.left_out + (snapshot.files.len() - kept.len());
    CodeGraph { files: graph_files, imports, left_out: u32::try_from(left_out).unwrap_or(u32::MAX) }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::code_map::IndexedFile;
    use crate::code_map::languages::{self, Lang};
    use std::path::PathBuf;
    use std::sync::Arc;

    fn snapshot(files: &[(&str, Lang, &str)]) -> Snapshot {
        Snapshot {
            folder: PathBuf::from("/nowhere"),
            files: files.iter().map(|(path, lang, source)| IndexedFile { path: (*path).into(), symbols: Arc::new(languages::read(*lang, source)) }).collect(),
            left_out: 0,
            fresh: 0,
        }
    }

    const MAIN: &str = "import { cart } from './cart';\nimport { total, VAT } from './money';\nimport express from 'express';\n\nexport function checkout() {}\n";
    const CART: &str = "// Carts.\nimport { total } from './money';\n\nexport class Cart {\n  add() {}\n}\nexport const cart = new Cart();\n";
    const MONEY: &str = "export function total() {}\nexport const VAT = 21;\n";
    const LONELY: &str = "export const nothing = 0;\n";

    #[test]
    fn the_graph_has_each_file_with_its_own_definitions_and_the_imports_between_files() {
        let graph = graph(&snapshot(&[("src/cart.ts", Lang::TypeScript, CART), ("src/main.ts", Lang::TypeScript, MAIN), ("src/money.ts", Lang::TypeScript, MONEY)]));
        assert_eq!(graph.files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(), ["src/cart.ts", "src/main.ts", "src/money.ts"]);
        let cart = &graph.files[0];
        assert_eq!((cart.lang.as_str(), cart.about.as_deref()), ("TypeScript", Some("Carts.")));
        assert_eq!(
            cart.definitions.iter().map(|definition| (definition.name.as_str(), definition.kind.as_str())).collect::<Vec<_>>(),
            [("Cart", "class"), ("cart", "constant")],
            "the method inside the class isn't the file's own"
        );
        assert_eq!(
            graph.imports,
            [
                GraphImport { from: 0, to: 2, names: vec!["money".into()] },
                GraphImport { from: 1, to: 0, names: vec!["cart".into()] },
                GraphImport { from: 1, to: 2, names: vec!["money".into()] },
            ],
            "a package from outside the project is no link"
        );
        assert_eq!(graph.left_out, 0);
    }

    #[test]
    fn too_many_files_keep_the_best_connected() {
        let graph = graph_of(
            &snapshot(&[("a.ts", Lang::TypeScript, LONELY), ("cart.ts", Lang::TypeScript, CART), ("main.ts", Lang::TypeScript, MAIN), ("money.ts", Lang::TypeScript, MONEY)]),
            2,
        );
        assert_eq!(graph.files.iter().map(|file| file.path.as_str()).collect::<Vec<_>>(), ["cart.ts", "main.ts"], "equally connected: the first in path order");
        assert_eq!(graph.imports, [GraphImport { from: 1, to: 0, names: vec!["cart".into()] }]);
        assert_eq!(graph.left_out, 2);
    }

    #[test]
    fn files_the_map_itself_left_out_count_as_left_out_of_the_graph() {
        let mut map = snapshot(&[("cart.ts", Lang::TypeScript, CART), ("main.ts", Lang::TypeScript, MAIN), ("money.ts", Lang::TypeScript, MONEY)]);
        map.left_out = 5;
        assert_eq!(graph(&map).left_out, 5, "all the map holds is shown");
        assert_eq!(graph_of(&map, 2).left_out, 6, "one more than the graph shows");
    }
}
