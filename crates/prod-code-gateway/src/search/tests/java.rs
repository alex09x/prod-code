/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::super::index::SearchIndexes;
use super::super::parser::declarations_in;
use super::super::runner::run_search;
use super::fixtures::scoped_request;

const ROUTER: &str = "package example;

public class Router {
    /** Resolve the timeout for a connection. */
    public int connectionTimeout() {
        return 30;
    }
}
";

#[test]
fn java_router_is_indexed_and_found_without_embeddings() {
    let storage = tempfile::tempdir().unwrap();
    let root = storage.path().join("maven");
    let dir = root.join("src/main/java/example");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("Router.java"), ROUTER).unwrap();
    let indexes = SearchIndexes::new();
    let response = run_search(
        &indexes,
        storage.path(),
        &scoped_request("maven", "connection timeout", None),
    );
    assert_eq!(response.indexed_files, 1);
    let hit = &response.hits[0];
    assert_eq!(hit.name, "connectionTimeout");
    assert_eq!(hit.container.as_deref(), Some("Router"));
    assert_eq!(hit.doc, "Resolve the timeout for a connection.");
}

#[test]
fn java_declarations_carry_kind_and_clean_names() {
    let src = "public interface Shape {
    double area();
}
enum Color { RED }
public record Point(int x, int y) {}
public class Loader<T> {
    public Loader(String path) {
    }
    @Override
    public static <T> List<T> load() {
        List<T> out = build(x);
        return out;
    }
    @SuppressWarnings(\"unchecked\") protected final Map<String, List<Integer>> table() {
    }
}
";
    let d = declarations_in("src/main/java/Loader.java", src);
    let got: Vec<(&str, &str)> = d
        .iter()
        .map(|d| (d.kind.as_str(), d.name.as_str()))
        .collect();
    assert_eq!(
        got,
        vec![
            ("interface", "Shape"),
            ("method", "area"),
            ("enum", "Color"),
            ("record", "Point"),
            ("class", "Loader"),
            ("constructor", "Loader"),
            ("method", "load"),
            ("method", "table"),
        ]
    );
    assert!(d.iter().all(|d| !d.is_test));
    let load = d.iter().find(|d| d.name == "load").unwrap();
    assert_eq!(load.container.as_deref(), Some("Loader"));
}

#[test]
fn java_test_files_are_flagged() {
    let src = "class Thing {\n    void run() {}\n}\n";
    for path in [
        "src/test/java/a/Thing.java",
        "src/main/java/a/ThingTest.java",
    ] {
        let d = declarations_in(path, src);
        assert!(!d.is_empty() && d.iter().all(|d| d.is_test), "{path}");
    }
    assert!(
        declarations_in("src/main/java/a/Thing.java", src)
            .iter()
            .all(|d| !d.is_test)
    );
}

#[test]
fn python_function_hit_is_unchanged() {
    let storage = tempfile::tempdir().unwrap();
    let root = storage.path().join("py");
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("net.py"),
        "# Resolve the timeout for a connection.\ndef connection_timeout():\n    return 30\n",
    )
    .unwrap();
    let response = run_search(
        &SearchIndexes::new(),
        storage.path(),
        &scoped_request("py", "connection timeout", None),
    );
    let hit = &response.hits[0];
    assert_eq!(
        (hit.name.as_str(), hit.kind.as_str()),
        ("connection_timeout", "function")
    );
    assert_eq!(hit.doc, "Resolve the timeout for a connection.");
    assert_eq!(hit.file, "net.py");
}
