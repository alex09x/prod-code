/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::search::{
    SearchIndexes, run_search,
    tests::fixtures::{hit_files, scoped_request},
};
use std::fs;

#[test]
fn file_search_returns_one_location_per_file_and_preserves_declarations() {
    let store = tempfile::tempdir().unwrap();
    let root = store.path().join("repo");
    fs::create_dir_all(root.join("docs")).unwrap();
    fs::create_dir_all(root.join("docs2")).unwrap();
    fs::write(
        root.join("docs/guide.md"),
        "Gateway setup\nNo multicast listener\nAnother multicast listener\n",
    )
    .unwrap();
    fs::write(root.join("docs2/other.md"), "multicast listener").unwrap();
    let indexes = SearchIndexes::new();
    let mut request = scoped_request("repo", "multicast listener", Some("docs"));
    let old = run_search(&indexes, store.path(), &request);
    assert!(old.hits.is_empty() && old.file_search_notes.is_none());
    request.files = true;
    let res = run_search(&indexes, store.path(), &request);
    assert_eq!(res.error, None);
    assert_eq!(hit_files(&res), ["docs/guide.md"]);
    assert_eq!(res.hits[0].line, 2);
    assert!(res.hits[0].signature.contains("multicast listener"));
    assert!(res.file_search_notes.is_some());
    let mut root_req = request.clone();
    root_req.subpath = None;
    assert_eq!(run_search(&indexes, store.path(), &root_req).hits.len(), 2);
    root_req.limit = 1;
    assert_eq!(run_search(&indexes, store.path(), &root_req).hits.len(), 1);
    request.subpath = Some("../".into());
    assert!(run_search(&indexes, store.path(), &request).error.is_some());
}

#[test]
fn file_search_invalidates_non_source_files_and_forgets_roots() {
    let store = tempfile::tempdir().unwrap();
    let root = store.path().join("repo");
    fs::create_dir(&root).unwrap();
    let indexes = SearchIndexes::new();
    let mut req = scoped_request("repo", "firstmarker", None);
    req.files = true;
    let find = |q: &str| {
        let mut r = req.clone();
        r.query = q.into();
        let res = run_search(&indexes, store.path(), &r);
        assert_eq!(res.error, None);
        hit_files(&res)
    };
    let f = root.join("guide.md");
    fs::write(&f, "firstmarker").unwrap();
    assert_eq!(find("firstmarker"), ["guide.md"]);
    fs::write(&f, "latermarker").unwrap();
    indexes.invalidate(&root, ["guide.md"]);
    assert!(find("firstmarker").is_empty());
    assert_eq!(find("latermarker"), ["guide.md"]);
    fs::remove_file(f).unwrap();
    indexes.invalidate(&root, ["guide.md"]);
    assert!(find("latermarker").is_empty());
    fs::write(root.join("new.txt"), "latermarker").unwrap();
    indexes.forget(&root);
    assert_eq!(find("latermarker"), ["new.txt"]);
}

#[test]
fn file_search_refuses_excessive_context_before_indexing() {
    assert!(super::context(&"q".repeat(65537)).is_err());
    let q = serde_json::json!({"implementation_files":vec!["a.rs";33]});
    assert!(super::context(&q.to_string()).is_err());
    assert_eq!(
        super::context("simple question").unwrap()["intent"],
        "simple question"
    );
}

#[test]
fn file_search_handles_language_names_and_unparsed_text() {
    let mut parser = super::syntax::Analyzer::new();
    for (p, body) in [
        ("a.js", "export const searchTarget = () => 1;"),
        ("a.ts", "export function searchTarget(): number {return 1;}"),
        ("a.tsx", "export const searchTarget = () => <div/>;"),
        ("a.rs", "fn searchTarget() {}"),
        ("a.py", "def searchTarget(): pass"),
        ("a.swift", "func searchTarget() -> Int { 1 }"),
        ("a.go", "package p\nfunc searchTarget() {}"),
        ("A.java", "class A {void searchTarget(){}}"),
        ("a.c", "void searchTarget(void){}"),
        ("a.cpp", "int searchTarget(){return 1;}"),
    ] {
        let info = parser.analyze(p, body);
        assert!(
            info.names.iter().any(|s| s == "searchTarget"),
            "{p}: {:?}",
            info.names
        );
    }
    assert!(parser.analyze("a.unknown_file_extension", "test").fallback);
}

#[test]
fn file_search_excludes_binary_hidden_generated_and_linked_files() {
    let store = tempfile::tempdir().unwrap();
    let root = store.path().join("repo");
    fs::create_dir_all(root.join("target")).unwrap();
    fs::write(root.join("target/shadow.rs"), "needlehere").unwrap();
    fs::write(root.join(".hidden"), "needlehere").unwrap();
    fs::write(root.join("image"), b"needlehere\0").unwrap();
    fs::write(root.join("a.unusual"), "needlehere").unwrap();
    #[cfg(unix)]
    {
        fs::write(store.path().join("outside"), "needlehere").unwrap();
        std::os::unix::fs::symlink(store.path().join("outside"), root.join("link")).unwrap();
    }
    let mut r = scoped_request("repo", "needlehere", None);
    r.files = true;
    let x = run_search(&SearchIndexes::new(), store.path(), &r);
    assert_eq!(hit_files(&x), ["a.unusual"]);
    assert_eq!(x.indexed_files, 1);
}

#[test]
fn file_search_structured_query_keeps_anchor_and_removes_duplicate_paths() {
    let store = tempfile::tempdir().unwrap();
    let root = store.path().join("repo");
    fs::create_dir(&root).unwrap();
    fs::write(
        root.join("one.rs"),
        "fn update_pointer() {}\nfn update_another_pointer() {}",
    )
    .unwrap();
    fs::write(root.join("two.rs"), "fn save(){update_pointer();}").unwrap();
    let mut r = scoped_request(
        "repo",
        r#"{"intent":"update pointer","given_file":"one.rs"}"#,
        None,
    );
    r.files = true;
    let cache = SearchIndexes::new();
    let first = hit_files(&run_search(&cache, store.path(), &r));
    let second = hit_files(&run_search(&cache, store.path(), &r));
    assert_eq!(first, second);
    assert_eq!(first.len(), 2);
    assert!(first.contains(&"one.rs".to_string()) && first.contains(&"two.rs".to_string()));
}
