/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Symbol edits and refactorings of a preview, over a gateway with scripted answers.

use super::*;
use prod_code_testkit::{ScriptedGateway, Workspace, answers};

const LIB: &str = "\
/// Old.
pub fn old_name() -> u8 {
    1
}

pub fn caller() -> u8 {
    old_name()
}
";

fn workspace() -> Workspace {
    Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"a\"\nversion = \"0.1.0\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", LIB),
        ("src/other.rs", "// other\n"),
    ])
}

/// Answers for `LIB`: its two functions, and a rename as a ranged edit per occurrence.
async fn gateway(ws: &Workspace) -> ScriptedGateway {
    let path = ws.path("src/lib.rs");
    ScriptedGateway::start(move |method, _| match method {
        "textDocument/documentSymbol" => json!([
            answers::document_symbol("old_name", 12, 2, 4, 8),
            answers::document_symbol("caller", 12, 6, 8, 8),
        ]),
        "workspace/symbol" => json!([
            answers::symbol("old_name", 12, &path, 2, 8),
            answers::symbol("caller", 12, &path, 6, 8),
        ]),
        "textDocument/rename" => {
            answers::ranged(&path, &[(2, 8, 8, "new_name"), (7, 5, 8, "new_name")])
        }
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => Value::Null,
    })
    .await
}

async fn step(ws: &Workspace, tool: &str, args: Value) -> Result<Value> {
    let remote = gateway(ws).await.addr();
    invoke(remote, &ws.root(), tool, args).await
}

#[tokio::test]
async fn a_symbol_is_read_and_edited_beside_text_edits() {
    let ws = workspace();
    let read = step(&ws, "read", json!({"symbol":"old_name"})).await;
    let read = read.unwrap();
    assert_eq!(read["path"], "src/lib.rs", "{read}");
    assert_eq!(
        read["text"],
        "/// Old.\npub fn old_name() -> u8 {\n    1\n}\n"
    );

    let edits = json!([
        {"op":"replace_body","symbol":"old_name","path":"src/lib.rs","text":"2"},
        {"op":"set_doc","symbol":"caller","text":"Calls it."},
        {"path":"src/other.rs","old":"other","new":"changed"},
    ]);
    let preview = step(&ws, "preview", json!({"edits":edits})).await.unwrap();
    assert_eq!(ws.read("src/lib.rs"), LIB);
    step(&ws, "apply", json!({"files":preview["files"]}))
        .await
        .unwrap();
    crate::sync::clear_sync_cache(&ws.root().canonicalize().unwrap());
    let expected = LIB
        .replace("    1\n", "    2\n")
        .replace("pub fn caller", "/// Calls it.\npub fn caller");
    assert_eq!(ws.read("src/lib.rs"), expected);
    assert_eq!(ws.read("src/other.rs"), "// changed\n");
}

#[tokio::test]
async fn a_refactoring_is_previewed_with_the_edits_around_it() {
    let ws = workspace();
    let rename = json!({"op":"refactor","tool":"code_rename","args":{
        "path":"src/lib.rs","line":2,"character":8,"new_name":"new_name"
    }});
    let edits = json!([rename, {"op":"replace_body","symbol":"old_name","text":"2"}]);
    let preview = step(&ws, "preview", json!({"edits":edits})).await.unwrap();
    assert_eq!(ws.read("src/lib.rs"), LIB, "a preview writes nothing");
    step(&ws, "apply", json!({"files":preview["files"]}))
        .await
        .unwrap();
    crate::sync::clear_sync_cache(&ws.root().canonicalize().unwrap());
    let expected = LIB
        .replace("old_name", "new_name")
        .replace("    1\n", "    2\n");
    assert_eq!(ws.read("src/lib.rs"), expected);
}

#[tokio::test]
async fn a_refactoring_that_meets_another_edit_or_takes_over_the_workflow_is_refused() {
    let ws = workspace();
    let rename = |extra: Value| {
        let mut args = json!({"path":"src/lib.rs","line":2,"character":8,"new_name":"new_name"});
        for (key, value) in extra.as_object().unwrap() {
            args[key] = value.clone();
        }
        json!({"op":"refactor","tool":"code_rename","args":args})
    };
    let overlap = json!({"path":"src/lib.rs","old":"    old_name()","new":"    0"});
    let unknown = json!({"op":"refactor","tool":"code_exec","args":{"command":"true"}});
    for (edits, reason) in [
        (json!([rename(json!({})), overlap]), "overlap"),
        (
            json!([rename(json!({"workspace":"/"}))]),
            "set by the workflow",
        ),
        (
            json!([rename(json!({"apply":true}))]),
            "set by the workflow",
        ),
        (json!([unknown]), "code_exec"),
    ] {
        let error = step(&ws, "preview", json!({"edits":edits})).await;
        let error = format!("{:#}", error.unwrap_err());
        assert!(error.contains(reason), "{reason}: {error}");
        assert_eq!(ws.read("src/lib.rs"), LIB);
    }
}
