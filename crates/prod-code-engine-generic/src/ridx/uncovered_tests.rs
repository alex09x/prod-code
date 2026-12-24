/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::super::coverage::check_deletion;
use super::*;
use serde_json::json;

const B: &str = "/// Takes one.\npub fn take() -> u32 {\n    1\n}\n\npub fn only_tested() {}\n\npub fn unused() {}\n\n#[test]\nfn a_test() {\n    only_tested();\n}\n";

/// `b`, whose unit tests have no index, and `c`, which is indexed whole and says `unused` too.
fn workspace() -> tempfile::TempDir {
    let root = tempfile::tempdir().unwrap();
    for (path, text) in [
        ("Cargo.toml", "[workspace]\nmembers = [\"b\", \"c\"]\n"),
        (
            "b/Cargo.toml",
            "[package]\nname = \"b\"\nversion = \"0.1.0\"\n",
        ),
        ("b/src/lib.rs", B),
        ("b/target/debug/out.rs", "fn unused() {}\n"),
        (
            "c/Cargo.toml",
            "[package]\nname = \"c\"\nversion = \"0.1.0\"\n",
        ),
        ("c/src/lib.rs", "// unused, but known to the index\n"),
    ] {
        let path = root.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    root
}

/// What comes of deleting the function on 0-based `line` of `b/src/lib.rs`.
async fn delete(root: &Path, line: u64, lines: u64, missing: Value) -> Result<Value, String> {
    let uri = url::Url::from_file_path(root.join("b/src/lib.rs"))
        .unwrap()
        .to_string();
    let at = |line: u64| json!({ "line": line, "character": 0 });
    let edit = json!({ "changes": { uri.clone(): [
        { "range": { "start": at(line), "end": at(line + lines) }, "newText": "" }
    ]}});
    let status = json!({ "roots": [{ "root": root, "indexed": true, "notIndexed": missing }] });
    let request =
        json!({ "textDocument": { "uri": uri }, "position": { "line": line, "character": 7 } });
    check_deletion(&status, request, edit)
        .await
        .map_err(|error| format!("{error:#}"))
}

fn tests_of_b() -> Value {
    json!([{ "package": "b", "target": "b", "kind": "lib", "tests": true, "reason": "dependency", "needs": ["a"] }])
}

#[tokio::test]
async fn an_item_named_where_the_index_has_nothing_is_not_deleted() {
    let root = workspace();
    let refused = delete(root.path(), 5, 1, tests_of_b()).await.unwrap_err();
    for part in [
        "the unit tests of `b` of b (a does not compile)",
        "`only_tested` stands at b/src/lib.rs:12",
        "Nothing is deleted",
    ] {
        assert!(refused.contains(part), "missing {part}: {refused}");
    }
}

/// The declaration itself, build outputs and packages the index has whole are no such places.
#[tokio::test]
async fn an_item_named_nowhere_else_in_those_packages_is_deleted() {
    let root = workspace();
    assert!(delete(root.path(), 7, 1, tests_of_b()).await.is_ok());
    // With a whole index ridx alone decides, as before.
    assert!(delete(root.path(), 5, 1, json!([])).await.is_ok());
    assert!(delete(root.path(), 5, 1, Value::Null).await.is_ok());
}

#[tokio::test]
async fn an_item_that_cannot_be_read_is_not_deleted() {
    let root = workspace();
    let refused = delete(root.path(), 400, 1, tests_of_b()).await.unwrap_err();
    assert!(refused.contains("could not be read"), "{refused}");
}

#[test]
fn words_have_the_columns_the_protocol_counts() {
    let found: Vec<_> = words("let ж𐐀 = r#type(b_1);").collect();
    assert_eq!(
        found,
        [(0, "let"), (4, "ж𐐀"), (10, "r"), (12, "type"), (17, "b_1")]
    );
}
