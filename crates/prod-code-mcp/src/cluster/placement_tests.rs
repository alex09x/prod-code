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

#[test]
fn runtime_paths_2_placement_updates_preserve_other_workspaces() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("nested/placement.json");
    let a = "127.0.0.1:9001".parse().unwrap();
    let b = "127.0.0.1:9002".parse().unwrap();
    remember_placement_at(None, "a", a);
    forget_placement_at(None, "a");
    assert!(!path.exists());
    remember_placement_at(Some(&path), "a", a);
    remember_placement_at(Some(&path), "b", b);
    remember_placement_at(Some(&path), "a", b);
    assert_eq!(
        load_placement(&path).workspaces,
        BTreeMap::from([("a".into(), b), ("b".into(), b)])
    );
    let bytes = std::fs::read(&path).unwrap();
    forget_placement_at(Some(&path), "missing");
    assert_eq!(std::fs::read(&path).unwrap(), bytes);
    forget_placement_at(Some(&path), "a");
    assert_eq!(
        load_placement(&path).workspaces,
        BTreeMap::from([("b".into(), b)])
    );
    forget_placement_at(Some(&path), "b");
    assert_eq!(load_placement(&path).workspaces, BTreeMap::new());
    std::fs::write(&path, "bad JSON").unwrap();
    assert_eq!(load_placement(&path).workspaces, BTreeMap::new());
    // A non-directory parent and a directory destination exercise best-effort persistence.
    save_placement(&path.join("child"), &Placement::default());
    let directory = temp.path().join("directory");
    std::fs::create_dir(&directory).unwrap();
    save_placement(&directory, &Placement::default());
    assert!(directory.is_dir());
    assert_eq!(std::fs::read_dir(&directory).unwrap().count(), 0);
    assert_eq!(std::fs::read_dir(temp.path()).unwrap().count(), 2);
}

/// A question about a file looks under the name of its language first. If only the checkout was
/// remembered at the new node, the next question went back to the one that had sent it away.
#[test]
fn a_move_is_remembered_under_every_name_that_a_question_reads() {
    let checkout = prod_code_testkit::Workspace::new(&[(
        "Cargo.toml",
        "[package]\nname = \"shop\"\nversion = \"0.1.0\"\n",
    )]);
    let root = checkout.root();
    let name = super::super::routing::placement_workspace(&root);
    let of = |language: &str| format!("{name}#{language}");
    let temp = tempfile::tempdir().unwrap();
    let store = PlacementStore::at(temp.path().join("placement.json"));
    let [a, b] = ["127.0.0.1:9001", "127.0.0.1:9002"].map(|node| node.parse().unwrap());

    store.remember_move(&root, Some("rust"), a);
    assert_eq!(store.names(), std::slice::from_ref(&name));
    store.remember(&of("rust"), a);
    store.remember_move(&root, Some("rust"), b);
    assert_eq!(store.remembered(&name), Some(b));
    assert_eq!(store.remembered(&of("rust")), Some(b));

    // A project of another language in the checkout has a node of its own.
    store.remember_move(&root, Some("swift"), a);
    assert_eq!(store.remembered(&of("swift")), Some(a));
    assert_eq!(store.remembered(&name), Some(b));
    store.remember_move(&root, None, a);
    assert_eq!(store.remembered(&name), Some(a));
}

/// The lock that another process holds while it changes the file at `path`.
fn locked_by_another(path: &Path) -> std::fs::File {
    let lock = std::fs::File::create(path.with_extension("lock")).unwrap();
    lock.lock().unwrap();
    lock
}

/// Every prod-code process of the user writes the same file. Two that did at the same time kept
/// the change of one, and the checkout of the other lost its node.
#[test]
fn a_change_waits_for_the_change_of_another_process() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("placement.json");
    let store = PlacementStore::at(&path);
    let (a, b) = (
        "127.0.0.1:9001".parse().unwrap(),
        "127.0.0.1:9002".parse().unwrap(),
    );
    let lock = locked_by_another(&path);
    let ours = std::thread::spawn({
        let store = store.clone();
        move || store.remember("ours", a)
    });
    std::thread::sleep(Duration::from_millis(50));
    assert_eq!(
        store.remembered("ours"),
        None,
        "written under a foreign lock"
    );
    // Not through the store: this is the other process, which has the lock.
    std::fs::write(&path, r#"{ "workspaces": { "theirs": "127.0.0.1:9002" } }"#).unwrap();
    drop(lock);
    ours.join().unwrap();
    assert_eq!(store.remembered("theirs"), Some(b));
    assert_eq!(store.remembered("ours"), Some(a));
}

#[test]
fn a_stopped_process_does_not_hold_a_change_up() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("placement.json");
    let store = PlacementStore::at(&path);
    let node = "127.0.0.1:9001".parse().unwrap();
    let _lock = locked_by_another(&path);
    let started = Instant::now();
    store.remember("work", node);
    assert_eq!(store.remembered("work"), Some(node));
    let took = started.elapsed();
    assert!(took >= LOCK_WAIT && took < 60 * LOCK_WAIT, "{took:?}");
    // What is remembered already is not written, so there is nothing to wait for.
    let written = std::fs::metadata(&path).unwrap().modified().unwrap();
    store.remember("work", node);
    let unchanged = std::fs::metadata(&path).unwrap().modified().unwrap();
    assert_eq!(unchanged, written);
}

/// Two stores over two files never see each other's entries, and a store with no file remembers
/// nothing.
#[test]
fn stores_over_different_files_are_independent() {
    let temp = tempfile::tempdir().unwrap();
    let first = PlacementStore::at(temp.path().join("first.json"));
    let second = PlacementStore::at(temp.path().join("second.json"));
    let a: SocketAddr = "127.0.0.1:9001".parse().unwrap();
    let b: SocketAddr = "127.0.0.1:9002".parse().unwrap();
    first.remember("work", a);
    second.remember("work", b);
    assert_eq!(first.remembered("work"), Some(a));
    assert_eq!(second.remembered("work"), Some(b));
    first.forget("work");
    assert_eq!(first.remembered("work"), None);
    assert_eq!(second.remembered("work"), Some(b));

    let nowhere = PlacementStore::default();
    nowhere.remember("work", a);
    assert_eq!(nowhere.remembered("work"), None);
}
