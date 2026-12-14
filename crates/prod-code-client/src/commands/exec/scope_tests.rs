/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::verify_scope;

/// A `--path` inside this checkout scopes the run; one in another project is refused,
/// instead of this checkout's own project being checked under its name (#1478).
#[test]
fn a_path_outside_the_checkout_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    let this = dir.path().join("this");
    let other = dir.path().join("other");
    std::fs::create_dir_all(this.join("crates/inner")).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let inner = verify_scope(&this, &this, Some(std::path::Path::new("crates/inner"))).unwrap();
    assert!(inner.ends_with("crates/inner"), "{inner:?}");
    assert!(verify_scope(&this.join("crates"), &this, None).is_ok());
    let error = verify_scope(&this, &this, Some(std::path::Path::new("../other")))
        .expect_err("another project");
    assert!(
        error.to_string().contains("outside this checkout"),
        "{error}"
    );
}
