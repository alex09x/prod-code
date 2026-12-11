/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A bare-name hit is checked against the current source (#2147): an index that is behind the
//! source never answers with the row of another declaration.

use super::verify_unqualified;
use crate::protocol::McpContentItem;
use crate::tools::symbols::sources::RemoteSources;
use crate::tools::symbols::types::SymbolHit;
use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use std::path::{Path, PathBuf};

#[path = "verify_hits_kind_tests.rs"]
mod kinds;
#[path = "verify_hits_owner_tests.rs"]
mod owners;

const STALE: &str = "index is behind the source";

fn hit(path: &Path, kind: &'static str, line: u32, col: u32) -> SymbolHit {
    SymbolHit {
        path: path.to_path_buf(),
        name: "helper_b".to_string(),
        kind,
        container: None,
        line,
        col,
    }
}

/// Where `helper_b` hits of `kind` indexed at `at` are answered once `file` holds `text`:
/// their (line, column) positions, or the refusal.
fn answered(
    file: &str,
    text: &str,
    kind: &'static str,
    at: &[(u32, u32)],
) -> Result<Vec<(u32, u32)>, String> {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join(file);
    std::fs::write(&path, text).unwrap();
    let hits = at.iter().map(|(l, c)| hit(&path, kind, *l, *c)).collect();
    verify_unqualified("helper_b", hits, &RemoteSources::new())
        .map(|kept| kept.iter().map(|h| (h.line, h.col)).collect())
        .map_err(|error| error.to_string())
}

fn function(file: &str, text: &str, line: u32, col: u32) -> Result<Vec<(u32, u32)>, String> {
    answered(file, text, "Function", &[(line, col)])
}

fn refused(result: Result<Vec<(u32, u32)>, String>) -> bool {
    result.is_err_and(|error| error.contains(STALE))
}

/// Two rows inserted above: `helper_a` now sits at row 3, where `helper_b` was indexed.
const MOVED: &str = "// one\n// two\npub fn helper_a() { 1 }\n\npub fn helper_b() { 2 }\n";

#[test]
fn rows_inserted_above_move_the_hit_to_the_current_row() {
    assert_eq!(function("lib.rs", MOVED, 3, 8), Ok(vec![(5, 8)]));
    // The row that now holds the other declaration also calls the name.
    let calls = "pub fn helper_a() -> u32 { helper_b() }\npub fn helper_b() -> u32 { 2 }\n";
    assert_eq!(function("lib.rs", calls, 1, 8), Ok(vec![(2, 8)]));
}

#[test]
fn the_name_at_the_indexed_column_must_be_a_declaration() {
    // A call at the very column the index gives, inside another function.
    let call = "pub fn helper_a() -> u32 {\n    let mut x = 1;\n  x += helper_b();\n    x\n}\n\npub fn helper_b() -> u32 { 2 }\n";
    assert_eq!(function("lib.rs", call, 3, 8), Ok(vec![(7, 8)]));
    // A comment and a string that mention it there.
    let mentions = "pub fn helper_a() {\n    // helper_b runs later\n    let _ = \"helper_b\";\n}\npub fn helper_b() {}\n";
    assert_eq!(function("lib.rs", mentions, 2, 8), Ok(vec![(5, 8)]));
    assert_eq!(function("lib.rs", mentions, 3, 14), Ok(vec![(5, 8)]));
    // A macro argument inside a body, and a field of a struct literal.
    let nested = "fn helper_a() {\n    println!(\"{}\", helper_b());\n    let _ = S { helper_b: 1 };\n}\nfn helper_b() -> u32 { 2 }\n";
    assert_eq!(function("lib.rs", nested, 2, 20), Ok(vec![(5, 4)]));
    assert_eq!(function("lib.rs", nested, 3, 17), Ok(vec![(5, 4)]));
}

#[test]
fn a_function_hit_is_not_a_local_binding_of_the_same_name() {
    let text = "pub fn helper_a() {\n    let helper_b = 1;\n}\npub fn helper_b() {}\n";
    assert_eq!(function("lib.rs", text, 2, 9), Ok(vec![(4, 8)]));
    assert_eq!(
        answered("lib.rs", text, "Variable", &[(2, 9)]),
        Ok(vec![(2, 9)])
    );
}

#[test]
fn a_stale_hit_with_no_single_declaration_is_refused() {
    let gone = "pub fn helper_a() {\n    other::helper_b();\n}\n";
    assert!(refused(function("lib.rs", gone, 2, 12)));
    assert!(refused(function("lib.rs", gone, 9, 1)));
    let twice = "// moved\n#[cfg(unix)]\nfn helper_b() {}\n#[cfg(windows)]\nfn helper_b() {}\n";
    assert!(refused(function("lib.rs", twice, 2, 4)));
    // Both rows of a current index stay, as two candidates.
    assert_eq!(
        answered("lib.rs", twice, "Function", &[(3, 4), (5, 4)]),
        Ok(vec![(3, 4), (5, 4)])
    );
    // Two stale hits that move to the one declaration are one candidate.
    assert_eq!(
        answered("lib.rs", MOVED, "Function", &[(3, 8), (4, 1)]),
        Ok(vec![(5, 8)])
    );
}

#[test]
fn a_function_hit_is_not_moved_to_a_type_of_the_same_name() {
    let text = "// one\n// two\npub struct helper_b;\n";
    assert!(refused(function("lib.rs", text, 2, 4)));
    // A type hit is likewise not moved to a function.
    let func = "// one\n// two\npub fn helper_b() {}\n";
    assert!(refused(answered("lib.rs", func, "Struct", &[(2, 4)])));
}

#[test]
fn a_stale_column_on_the_right_line_is_corrected() {
    assert_eq!(
        function("lib.rs", "pub fn helper_b() {}\n", 1, 1),
        Ok(vec![(1, 8)])
    );
    // To the declaration, not to an earlier mention on the line.
    let line = "fn helper_a() { helper_b() } fn helper_b() {}\n";
    assert_eq!(function("lib.rs", line, 1, 1), Ok(vec![(1, 33)]));
    // A UTF-16 column after a character outside the basic plane.
    let wide = "/* 😀 */ fn helper_b() {}\n";
    assert_eq!(function("lib.rs", wide, 1, 1), Ok(vec![(1, 13)]));
    // A Go method follows its receiver, not a keyword.
    let method = "package p\n\nfunc (x T) helper_b() {}\n";
    assert_eq!(function("p.go", method, 3, 1), Ok(vec![(3, 12)]));
    // A C prototype has no keyword at all.
    assert_eq!(
        function("p.h", "int helper_b(void);\n", 1, 1),
        Ok(vec![(1, 5)])
    );
}

#[test]
fn rust_imports_and_item_macros_keep_their_hits() {
    let reexport = "pub use inner::helper_b;\nmod inner {\n    pub fn helper_b() {}\n}\n";
    assert_eq!(
        answered("lib.rs", reexport, "Function", &[(1, 16), (3, 12)]),
        Ok(vec![(1, 16), (3, 12)])
    );
    // A file the parser cannot finish (an unclosed brace) still has its `use` and its items.
    let unclosed = "pub struct helper_b<T> {\n\npub use self::inner::{helper_b, Other};\n\npub fn other() {}\n";
    assert_eq!(
        answered("lib.rs", unclosed, "Struct", &[(3, 23), (1, 12)]),
        Ok(vec![(3, 23), (1, 12)])
    );
    let generated = "lazy_static! {\n    static ref helper_b: u32 = 1;\n}\n";
    assert_eq!(
        answered("lib.rs", generated, "Variable", &[(2, 16)]),
        Ok(vec![(2, 16)])
    );
}

#[test]
fn expression_calls_on_an_indexed_row_are_not_declarations() {
    for (file, caller, declaration, col) in [
        (
            "a.py",
            "def helper_a(): return 2 * helper_b()",
            "def helper_b(): pass",
            5,
        ),
        (
            "a.py",
            "def helper_a(): return obj.helper_b()",
            "def helper_b(): pass",
            5,
        ),
        (
            "p.go",
            "func helper_a() int { return 2 * helper_b() }",
            "func helper_b() int { return 1 }",
            6,
        ),
        (
            "a.ts",
            "const helper_a = () => 2 * helper_b()",
            "function helper_b() {}",
            10,
        ),
    ] {
        let indexed = caller.find("helper_b").unwrap() as u32 + 1;
        assert!(refused(function(file, caller, 1, indexed)), "{caller}");
        let moved = format!("{caller}\n{declaration}\n");
        assert_eq!(function(file, &moved, 1, 1), Ok(vec![(2, col)]), "{caller}");
    }
}

#[test]
fn declaration_text_in_rust_comments_and_literals_cannot_receive_a_stale_hit() {
    for mention in [
        "// fn helper_b() {}",
        "/*\nfn helper_b() {}\n*/",
        "const S: &str = \"fn helper_b() {}\";",
        "const S: &str = r###\"\nfn helper_b() {}\n\"###;",
    ] {
        assert!(refused(function("lib.rs", mention, 9, 4)), "{mention}");
    }
}

#[test]
fn other_languages_keep_correct_positions_and_drop_plain_uses() {
    // Forms no keyword introduces stay where the index says they are.
    let go = "package p\n\ntype T interface {\n\thelper_b()\n}\n";
    assert_eq!(function("p.go", go, 4, 2), Ok(vec![(4, 2)]));
    let ts = "class A {\n  helper_b() {\n    return 1;\n  }\n}\n";
    assert_eq!(function("a.ts", ts, 2, 3), Ok(vec![(2, 3)]));
    let cpp = "class helper_b {\npublic:\n    helper_b();\n};\n";
    assert_eq!(
        answered("a.hpp", cpp, "Constructor", &[(3, 5)]),
        Ok(vec![(3, 5)])
    );
    let json = "{\n  \"helper_b\": 1\n}\n";
    assert_eq!(
        answered("a.json", json, "Property", &[(2, 4)]),
        Ok(vec![(2, 4)])
    );
    let keyed = "export const table = {\n  'helper_b': 1,\n};\n";
    assert_eq!(
        answered("a.ts", keyed, "Property", &[(2, 4)]),
        Ok(vec![(2, 4)])
    );
    // A call, a comment and a value are not the declaration: the hit moves to it.
    let go = "package p\n\n// helper_b is below\nfunc helper_a() {\n\thelper_b()\n\tx := helper_b\n}\n\nfunc helper_b() {}\n";
    for at in [(3, 4), (5, 2), (6, 7)] {
        assert_eq!(function("p.go", go, at.0, at.1), Ok(vec![(9, 6)]), "{at:?}");
    }
    let py = "def helper_a():\n    helper_b()\n    return obj.helper_b(1)\n\ndef helper_b():\n    pass\n";
    assert_eq!(function("a.py", py, 2, 5), Ok(vec![(5, 5)]));
    assert_eq!(function("a.py", py, 3, 16), Ok(vec![(5, 5)]));
    let ts = "function helper_a() {\n  helper_b();\n}\nfunction helper_b() {}\n";
    assert_eq!(function("a.ts", ts, 2, 3), Ok(vec![(4, 10)]));
    // C declares a function with no keyword, so a stale hit there has nowhere to move.
    let c = "int helper_a(void)\n{\n    return helper_b();\n}\nint helper_b(void) { return 2; }\n";
    assert!(refused(function("a.c", c, 3, 12)));
    assert_eq!(function("a.c", c, 5, 5), Ok(vec![(5, 5)]));
}

#[test]
fn hits_that_no_index_left_behind_pass_unchanged() {
    // A file that cannot be read here.
    let missing = PathBuf::from("/nonexistent/prod-code-2147/lib.rs");
    let kept = verify_unqualified(
        "helper_b",
        vec![hit(&missing, "Function", 3, 8)],
        &RemoteSources::new(),
    )
    .unwrap();
    assert_eq!((kept[0].line, kept[0].col), (3, 8));
    // The same file read from the gateway is checked like a local one.
    let texts = RemoteSources::from([(missing.clone(), MOVED.to_string())]);
    let kept =
        verify_unqualified("helper_b", vec![hit(&missing, "Function", 3, 8)], &texts).unwrap();
    assert_eq!((kept[0].line, kept[0].col), (5, 8));
    // A declaration this resolution read from the source itself.
    assert_eq!(
        answered("lib.rs", MOVED, "Declaration", &[(3, 8)]),
        Ok(vec![(3, 8)])
    );
    assert!(
        verify_unqualified("helper_b", Vec::new(), &texts)
            .unwrap()
            .is_empty()
    );
}

/// `helper_b` is at row 3 when the index answers.
const ORIGINAL: &str = "pub fn helper_a() { 1 }\n\npub fn helper_b() { 2 }\n";
const CARGO_TOML: &str =
    "[package]\nname = \"stale_index_fixture\"\nversion = \"0.1.0\"\nedition = \"2021\"\n";

/// The regression of #2147 through the resolver and `code_definition`: the index keeps answering
/// `helper_b` at row 3 after two rows were inserted above it.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn a_bare_name_is_not_answered_with_the_function_now_at_its_indexed_row() {
    let ws = Workspace::new(&[("Cargo.toml", CARGO_TOML), ("src/lib.rs", ORIGINAL)]);
    let lib = ws.path("src/lib.rs");
    let path = lib.clone();
    let gateway = ScriptedGateway::start(move |method, params| match method {
        "workspace/symbol" => serde_json::json!([answers::symbol("helper_b", 12, &path, 3, 8)]),
        "textDocument/definition" => serde_json::json!([{
            "uri": params["textDocument"]["uri"],
            "range": {"start": params["position"], "end": params["position"]}
        }]),
        _ => serde_json::Value::Null,
    })
    .await;
    let root = ws.root();
    let resolve = || crate::tools::symbols::resolve_symbol(gateway.addr(), &root, "helper_b", None);
    let define = || async {
        let args = serde_json::json!({ "symbol": "helper_b", "body": true });
        match crate::tools::execute_tool(gateway.addr(), &root, "code_definition", args).await {
            Ok(result) => result
                .content
                .iter()
                .map(|McpContentItem::Text { text }| text.as_str())
                .collect::<Vec<_>>()
                .join("\n"),
            Err(error) => format!("{error:#}"),
        }
    };

    let found = resolve().await.unwrap();
    assert_eq!((found.line, found.col), (3, 8));
    assert!(define().await.contains("helper_b"));

    std::fs::write(&lib, MOVED).unwrap();
    let found = resolve().await.unwrap();
    assert_eq!((found.line, found.col), (5, 8), "{found:?}");
    let text = define().await;
    assert!(text.contains(&format!("{}:5:8", lib.display())), "{text}");
    assert!(!text.contains("helper_a"), "{text}");

    // With the function gone the answer is the refusal, never the function at its old row.
    std::fs::write(&lib, "// one\n// two\npub fn helper_a() { 1 }\n").unwrap();
    let error = resolve().await.unwrap_err().to_string();
    assert!(error.contains(STALE), "{error}");
    let text = define().await;
    assert!(
        text.contains(STALE) && !text.contains("pub fn helper_a"),
        "{text}"
    );
}
