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

use super::helpers::node_serving;
use crate::cluster::routing::route_in;
use crate::cluster::rust_unavailable::{explain, explain_text, is_rust_unavailable};

fn rust_checkout(root: &Path) {
    std::fs::write(root.join("Cargo.toml"), "[package]\nname = \"r\"\n").unwrap();
    std::fs::create_dir_all(root.join("src")).unwrap();
    std::fs::write(root.join("src/lib.rs"), "").unwrap();
}

/// A Rust path whose selected node does not list Rust goes to a node that does.
#[tokio::test]
async fn a_rust_path_moves_off_a_node_without_rust_to_one_that_lists_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    rust_checkout(&root);
    let without = node_serving(&["go"]).await;
    let with = node_serving(&["rust"]).await;
    let routed = route_in(&[without, with], "ws", without, &root, "src/lib.rs", None)
        .await
        .unwrap();
    assert_eq!(routed, with);
}

/// With no live node listing Rust the error names the capability and the way to a working node.
#[tokio::test]
async fn no_node_listing_rust_names_the_capability_and_the_remedy() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    rust_checkout(&root);
    let first = node_serving(&["go"]).await;
    let second = node_serving(&["go"]).await;
    let err = route_in(&[first, second], "ws", first, &root, "src/lib.rs", None)
        .await
        .expect_err("no node lists Rust");
    let text = format!("{err:#}");
    assert!(text.contains("Rust capability is unavailable"), "{text}");
    assert!(text.contains("`ridx`"), "{text}");
    assert!(
        text.contains("pin a node whose engines include Rust"),
        "{text}"
    );
    assert!(text.contains("--rust-server rust-analyzer"), "{text}");
    assert!(text.contains("is in a rust project"), "{text}");
}

/// A bare launch failure from a node that lists Rust gets the same explanation, once.
#[test]
fn a_bare_launch_failure_is_explained_once() {
    let bare = "the Rust Intelligence server did not start: No such file or directory (os error 2)";
    let text = format!("{:#}", explain(anyhow::anyhow!(bare)));
    assert!(text.contains("Rust capability is unavailable"), "{text}");
    assert!(text.ends_with(bare), "{text}");
    assert_eq!(explain_text(&text), text);
}

/// Other engines and unrelated failures keep their text.
#[test]
fn other_failures_are_left_as_they_were() {
    for message in [
        "no reachable gateway serves go (reachable without it: a); add a node with the go language server installed",
        "the HTML language server did not start: vscode-html-language-server: No such file or directory (os error 2)",
        "connection refused",
        "Rust Intelligence server did not start: TLS certificate rejected",
    ] {
        assert!(!is_rust_unavailable(message), "{message}");
        assert_eq!(explain_text(message), message);
        assert_eq!(format!("{:#}", explain(anyhow::anyhow!(message))), message);
    }
}

/// A Go path with no Go node keeps the plain engine error.
#[tokio::test]
async fn a_go_path_with_no_go_node_is_not_a_rust_error() {
    let temp = tempfile::tempdir().unwrap();
    let root = std::fs::canonicalize(temp.path()).unwrap();
    std::fs::write(root.join("go.mod"), "module m\n").unwrap();
    std::fs::write(root.join("main.go"), "package main\n").unwrap();
    let node = node_serving(&["rust"]).await;
    let other = node_serving(&["rust"]).await;
    let err = route_in(&[node, other], "ws", node, &root, "main.go", None)
        .await
        .expect_err("no node serves go");
    let text = format!("{err:#}");
    assert!(text.contains("serves go"), "{text}");
    assert!(!text.contains("Rust capability"), "{text}");
}
