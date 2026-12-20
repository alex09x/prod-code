/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The coverage note: a search names the source languages it skipped and their file counts.

use super::super::index::SearchIndexes;
use super::super::runner::run_search;
use super::fixtures::scoped_request;
use prod_code_protocol::SkippedLanguage;

fn write(root: &std::path::Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

#[test]
fn a_workspace_with_only_unindexed_source_names_its_languages() {
    let storage = tempfile::tempdir().unwrap();
    let root = storage.path().join("kt");
    write(&root, "src/main/kotlin/App.kt", "fun main() {}\n");
    write(&root, "src/main/kotlin/Util.kt", "fun util() {}\n");
    write(&root, "build.gradle.kts", "plugins {}\n");
    write(&root, "src/Client.cs", "class Client {}\n");
    write(&root, "README.md", "# not source\n");

    let indexes = SearchIndexes::new();
    let response = run_search(
        &indexes,
        storage.path(),
        &scoped_request("kt", "http retry", None),
    );

    assert_eq!(response.indexed_files, 0);
    assert!(response.hits.is_empty());
    assert!(
        response.skipped_languages.contains(&SkippedLanguage {
            language: "kotlin".into(),
            files: 3,
        }),
        "{:?}",
        response.skipped_languages
    );
    assert!(
        response.skipped_languages.contains(&SkippedLanguage {
            language: "csharp".into(),
            files: 1,
        }),
        "{:?}",
        response.skipped_languages
    );
}

#[test]
fn a_workspace_of_indexed_files_skips_nothing() {
    let storage = tempfile::tempdir().unwrap();
    let root = storage.path().join("rs");
    write(
        &root,
        "src/lib.rs",
        "/// Parses a header.\npub fn parse() {}\n",
    );

    let indexes = SearchIndexes::new();
    let response = run_search(
        &indexes,
        storage.path(),
        &scoped_request("rs", "kubernetes ingress", None),
    );

    assert!(response.skipped_languages.is_empty());
    assert!(response.hits.is_empty());
}

#[test]
fn a_new_unindexed_file_is_counted_after_invalidation() {
    let storage = tempfile::tempdir().unwrap();
    let root = storage.path().join("late");
    write(
        &root,
        "src/lib.rs",
        "/// Parses a header.\npub fn parse() {}\n",
    );
    let indexes = SearchIndexes::new();
    let before = run_search(
        &indexes,
        storage.path(),
        &scoped_request("late", "parse", None),
    );
    assert!(before.skipped_languages.is_empty());

    write(&root, "src/Router.kt", "fun route() {}\n");
    indexes.invalidate(&root, ["src/Router.kt"]);
    let after = run_search(
        &indexes,
        storage.path(),
        &scoped_request("late", "parse", None),
    );
    assert_eq!(
        after.skipped_languages,
        vec![SkippedLanguage {
            language: "kotlin".into(),
            files: 1,
        }]
    );
}
