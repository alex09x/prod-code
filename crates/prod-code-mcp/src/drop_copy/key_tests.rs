/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;
use std::path::Path;

#[test]
fn only_exact_copy_names_are_keys() {
    assert!(is_copy_key("app--wt-0123abcd"));
    for good in ["app--0123abcd", "my--app--0123abcd", "a b--ffffffff"] {
        assert!(is_copy_key(good), "{good}");
    }
    for bad in [
        "app",
        "app--0123abc",
        "app--0123abcde",
        "app--0123ABCD",
        "app--wt-0123abc",
        "app--wt-0123abcg",
        "--wt-0123abcd",
        "--0123abcd",
        "../x--0123abcd",
        "a/b--0123abcd",
        "..--0123abcd",
        "",
    ] {
        assert!(!is_copy_key(bad), "{bad}");
    }
}

#[test]
fn a_key_is_used_as_given_and_anything_else_is_refused() {
    let cwd = Path::new("/");
    let key = resolve_key(&DropTarget::Key("app--0123abcd".into()), cwd).unwrap();
    assert_eq!(key, "app--0123abcd");
    let error = resolve_key(&DropTarget::Key("app".into()), cwd).unwrap_err();
    assert!(format!("{error:#}").contains("copy key"), "{error:#}");
}

/// The name a deleted checkout gets is the one `workspace_identity` gave it while it existed,
/// including when it is reached through a symlinked parent directory.
#[cfg(unix)]
#[test]
fn a_deleted_checkout_gets_the_key_it_had_while_it_existed() {
    let temp = tempfile::tempdir().unwrap();
    let real = temp.path().join("real");
    let checkout = real.join("proj");
    std::fs::create_dir_all(checkout.join("src")).unwrap();
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();

    let alive_direct = crate::sync::workspace_identity(&checkout).name;
    let alive_linked = crate::sync::workspace_identity(&link.join("proj")).name;
    assert_eq!(alive_direct, alive_linked);
    assert!(is_copy_key(&alive_direct), "{alive_direct}");

    std::fs::remove_dir_all(&checkout).unwrap();
    for reached_as in [checkout.clone(), link.join("proj"), link.join("proj/")] {
        let key = resolve_key(&DropTarget::Path(reached_as.clone()), Path::new("/")).unwrap();
        assert_eq!(key, alive_direct, "{}", reached_as.display());
    }
    // A relative path and `..` components name the same copy.
    let relative = Path::new("link/other/../proj");
    let key = resolve_key(&DropTarget::Path(relative.into()), temp.path()).unwrap();
    assert_eq!(key, alive_direct);
}

#[cfg(unix)]
#[test]
fn a_deep_missing_path_hashes_its_canonical_ancestor_plus_the_rest() {
    let temp = tempfile::tempdir().unwrap();
    let real = temp.path().join("real");
    std::fs::create_dir_all(&real).unwrap();
    let link = temp.path().join("link");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let missing = link.join("a/b/proj");
    let expected = crate::sync::cache::plain_checkout_name(
        &std::fs::canonicalize(&real).unwrap().join("a/b/proj"),
    );
    assert_eq!(key_for_deleted_path(&missing), expected);
}

/// `link/../proj` steps up from the symlink's target, not from the directory holding the link.
#[cfg(unix)]
#[test]
fn dot_dot_after_a_symlink_steps_up_from_its_target() {
    let temp = tempfile::tempdir().unwrap();
    let elsewhere = temp.path().join("elsewhere");
    let target = elsewhere.join("deep");
    let checkout = elsewhere.join("proj");
    std::fs::create_dir_all(&target).unwrap();
    std::fs::create_dir_all(&checkout).unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::os::unix::fs::symlink(&target, home.join("link")).unwrap();

    let spelled = home.join("link/../proj");
    let alive = crate::sync::workspace_identity(&spelled).name;
    assert_eq!(alive, crate::sync::workspace_identity(&checkout).name);
    std::fs::remove_dir_all(&checkout).unwrap();
    assert!(!spelled.exists());
    let key = resolve_key(&DropTarget::Path(spelled), Path::new("/")).unwrap();
    assert_eq!(key, alive);
}

#[test]
fn an_existing_path_goes_through_the_workspace_identity() {
    let temp = tempfile::tempdir().unwrap();
    let key = resolve_key(&DropTarget::Path(temp.path().into()), Path::new("/")).unwrap();
    assert_eq!(key, crate::sync::workspace_identity(temp.path()).name);
}
