/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The targets that `cargo test` runs of a package, and the files each is made of, found by the
//! `mod` declarations from its root on.

use super::select::test_target;
use super::tree::{Tree, dir_of, join, name_of};
use ra_ap_syntax::ast::{self, HasName};
use ra_ap_syntax::{AstNode, Edition, SourceFile, SyntaxKind, SyntaxNode};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;

/// The edition to read sources in: `gen` is a name in it, which it is in most packages.
pub(super) const EDITION: Edition = Edition::Edition2021;

/// The arguments that select each target, and its files. They are named relative to the checkout,
/// as a `#[path]` may lead out of the package.
pub(super) struct Targets(Vec<(Vec<String>, BTreeSet<String>)>);

impl Targets {
    /// The library, the programs and the test programs of the package at `dir`, which has them
    /// where Cargo looks for them. `None` when the name of one or a module is not found.
    pub fn of(tree: &Tree, dir: &str) -> Option<Self> {
        let mut modules = Modules {
            tree,
            declared: HashMap::new(),
        };
        let mut targets = Vec::new();
        for file in tree.under(dir) {
            let path = join(dir, file);
            let by = match root_of(file) {
                None => continue,
                Some(Root::Library) => vec!["--lib".to_string()],
                Some(Root::Program) => vec!["--bins".to_string()],
                Some(Root::Test) => vec!["--test".to_string(), test_target(tree, dir, &path)?],
            };
            targets.push((by, modules.of(&path)?));
        }
        Some(Self(targets))
    }

    pub fn have_programs(&self) -> bool {
        self.0.iter().any(|(by, _)| by[0] == "--bins")
    }

    /// Every file that one of them is made of.
    pub fn files(&self) -> impl Iterator<Item = &str> {
        self.0
            .iter()
            .flat_map(|(_, files)| files)
            .map(String::as_str)
    }

    /// The arguments that select the targets with `file` in them.
    pub fn with(&self, file: &str) -> BTreeSet<&Vec<String>> {
        let with = self.0.iter().filter(|(_, files)| files.contains(file));
        with.map(|(by, _)| by).collect()
    }
}

enum Root {
    Library,
    Program,
    Test,
}

/// Whether Cargo takes `file` of a package for the root of a target without being told.
pub(super) fn is_root(file: &str) -> bool {
    root_of(file).is_some()
}

/// What `file` of a package is the root of.
fn root_of(file: &str) -> Option<Root> {
    let parts: Vec<&str> = file.split('/').collect();
    match parts[..] {
        ["src", "lib.rs"] => Some(Root::Library),
        ["src", "main.rs"] | ["src", "bin", _, "main.rs"] => Some(Root::Program),
        ["src", "bin", name] if name.ends_with(".rs") => Some(Root::Program),
        ["tests", _, "main.rs"] => Some(Root::Test),
        ["tests", name] if name.ends_with(".rs") => Some(Root::Test),
        _ => None,
    }
}

struct Modules<'a> {
    tree: &'a Tree<'a>,
    declared: HashMap<String, Option<Rc<[Declared]>>>,
}

/// Another file that a source takes in.
enum Declared {
    /// `mod name;` with its `#[path = ".."]`, and the modules around it, outermost first.
    Module {
        around: Vec<String>,
        name: String,
        path: Option<String>,
    },
    /// `include!("..");` between items.
    Included(String),
}

impl Modules<'_> {
    /// The files of the target whose root is `root`; `None` when one is not found.
    fn of(&mut self, root: &str) -> Option<BTreeSet<String>> {
        let mut found = BTreeSet::from([root.to_string()]);
        let mut open = vec![(root.to_string(), true)];
        while let Some((file, beside)) = open.pop() {
            let folder = dir_of(&file);
            let stem = name_of(&file).trim_end_matches(".rs");
            // A target's root, `a/mod.rs` and a file named by a path have their modules beside
            // them, `a/b.rs` has them in `a/b/`.
            let below = if beside || stem == "mod" {
                folder.to_string()
            } else {
                join(folder, stem)
            };
            for declared in self.declared_in(&file)?.iter() {
                let (candidates, by_path) = match declared {
                    Declared::Included(path) => (vec![join(folder, path)], true),
                    Declared::Module { around, name, path } => {
                        let at = around
                            .iter()
                            .fold(below.clone(), |at, name| join(&at, name));
                        match path {
                            Some(path) if around.is_empty() => (vec![join(folder, path)], true),
                            Some(path) => (vec![join(&at, path)], true),
                            None => {
                                let names = [format!("{name}.rs"), format!("{name}/mod.rs")];
                                (names.map(|name| join(&at, &name)).to_vec(), false)
                            }
                        }
                    }
                };
                let mut candidates = candidates.iter().filter_map(|path| normal(path));
                let taken = candidates.find(|path| self.tree.has(path))?;
                if found.insert(taken.clone()) {
                    open.push((taken, by_path));
                }
            }
        }
        Some(found)
    }

    fn declared_in(&mut self, file: &str) -> Option<Rc<[Declared]>> {
        if let Some(known) = self.declared.get(file) {
            return known.clone();
        }
        let declared = self.tree.text(file).and_then(|text| other_files(&text));
        let declared: Option<Rc<[Declared]>> = declared.map(Rc::from);
        self.declared.insert(file.to_string(), declared.clone());
        declared
    }
}

/// The files that a source takes in. `None` when it may take in one that is not seen here: a
/// module that a macro declares, or one whose path depends on the platform.
fn other_files(text: &str) -> Option<Vec<Declared>> {
    // Most files declare none, and need no parser to say so.
    let one = |rest: &str| {
        let name = |c: char| c.is_alphanumeric() || "_#$".contains(c);
        let after = rest.trim_start().trim_start_matches(name);
        after.trim_start().starts_with(';')
    };
    if !text.contains("include!") && !text.split("mod ").skip(1).any(one) {
        return Some(Vec::new());
    }
    let file = SourceFile::parse(text, EDITION).tree();
    if file
        .syntax()
        .descendants()
        .any(|part| declares_in_macro(&part))
    {
        return None;
    }
    let name_of = |module: &ast::Module| {
        let name = module.name()?.text().to_string();
        Some(name.trim_start_matches("r#").to_string())
    };
    let mut declared = Vec::new();
    for module in file.syntax().descendants().filter_map(ast::Module::cast) {
        if module.item_list().is_some() {
            continue;
        }
        let above = module.syntax().ancestors().skip(1);
        let mut around: Vec<String> = above
            .filter_map(ast::Module::cast)
            .map(|module| name_of(&module))
            .collect::<Option<_>>()?;
        around.reverse();
        declared.push(Declared::Module {
            around,
            name: name_of(&module)?,
            path: path_of(module.syntax())?,
        });
    }
    let calls = file.syntax().descendants().filter_map(ast::MacroCall::cast);
    declared.extend(calls.filter_map(included));
    Some(declared)
}

/// Whether `part` is what a macro between items is given or makes, with a `mod name;` in it.
fn declares_in_macro(part: &SyntaxNode) -> bool {
    let is_tree = ast::TokenTree::can_cast(part.kind());
    if !is_tree
        || part
            .ancestors()
            .any(|above| ast::BlockExpr::can_cast(above.kind()))
    {
        return false;
    }
    let mut module = false;
    part.children_with_tokens().any(|inner| {
        match inner.kind() {
            SyntaxKind::MOD_KW => module = true,
            // `mod name { .. }`
            SyntaxKind::TOKEN_TREE => module = false,
            _ => {}
        }
        module && inner.kind() == SyntaxKind::SEMICOLON
    })
}

/// The file of an `include!("..")` that stands between items. One with a computed path holds
/// code that a build script wrote.
fn included(call: ast::MacroCall) -> Option<Declared> {
    let between = [SyntaxKind::SOURCE_FILE, SyntaxKind::ITEM_LIST];
    let is_item = call
        .syntax()
        .parent()
        .is_some_and(|p| between.contains(&p.kind()));
    let name = call.path()?.segment()?.syntax().text().to_string();
    let argument = call.token_tree()?.syntax().text().to_string();
    let argument = argument.trim_matches(|c: char| "({[]})".contains(c) || c.is_whitespace());
    let path = argument.strip_prefix('"')?.strip_suffix('"')?;
    (is_item && name == "include" && !path.contains('"')).then(|| Declared::Included(path.into()))
}

/// The `#[path = ".."]` of a module, if it has one. `None` when it has one only on some platforms.
fn path_of(module: &SyntaxNode) -> Option<Option<String>> {
    for attribute in module.children().filter_map(ast::Attr::cast) {
        let text = attribute.syntax().text().to_string();
        let text = text.trim_start_matches("#[").trim_start();
        if text.starts_with("path") {
            return Some(Some(text.split('"').nth(1)?.to_string()));
        }
        if text.starts_with("cfg_attr") && text.contains("path") {
            return None;
        }
    }
    Some(None)
}

/// `a/../b` as `b`. `None` when it leaves the checkout.
fn normal(path: &str) -> Option<String> {
    let mut parts: Vec<&str> = Vec::new();
    for part in path.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop()?;
            }
            part => parts.push(part),
        }
    }
    Some(parts.join("/"))
}

#[cfg(test)]
mod tests {
    use super::super::fixture::Checkout;
    use super::*;

    #[test]
    fn a_target_is_made_of_the_files_its_modules_lead_to() {
        let checkout = Checkout::new();
        for (path, text) in [
            (
                "src/lib.rs",
                "mod scan;\nmod inner { mod deep; }\nmod r#async;\nmod gen;\ninclude!(\"items.rs\");\n",
            ),
            (
                "src/scan.rs",
                "mod walk;\n#[cfg(test)]\n#[path = \"scan_tests.rs\"]\nmod tests;\n",
            ),
            ("src/scan/walk.rs", ""),
            ("src/scan_tests.rs", "mod cases;\n"),
            ("src/cases.rs", ""),
            ("src/inner/deep.rs", ""),
            ("src/async.rs", ""),
            (
                "src/gen.rs",
                "make! { mod inline { fn g(); } }\nfn f() { quote! { mod made; } }",
            ),
            ("src/unused.rs", ""),
            ("src/items.rs", "fn f() { include!(\"no.rs\"); }"),
            ("src/bin/tool.rs", ""),
            (
                "tests/walk.rs",
                "#[path = \"../src/scan/walk.rs\"]\nmod walk;\nmod common;\n",
            ),
            (
                "tests/big/main.rs",
                "mod common { }\n#[path = \"../../../shared.rs\"]\nmod shared;\n",
            ),
            ("tests/common/mod.rs", ""),
            ("../shared.rs", ""),
        ] {
            let path = normal(&format!("crates/app/{path}")).unwrap();
            checkout.write(&path, text);
        }
        checkout.commit();
        let tree = Tree::new(checkout.root(), &[]);
        let targets = Targets::of(&tree, "crates/app").expect("every module is there");
        assert!(targets.have_programs());
        let with = |file: &str| {
            let with = targets.with(file).into_iter().map(|by| by.join(" "));
            with.collect::<Vec<_>>().join(", ")
        };
        for (file, by) in [
            ("src/lib.rs", "--lib"),
            ("src/scan/walk.rs", "--lib, --test walk"),
            // A file named by `#[path]` has its modules beside it.
            ("src/cases.rs", "--lib"),
            ("src/inner/deep.rs", "--lib"),
            ("src/async.rs", "--lib"),
            ("src/gen.rs", "--lib"),
            ("src/items.rs", "--lib"),
            ("src/unused.rs", ""),
            ("src/bin/tool.rs", "--bins"),
            ("tests/common/mod.rs", "--test walk"),
        ] {
            assert_eq!(with(&format!("crates/app/{file}")), by, "{file}");
        }
        assert_eq!(with("crates/shared.rs"), "--test big");

        // A module that may be somewhere else than it seems makes everything uncertain.
        for text in [
            "mod nowhere;\n",
            "on_unix! { mod common; }\n",
            "macro_rules! modules { ($($name:ident)*) => { $(mod $name;)* } }\n",
            "#[cfg_attr(unix, path = \"unix.rs\")]\nmod common;\n",
        ] {
            checkout.write("crates/app/tests/walk.rs", text);
            let targets = Targets::of(&Tree::new(checkout.root(), &[]), "crates/app");
            assert!(targets.is_none(), "{text}");
        }
    }
}
