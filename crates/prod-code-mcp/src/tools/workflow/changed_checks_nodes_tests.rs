/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Where a check runs when the node of its checkout lacks the tool.

use super::*;

/// What became of the Python test on nodes of which the first is that of the checkout.
async fn python_test_on(nodes: &[&Node], policy: crate::cluster::NodePolicy) -> (Value, Value) {
    use crate::verify::changed::{ChangedFile, Limits, Request, Scope, plan, probe_within, run};
    let ws = checkout();
    let root = ws.root().canonicalize().unwrap();
    let request = Request {
        files: vec![ChangedFile {
            path: CHANGED[2].to_string(),
            gone: false,
        }],
        checks: vec![crate::verify::VerifyKind::Test],
        scope: Scope::Affected,
        dependents: false,
        filter: None,
        edited: Default::default(),
    };
    let mut plan = plan(&root, &request);
    let own = nodes[0].remote;
    let addresses: Vec<SocketAddr> = nodes.iter().map(|node| node.remote).collect();
    let empty = tempfile::tempdir().unwrap();
    let from = Some(empty.path().canonicalize().unwrap());
    let reach = crate::cluster::reach::Reach::under(policy, &addresses, "app".into(), from);
    probe_within(&reach, own, &root, &mut plan).await;
    let limits = Limits {
        filter: None,
        command: 60.into(),
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(20),
    };
    let outcomes = run(own, &root, &plan, &limits).await;
    // Neither a question about tools nor a check on another node takes the project there.
    let checkout = crate::cluster::routing::placement_workspace(&root);
    for project in [format!("{checkout}#python"), checkout] {
        assert_eq!(crate::cluster::remembered_node(&project), None, "{project}");
    }
    // Only the node of the checkout and the one that ran the check have a copy.
    for node in &nodes[1..] {
        assert_eq!(node.has_copy_of(&root), !node.ran().is_empty());
    }
    let check = serde_json::to_value(&plan.checks[0]).unwrap();
    (check["available"].clone(), outcomes[0].value.clone())
}

/// The node of the checkout has no pytest, and another one neither. The third runs the test.
#[tokio::test]
async fn a_check_goes_to_a_node_that_has_its_tool() {
    let own = Node::without("pytest", |_| (1, String::new())).await;
    let bare = Node::without("pytest", |_| (1, String::new())).await;
    let other = Node::start(|_| (0, "1 passed in 0.01s\n".into())).await;
    let (available, result) = python_test_on(&[&own, &bare, &other], Default::default()).await;
    assert_eq!(result["status"], "passed", "{result}");
    assert_eq!(result["node"], other.remote.to_string());
    assert_eq!(other.ran().len(), 1, "{:?}", other.ran());
    assert!(own.ran().is_empty() && bare.ran().is_empty());
    let lacks = format!("the Python module pytest is missing on {}", own.remote);
    let instead = available["instead_of"].as_str().unwrap();
    assert!(instead.starts_with(&lacks), "{available}");

    let (available, result) = python_test_on(&[&own, &bare], Default::default()).await;
    assert_eq!(result["status"], "tool_unavailable", "{result}");
    let no_other = format!("it is missing on {} linux aarch64 too", bare.remote);
    assert_eq!(available["no_other"], no_other);
}

#[tokio::test]
async fn a_check_of_a_pinned_checkout_never_moves() {
    use crate::cluster::{Endpoint, NodePolicy, PinMode};
    let own = Node::without("pytest", |_| (1, String::new())).await;
    let other = Node::start(|_| (0, "1 passed in 0.01s\n".into())).await;
    let policy = NodePolicy {
        mode: PinMode::Strict,
        endpoints: vec![Endpoint {
            name: "build-a".into(),
            addrs: vec![own.remote],
        }],
        source: "--pin-node".into(),
    };
    let (_, result) = python_test_on(&[&own, &other], policy).await;
    assert_eq!(result["status"], "tool_unavailable", "{result}");
    let why = result.to_string();
    assert!(why.contains("pinned to build-a (--pin-node)"), "{why}");
    assert!(other.ran().is_empty());
}
