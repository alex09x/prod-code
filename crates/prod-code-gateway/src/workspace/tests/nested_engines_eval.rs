/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! #1488: a change under a checkout reaches the Rust engine of a nested project loaded below
//! it, whose key is `checkout/<subpath>` and not the checkout's.

use crate::workspace::{WatchedChange, WorkspaceManager, watched_events};
use std::path::Path;
use std::sync::Arc;

fn project(root: &Path) {
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(
        root.join("Cargo.toml"),
        "[package]\nname = \"nested\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
    )
    .unwrap();
    std::fs::write(root.join("src/lib.rs"), "pub fn one() -> u8 { 1 }\n").unwrap();
    std::fs::write(
        root.join("prod-code.toml"),
        "[rust]\nproc_macro_srv = \"disabled\"\nbuild_scripts = false\n",
    )
    .unwrap();
}

#[tokio::test]
async fn nested_ridx_receives_only_its_own_watched_files() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let nested = root.join("tools/nested");
    project(root);
    project(&nested);
    let manager = Arc::new(WorkspaceManager::new());
    let main = manager.get_or_load(root, "rust").await.unwrap();
    let child = manager.get_or_load(&nested, "rust").await.unwrap();
    assert_eq!(manager.loaded_under(root).await.len(), 2);
    let file = nested.join("src/lib.rs");
    let events = [
        (file.clone(), WatchedChange::Changed),
        (root.join("src/lib.rs"), WatchedChange::Changed),
    ];
    assert_eq!(watched_events(&child.root, &events).len(), 1);
    assert_eq!(watched_events(&main.root, &events).len(), 2);
    let validation = child
        .workspace()
        .validation_view(manager.admission())
        .await
        .unwrap();
    std::fs::write(&file, "pub fn updated() {}").unwrap();
    for ws in manager.loaded_under(root).await {
        ws.notify_watched_files(&events).await;
    }
    let params = serde_json::json!({"textDocument":{"uri":url::Url::from_file_path(file).unwrap().to_string()}});
    for ws in [child.workspace(), &validation] {
        let answer = ws
            .generic_engine
            .as_ref()
            .unwrap()
            .send_request("textDocument/documentSymbol", params.clone())
            .await
            .unwrap();
        assert!(answer["result"].to_string().contains("updated"), "{answer}");
    }
}
#[test]
fn a_warm_rust_workspace_is_not_reused_after_its_inherited_policy_forbids_build_scripts() {
    let checkout = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(checkout.path().join(".git")).unwrap();
    let nested = checkout.path().join("crates/inner");
    std::fs::create_dir_all(&nested).unwrap();
    let ws = crate::workspace::SharedWorkspace::new(
        nested.clone(),
        "rust".to_string(),
        None,
        None,
        None,
        None,
    );
    assert!(ws.reusable_for("rust"));
    std::fs::write(
        checkout.path().join("prod-code.toml"),
        "[rust]\nbuild_scripts = false\n",
    )
    .unwrap();
    assert!(
        !ws.reusable_for("rust"),
        "loaded with build scripts allowed, now forbidden from the checkout"
    );
    // Loaded under the prohibition, it stays reusable while the prohibition holds.
    let guarded =
        crate::workspace::SharedWorkspace::new(nested, "rust".to_string(), None, None, None, None);
    assert!(guarded.reusable_for("rust"));
}
