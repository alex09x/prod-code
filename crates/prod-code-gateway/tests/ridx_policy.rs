/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A restricted checkout must never execute workspace code, even on first load.

use prod_code_gateway::workspace::WorkspaceManager;
use serde_json::json;
use std::sync::Arc;

#[tokio::test]
async fn restricted_rust_indexes_without_running_the_builder_or_derive() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let marker = root.join("ran");
    let touch = format!("std::fs::write({:?}, \"ran\").unwrap();", marker);
    for (path, text) in [
        ("prod-code.toml", "[rust]\nbuild_scripts=false\n".to_string()),
        ("Cargo.toml", "[package]\nname='probe'\nversion='0.1.0'\nedition='2021'\n[dependencies]\nmacros={path='macros'}\n".into()),
        ("build.rs", format!("fn main() {{ {touch} }}")),
        ("src/lib.rs", "#[derive(macros::Marker)]\npub struct IndexedItem;\n".into()),
        ("macros/Cargo.toml", "[package]\nname='macros'\nversion='0.1.0'\nedition='2021'\n[lib]\nproc-macro=true\n".into()),
        ("macros/src/lib.rs", format!("extern crate proc_macro; use proc_macro::TokenStream; #[proc_macro_derive(Marker)] pub fn derive(_: TokenStream) -> TokenStream {{ {touch} TokenStream::new() }}")),
    ] {
        let path = root.join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let manager = Arc::new(WorkspaceManager::new());
    let lease = manager.get_or_load(&root, "rust").await.unwrap();
    let primary = lease.generic_engine.as_ref().unwrap();
    assert!(primary.config.is_ridx());
    assert_eq!(primary.config.env["RIDX_NO_BUILD_SCRIPTS"], "1");
    let answer = primary
        .send_request("workspace/symbol", json!({"query":"IndexedItem"}))
        .await
        .unwrap();
    assert!(
        answer["result"].to_string().contains("IndexedItem"),
        "{answer}"
    );
    assert!(
        !marker.exists(),
        "indexing executed a build script or derive"
    );
    let validation = lease
        .workspace()
        .validation_view(manager.admission())
        .await
        .unwrap();
    let other = validation.generic_engine.as_ref().unwrap();
    assert!(!Arc::ptr_eq(primary, other));
    assert_eq!(other.config.env["RIDX_NO_BUILD_SCRIPTS"], "1");
    let uri = url::Url::from_file_path(root.join("src/lib.rs"))
        .unwrap()
        .to_string();
    other
        .send_session_notification(
            1,
            "textDocument/didOpen",
            json!({"textDocument":{
                "uri":uri,"languageId":"rust","version":1,"text":"pub struct Proposed;"
            }}),
        )
        .await
        .unwrap();
    let reason = other.ridx_diagnostics(&uri).await.unwrap().unwrap_err();
    assert!(
        format!("{reason:#}").contains("buildScriptsOff"),
        "{reason:#}"
    );
    assert!(
        !marker.exists(),
        "validation executed a build script or derive"
    );
}

#[tokio::test]
async fn rust_module_and_rewrite_requests_reach_the_declared_server_methods() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let src = root.join("src");
    std::fs::create_dir(&src).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname='probe'\nversion='0.1.0'\nedition='2021'\n",
    )
    .unwrap();
    std::fs::write(
        src.join("lib.rs"),
        "#[path=\"ops.rs\"] pub mod arithmetic;\n",
    )
    .unwrap();
    let file = src.join("ops.rs");
    let source = "pub fn sub(a:i32,b:i32)->i32 { a-b }\npub fn diff()->i32 { sub(7, 2) }\n";
    std::fs::write(&file, source).unwrap();
    let manager = Arc::new(WorkspaceManager::new());
    let lease = manager.get_or_load(&root, "rust").await.unwrap();
    let server = lease.generic_engine.as_ref().unwrap();
    let uri = url::Url::from_file_path(&file).unwrap().to_string();
    let module = server
        .send_request("prodCode/modulePath", json!({"textDocument":{"uri":uri}}))
        .await
        .unwrap();
    assert_eq!(module["result"], "probe::arithmetic", "{module}");
    let edit = server
        .send_request(
            "prodCode/structuralReplace",
            json!({
                "rule":"sub($a, $b) ==>> sub($b, $a)",
                "scope":file, "textDocument":{"uri":uri}, "position":{"line":0,"character":0}
            }),
        )
        .await
        .unwrap();
    let changes = &edit["result"]["documentChanges"];
    assert_eq!(changes.as_array().map(Vec::len), Some(1), "{edit}");
    assert_eq!(changes[0]["textDocument"]["uri"], uri);
    assert_eq!(
        changes[0]["edits"][0]["newText"],
        source.replace("sub(7, 2)", "sub(2, 7)")
    );
    assert_eq!(std::fs::read_to_string(file).unwrap(), source);
}
