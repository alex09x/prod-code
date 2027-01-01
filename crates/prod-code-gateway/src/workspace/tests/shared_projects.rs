/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::lsp::test_support::ridx_server_answering;
use crate::workspace::SharedWorkspace;
use prod_code_engine_generic::GenericLspConfig;
use std::sync::Arc;

/// One Rust server opens the crates that share a file, and has to open the next one as well (#2456).
#[tokio::test]
async fn a_server_is_loaded_again_when_another_crate_shares_the_file() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    let add = |name: &str| {
        std::fs::create_dir_all(root.join(name).join("src")).unwrap();
        std::fs::write(root.join(name).join("Cargo.toml"), "[package]\n").unwrap();
        let uses = "#[path = \"../../x.rs\"]\nmod x;\n";
        std::fs::write(root.join(name).join("src/lib.rs"), uses).unwrap();
    };
    std::fs::write(root.join("x.rs"), "").unwrap();
    add("a");
    let answers = serde_json::json!({});
    let engine = ridx_server_answering(root, answers, GenericLspConfig::default()).await;
    let workspace = SharedWorkspace::new(
        root.to_path_buf(),
        "rust".to_string(),
        Some(Arc::new(engine)),
        None,
        None,
        None,
    );
    assert!(workspace.reusable_for("rust"));
    std::fs::write(
        root.join("a/src/lib.rs"),
        "#[path = \"../../x.rs\"]\nmod y;\n",
    )
    .unwrap();
    assert!(workspace.reusable_for("rust"), "the same crates");
    add("b");
    assert!(!workspace.reusable_for("rust"));
}
