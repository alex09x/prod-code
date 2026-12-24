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
use serde_json::json;

fn entry(
    package: &str,
    target: &str,
    kind: &str,
    tests: bool,
    reason: &str,
    needs: &[&str],
) -> Value {
    json!({ "package": package, "target": target, "kind": kind, "tests": tests, "reason": reason, "needs": needs })
}

fn text(roots: Value) -> Option<(String, bool)> {
    let busy = uses_left_out("textDocument/references", &json!({ "roots": roots }))?;
    busy.not_indexed
        .map(|lacking| (lacking.targets, lacking.mendable))
}

fn root(entries: &[Value]) -> Value {
    json!([{ "root": "/ws", "indexed": true, "notIndexed": entries }])
}

/// The answer of ridx for a workspace where `base` has an unclosed brace: one cause, named once.
#[test]
fn targets_with_one_cause_are_named_together() {
    let entries = [
        entry("my-app", "it", "test", false, "dependency", &["base"]),
        entry("base", "base", "lib", true, "doesNotCompile", &[]),
        entry("base", "base", "lib", false, "doesNotCompile", &[]),
        entry("tool", "tool", "bin", false, "dependency", &["base"]),
        entry("util", "util", "lib", true, "dependency", &["base"]),
    ];
    let (named, mendable) = text(root(&entries)).unwrap();
    assert_eq!(
        named,
        "the test `it` of my-app, `base` of base, `tool` of tool, the unit tests of `util` of util (base does not compile)"
    );
    assert!(mendable);
}

#[test]
fn a_cause_that_no_edit_mends_is_told_as_such() {
    let entries = [
        entry(
            "desk",
            "desk",
            "bin",
            false,
            "platform",
            &["cocoa", "metal"],
        ),
        entry("app", "speed", "bench", false, "leftOut", &[]),
        entry(
            "app",
            "gen",
            "example",
            false,
            "a reason of a later version",
            &[],
        ),
    ];
    let (named, mendable) = text(root(&entries)).unwrap();
    assert_eq!(
        named,
        "`desk` of desk (cocoa, metal do not build on this node); the benchmark `speed` of app (a normal check never compiles it); the example `gen` of app (the last build did not reach it)"
    );
    assert!(!mendable);

    let ssl = entry("net", "net", "lib", false, "buildScript", &["openssl-sys"]);
    let (named, mendable) = text(root(&[ssl])).unwrap();
    assert_eq!(
        named,
        "`net` of net (the build script of openssl-sys fails)"
    );
    assert!(mendable);
}

#[test]
fn a_long_list_is_cut_and_counted() {
    let entries: Vec<Value> = (0..9)
        .map(|n| {
            entry(
                &format!("p{n}"),
                &format!("p{n}"),
                "lib",
                false,
                "dependency",
                &["base"],
            )
        })
        .collect();
    let (named, _) = text(root(&entries)).unwrap();
    assert!(named.starts_with("`p0` of p0, "), "{named}");
    assert!(
        named.ends_with("`p5` of p5 (base does not compile) and 3 more"),
        "{named}"
    );
}

/// Nothing missing, no index of this version yet, and a ridx that does not say.
#[test]
fn a_whole_index_and_one_that_does_not_say_get_no_note() {
    for list in [json!([]), Value::Null] {
        assert_eq!(text(json!([{ "root": "/ws", "notIndexed": list }])), None);
    }
    assert_eq!(text(json!([{ "root": "/ws", "indexed": true }])), None);
    assert_eq!(text(json!([])), None);

    let status = json!({ "roots": root(&[entry("b", "b", "lib", false, "dependency", &["a"])]) });
    assert!(uses_left_out("callHierarchy/incomingCalls", &status).is_some());
    assert!(uses_left_out("textDocument/definition", &status).is_none());
}
