/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::{WorkspaceManager, start_engines_with};
use prod_code_engine_generic::RustServer;
use std::sync::Arc;

#[tokio::test]
async fn a_rust_workspace_without_ridx_fails_naming_the_server_and_the_remedy() {
    let dir = tempfile::tempdir().expect("tempdir");
    let manager = Arc::new(WorkspaceManager::new());
    let err = match start_engines_with(&manager, dir.path(), "rust", true, RustServer::Ridx, None)
        .await
    {
        Ok(_) => panic!("a Rust workspace must not load without ridx, nor fall back"),
        Err(err) => format!("{err:#}"),
    };
    assert!(
        err.contains("`ridx`") && err.contains("unavailable"),
        "{err}"
    );
    assert!(err.contains("Install ridx"), "{err}");
    assert!(err.contains("--rust-server rust-analyzer"), "{err}");
    assert!(err.contains("node that lists Rust"), "{err}");
    let root = dir.path().to_string_lossy();
    assert!(!err.contains(root.as_ref()), "{err}");
    assert!(!err.contains("No such file"), "{err}");
}
