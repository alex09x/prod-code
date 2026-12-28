/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Moves of what other files call by another name. Rust Intelligence lists such uses since 0.6.0.

use super::support::compiler;
use prod_code_mcp::{move_item::move_item, move_module::move_module};
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Mutex;

const MANIFEST: &str = "[package]\nname='p'\nversion='0.1.0'\nedition='2021'\n";

/// Every place of `word` in `file`, as the analyzer lists it.
fn places(ws: &Workspace, file: &str, word: &str) -> Vec<Value> {
    let text = ws.read(file);
    let mut found = Vec::new();
    for (line, content) in text.lines().enumerate() {
        for (col, _) in content.match_indices(word) {
            found.push((line as u32 + 1, col as u32 + 1));
        }
    }
    answers::locations(&ws.path(file), &found)
        .as_array()
        .unwrap()
        .clone()
}

/// An analyzer with these references. `diagnostics` answers for a file, with those that are open.
async fn gateway(
    symbols: Value,
    references: Vec<Value>,
    diagnostics: impl Fn(&str, &[String]) -> Value + Send + Sync + 'static,
) -> ScriptedGateway {
    let open = Mutex::new(Vec::new());
    ScriptedGateway::start(move |method, params| {
        let uri = params["textDocument"]["uri"].as_str().unwrap_or_default();
        let mut open = open.lock().unwrap();
        match method {
            "prod-code/handshake" => open.clear(),
            "textDocument/didOpen" => open.push(uri.to_string()),
            "textDocument/documentSymbol" => return symbols.clone(),
            "textDocument/references" => return json!(references),
            "textDocument/diagnostic" => return diagnostics(uri, &open),
            _ => {}
        }
        Value::Null
    })
    .await
}

/// What the module shows to its parent alone is for another module after the move. The file that
/// uses it by another name was neither rewritten nor checked, and the answer had 0 errors.
#[tokio::test]
async fn a_file_with_another_name_for_the_module_is_checked() {
    let ws = Workspace::new(&[
        ("Cargo.toml", MANIFEST),
        (
            "src/lib.rs",
            "pub(crate) mod a;\nmod c;\nmod x;\npub(crate) use a as renamed;\n",
        ),
        ("src/a.rs", "pub(super) const VALUE: u8 = 7;\n"),
        ("src/c.rs", ""),
        ("src/x.rs", "pub fn f() -> u8 { crate::renamed::VALUE }\n"),
    ]);
    let mut uses = answers::locations(&ws.path("src/lib.rs"), &[(4, 16)])
        .as_array()
        .unwrap()
        .clone();
    uses.extend(places(&ws, "src/x.rs", "renamed"));
    let of_x = |uri: &str, open: &[String]| {
        let has_moved = open.iter().any(|uri| uri.ends_with("/c/a.rs"));
        match has_moved && uri.ends_with("/x.rs") {
            true => answers::error_at(1, 37, "E0603", "constant `VALUE` is private"),
            false => answers::no_diagnostics(),
        }
    };
    let remote = gateway(json!([]), uses, of_x).await;
    let (from, to) = (ws.path("src/a.rs"), ws.path("src/c/a.rs"));
    let mut plan = move_module(remote.addr(), &ws.root(), &from, &to)
        .await
        .unwrap();
    assert_eq!(plan.unmatched, Vec::<String>::new());
    assert_eq!(
        plan.diagnostics,
        ["constant `VALUE` is private [E0603] (src/x.rs:1:37)"]
    );
    assert!(plan.write(false).is_err() && from.is_file());
}

/// A folder has code for other platforms and files of other kinds too, and an error of today is
/// none of the move.
#[tokio::test]
async fn a_module_takes_along_what_the_node_does_not_compile() {
    let ws = Workspace::new(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub mod a;\npub mod c;\n"),
        (
            "src/a/mod.rs",
            "mod broken;\n#[cfg(windows)]\nmod other;\npub const VALUE: u8 = 7;\n",
        ),
        ("src/a/broken.rs", "const NONE: u8 = gone;\n"),
        ("src/a/other.rs", "fn other() {}\n"),
        ("src/a/notes.toml", "[a]\n"),
        ("src/c.rs", ""),
    ]);
    let diagnostics = |uri: &str, _: &[String]| match uri.rsplit('/').next().unwrap() {
        "broken.rs" => answers::error_at(1, 18, "E0425", "cannot find value `gone`"),
        "other.rs" => answers::failure(
            "ridx has no diagnostics for version 1: {\"detail\":\"notInAnyCrate\"}",
        ),
        _ => answers::no_diagnostics(),
    };
    let remote = gateway(json!([]), Vec::new(), diagnostics).await;
    let (from, to) = (ws.path("src/a/mod.rs"), ws.path("src/c/a.rs"));
    let mut plan = move_module(remote.addr(), &ws.root(), &from, &to)
        .await
        .unwrap();
    assert_eq!(plan.diagnostics, Vec::<String>::new());
    plan.write(false).unwrap();
    let there = ["mod.rs", "broken.rs", "other.rs", "notes.toml"];
    assert!(
        there
            .iter()
            .all(|file| ws.path("src/c/a").join(file).is_file()),
        "{plan:?}"
    );
}

/// The analyzer lists `super` and `self` as uses of a module. Every module with `use super::*` in its
/// tests was refused for them, forced or not.
#[tokio::test]
async fn a_module_with_tests_and_an_image_moves() {
    let ws = Workspace::new(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub mod a;\npub mod c;\npub mod x;\n"),
        (
            "src/a/mod.rs",
            "pub mod deep;\npub fn f() -> u8 { 7 }\n#[cfg(test)]\nmod tests {\n    use super::*;\n    \
             #[test]\n    fn t() { assert_eq!(f(), 7); }\n}\n",
        ),
        ("src/a/deep.rs", "pub fn g() -> u8 { super::f() }\n"),
        ("src/c.rs", ""),
        (
            "src/x.rs",
            "use crate::a::{self, deep};\npub fn h() -> u8 { a::f() + deep::g() }\n",
        ),
    ]);
    std::fs::write(ws.path("src/a/icon.png"), [0x89, b'P', 0xff, 0]).unwrap();
    let mut uses = places(&ws, "src/a/mod.rs", "super");
    uses.extend(places(&ws, "src/a/deep.rs", "super"));
    for word in ["a::{", "self", "a::f"] {
        uses.extend(places(&ws, "src/x.rs", word));
    }
    let remote = gateway(json!([]), uses, |_, _| answers::no_diagnostics()).await;
    let (from, to) = (ws.path("src/a/mod.rs"), ws.path("src/c/a.rs"));
    let mut plan = move_module(remote.addr(), &ws.root(), &from, &to)
        .await
        .unwrap();
    assert_eq!(plan.unmatched, Vec::<String>::new());
    plan.write(false).unwrap();
    assert_eq!(std::fs::read(ws.path("src/c/a/icon.png")).unwrap()[0], 0x89);
    assert!(!ws.path("src/a").exists());
    let compiled = compiler(&ws.root(), "module-with-tests", true);
    assert_eq!(compiled["passed"], true, "{compiled:#}");
}

/// `force` writes what could not be checked, and what leads to the old place is known without a
/// server. No crate has the file `src/old.rs`, which nobody changes.
#[tokio::test]
async fn a_move_that_was_not_checked_needs_force() {
    let ws = Workspace::new(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub mod a;\npub mod c;\n"),
        (
            "src/a/mod.rs",
            "pub mod b;\npub const HELP: &str = include_str!(\"b/help.txt\");\n",
        ),
        ("src/a/b/mod.rs", "pub const VALUE: u8 = 7;\n"),
        ("src/a/b/help.txt", "help\n"),
        ("src/c.rs", ""),
        ("src/old.rs", "#[path = \"a/b/mod.rs\"]\nmod b;\n"),
    ]);
    let failed = |_: &str, _: &[String]| answers::failure("the server is gone");
    let remote = gateway(json!([]), Vec::new(), failed).await;
    let (from, to) = (ws.path("src/a/b/mod.rs"), ws.path("src/c/b.rs"));
    let mut plan = move_module(remote.addr(), &ws.root(), &from, &to)
        .await
        .unwrap();
    let [unchecked, left] = &plan.diagnostics[..] else {
        panic!("{:?}", plan.diagnostics);
    };
    assert!(
        unchecked.starts_with("the result was not checked: "),
        "{unchecked}"
    );
    assert!(
        left.ends_with("which moves to src/c/b/mod.rs (src/old.rs:2:5)"),
        "{left}"
    );
    assert!(plan.write(false).is_err() && from.is_file());
    plan.write(true).unwrap();
    assert!(ws.path("src/c/b/help.txt").is_file() && !ws.path("src/a/b").exists());
    let help = "pub const HELP: &str = include_str!(\"../c/b/help.txt\");\n";
    assert_eq!(ws.read("src/a/mod.rs"), help);
}

/// The import kept its old path in the braces, and the move was refused for the import that it no
/// longer had.
#[tokio::test]
async fn an_import_that_gives_an_item_another_name_moves_with_it() {
    let ws = Workspace::new(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", "pub mod a;\npub mod b;\npub mod x;\n"),
        (
            "src/a.rs",
            "pub fn end() -> u8 {\n    7\n}\n\npub fn start() -> u8 {\n    1\n}\n",
        ),
        (
            "src/b.rs",
            "use crate::a::end as of_a;\n\npub fn twice() -> u8 {\n    of_a() * 2\n}\n\n\
             macro_rules! seven {\n    () => {\n        $crate::a::end()\n    };\n}\n\n\
             pub mod inner {\n    pub fn seven() -> u8 {\n        seven!()\n    }\n}\n",
        ),
        (
            "src/x.rs",
            "use super::a::{end as a_end, start as a_start};\n\npub fn both() -> u8 {\n    \
             a_end() + a_start()\n}\n",
        ),
    ]);
    let mut uses = Vec::new();
    for (file, words) in [
        ("src/b.rs", &["end as", "of_a()", "end()"][..]),
        ("src/x.rs", &["end as", "a_end()"]),
    ] {
        for word in words {
            uses.extend(places(&ws, file, word));
        }
    }
    let symbols = json!([
        answers::document_symbol("end", 12, 1, 3, 8),
        answers::document_symbol("start", 12, 5, 7, 8)
    ]);
    let remote = gateway(symbols, uses, |_, _| answers::no_diagnostics()).await;
    let (from, to): (PathBuf, PathBuf) = (ws.path("src/a.rs"), ws.path("src/b.rs"));
    let moved = move_item(remote.addr(), &ws.root(), &from, 1, 8, &to, true, false)
        .await
        .unwrap();
    assert!(moved.applied, "{moved:?}");
    let importer = ws.read("src/x.rs");
    assert!(
        importer.contains("use super::b::end as a_end;"),
        "{importer}"
    );
    assert!(
        importer.starts_with("use super::a::start as a_start;\n"),
        "{importer}"
    );
    let target = ws.read("src/b.rs");
    assert!(target.starts_with("use crate::b::end as of_a;"), "{target}");
    // In a module that calls the macro there is no `self::end`.
    assert!(target.contains("        $crate::b::end()\n"), "{target}");
    let compiled = compiler(&ws.root(), "other-names", true);
    assert_eq!(compiled["passed"], true, "{compiled:#}");
}

/// The library lost the name, or had it for itself alone, and nothing in the checkout noticed.
#[tokio::test]
async fn a_re_export_of_an_item_stays_one() {
    let ws = Workspace::new(&[
        ("Cargo.toml", MANIFEST),
        (
            "src/lib.rs",
            "pub mod a;\npub mod b;\npub mod x;\npub use a::{end, start};\n\n\
             pub fn one() -> u8 {\n    end()\n}\n\n\
             pub mod prelude {\n    pub use super::a::*;\n}\n",
        ),
        (
            "src/a.rs",
            "pub fn end() -> u8 {\n    7\n}\n\npub fn start() -> u8 {\n    1\n}\n",
        ),
        ("src/b.rs", ""),
        (
            "src/x.rs",
            "pub use crate::a::end as last;\n\nmod inner {\n    pub(crate) use crate::a::{end, start};\n\n    \
             pub fn f() -> u8 {\n        end() + start()\n    }\n}\n\n\
             pub fn two() -> u8 {\n    inner::f() + inner::end()\n}\n",
        ),
    ]);
    let mut uses = places(&ws, "src/lib.rs", "end");
    uses.extend(places(&ws, "src/x.rs", "end"));
    let symbols = json!([
        answers::document_symbol("end", 12, 1, 3, 8),
        answers::document_symbol("start", 12, 5, 7, 8)
    ]);
    let remote = gateway(symbols, uses, |_, _| answers::no_diagnostics()).await;
    let (from, to): (PathBuf, PathBuf) = (ws.path("src/a.rs"), ws.path("src/b.rs"));
    let moved = move_item(remote.addr(), &ws.root(), &from, 1, 8, &to, true, false)
        .await
        .unwrap();
    assert!(moved.applied, "{moved:?}");
    assert!(
        ws.read("src/lib.rs").contains(
            "pub use a::start;\npub use b::end;\n\npub fn one() -> u8 {\n    end()\n}\n\n\
             pub mod prelude {\n    pub use super::a::*;\n    pub use crate::b::end;\n}\n"
        ),
        "{}",
        ws.read("src/lib.rs")
    );
    assert!(
        ws.read("src/x.rs").starts_with(
            "pub use crate::b::end as last;\n\nmod inner {\n    pub(crate) use crate::a::start;\n    \
             pub(crate) use crate::b::end;\n\n    pub fn f()"
        ),
        "{}",
        ws.read("src/x.rs")
    );
    let compiled = compiler(&ws.root(), "item-re-exported", true);
    assert_eq!(compiled["passed"], true, "{compiled:#}");
}
