/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::path::Path;

/// The same snapshot controls the editor process and the primary LSP engine.
pub(crate) fn build_scripts_allowed(root: &Path) -> bool {
    prod_code_engine_rust::ProdCodeConfig::load(root)
        .rust
        .build_scripts
}
#[test]
fn restricted_workspace_sets_the_ridx_policy() {
    let dir = tempfile::tempdir().unwrap();
    assert!(build_scripts_allowed(dir.path()));
    std::fs::write(
        dir.path().join("prod-code.toml"),
        "[rust]\nbuild_scripts = false\n",
    )
    .unwrap();
    assert!(!build_scripts_allowed(dir.path()));
    std::fs::write(
        dir.path().join("prod-code.toml"),
        "[rust]\nbuild_scripts = true\n",
    )
    .unwrap();
    assert!(build_scripts_allowed(dir.path()));
}
