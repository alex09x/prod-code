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
use std::sync::Arc;

/// An installer puts its files in place while a server starts. They were looked at after the start,
/// so the next version counted as the one that runs, and the old one went on without a word.
#[cfg(unix)]
#[tokio::test]
async fn a_server_whose_file_is_replaced_during_its_start_counts_as_replaced() {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::tempdir().expect("tempdir");
    let run = crate::lsp::test_support::scripted_server_args(dir.path(), serde_json::json!({}));
    let ridx = dir.path().join("ridx");
    for (replace, is_replaced) in [("true", false), ("cp \"$0\" next && mv next \"$0\"", true)] {
        let script = format!(
            "#!/bin/sh\n{replace}\nexec python3 '{}' '{}'\n",
            run[0], run[1]
        );
        std::fs::write(&ridx, script).unwrap();
        std::fs::set_permissions(&ridx, std::fs::Permissions::from_mode(0o755)).unwrap();
        let manager = Arc::new(WorkspaceManager::new());
        let started = start_engines_with(&manager, dir.path(), "rust", true, Some(&ridx)).await;
        let (engines, files) = started.expect("the scripted server starts");
        assert!(engines.0.is_some_and(|engine| engine.is_alive()));
        assert_eq!(files.are_replaced(), is_replaced);
    }
}

#[tokio::test]
async fn a_rust_workspace_without_ridx_fails_naming_the_server_and_the_remedy() {
    let dir = tempfile::tempdir().expect("tempdir");
    let manager = Arc::new(WorkspaceManager::new());
    let err = match start_engines_with(&manager, dir.path(), "rust", true, None).await {
        Ok(_) => panic!("a Rust workspace must not load without ridx, nor fall back"),
        Err(err) => format!("{err:#}"),
    };
    assert!(
        err.contains("`ridx`") && err.contains("unavailable"),
        "{err}"
    );
    assert!(err.contains("Install ridx"), "{err}");
    assert!(err.contains("ridx-driver"), "{err}");
    assert!(err.contains("node that lists Rust"), "{err}");
    let root = dir.path().to_string_lossy();
    assert!(!err.contains(root.as_ref()), "{err}");
    assert!(!err.contains("No such file"), "{err}");
}
