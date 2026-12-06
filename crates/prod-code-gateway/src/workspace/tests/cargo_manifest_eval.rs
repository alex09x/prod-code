/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A changed Cargo manifest leaves a Rust Intelligence workspace loaded (#2111).

use std::sync::Arc;
use std::sync::atomic::Ordering;

use super::fixtures::generic_workspace;
use crate::workspace::manager::WorkspaceManager;
use crate::workspace::shared::SharedWorkspace;

fn paths(names: &[&str]) -> Vec<String> {
    names.iter().map(|name| name.to_string()).collect()
}

/// A build or a sync that rewrote `Cargo.lock` unloaded every engine of the checkout, so the
/// sessions of a ridx workspace were closed and ridx restarted, though it had been told of the
/// file and reindexes for it. Other servers, and other configuration files, still reload.
#[cfg(unix)]
#[tokio::test]
async fn a_cargo_manifest_change_unloads_only_what_does_not_follow_it() {
    let dir = tempfile::Builder::new()
        .prefix("cargo-manifest")
        .tempdir()
        .unwrap();
    let checkout = dir.path().join("app");
    let nested = checkout.join("tools");
    std::fs::create_dir_all(&nested).unwrap();
    let ridx = Arc::new(SharedWorkspace::new(
        checkout.clone(),
        "rust".to_string(),
        None,
        None,
        Some(Arc::new(
            crate::lsp::test_support::ridx_server(&checkout).await,
        )),
        None,
    ));
    let (python, _) = generic_workspace(&nested).await;

    let cargo = paths(&["Cargo.lock", "crates/core/Cargo.toml"]);
    assert!(!ridx.reloads_for(&cargo));
    assert!(ridx.reloads_for(&paths(&["rust-toolchain.toml"])));
    assert!(ridx.reloads_for(&paths(&["Cargo.lock", "prod-code.toml"])));
    assert!(python.reloads_for(&cargo));

    let manager = WorkspaceManager::new();
    manager.insert_ready_for_test(Arc::clone(&ridx)).await;
    manager.insert_ready_for_test(Arc::clone(&python)).await;
    assert_eq!(manager.unload_for_config_change(&checkout, &cargo).await, 1);
    let left = manager.loaded_under(&checkout).await;
    assert_eq!(left.len(), 1);
    assert!(Arc::ptr_eq(&left[0], &ridx));
    assert!(!ridx.unloaded.load(Ordering::SeqCst));
    assert!(python.unloaded.load(Ordering::SeqCst));

    let toolchain = paths(&["rust-toolchain.toml"]);
    assert_eq!(
        manager
            .unload_for_config_change(&checkout, &toolchain)
            .await,
        1
    );
    assert!(manager.loaded_under(&checkout).await.is_empty());
    assert!(ridx.unloaded.load(Ordering::SeqCst));
}
