/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::net::SocketAddr;

use prod_code_protocol::HostResources;

use super::helpers::{node_on, node_with};
use crate::cluster::pick::pick_node_with;
use crate::cluster::placement::{Placement, PlacementStore, load_placement, save_placement};

#[tokio::test]
async fn the_public_pick_refuses_an_empty_node_list_before_reading_any_placement() {
    assert_eq!(
        crate::cluster::pick::pick_node(&[], "sample", None, None)
            .await
            .unwrap_err()
            .to_string(),
        "no gateway addresses given"
    );
}

/// With an operating system required and no node answering at all, the error says that none
/// of them answered rather than listing reachable nodes that lack it.
#[tokio::test]
async fn an_os_requirement_with_no_node_answering_names_every_node() {
    // Ports nothing listens on: both connections are refused.
    let nodes: [SocketAddr; 2] = [
        "127.0.0.1:1".parse().unwrap(),
        "127.0.0.1:2".parse().unwrap(),
    ];
    assert_eq!(
        pick_node_with(&nodes, "unanswered", None, Some("macos"), None)
            .await
            .unwrap_err()
            .to_string(),
        "no reachable gateway runs macOS (none of 127.0.0.1:1, 127.0.0.1:2 answered)"
    );
}

#[tokio::test]
async fn coverage_w3_pick_lists_reachable_nodes_without_the_required_os() {
    let first = node_on(&["rust"], Some("linux x86_64")).await;
    let second = node_on(&["rust"], Some("linux x86_64")).await;
    let nodes = [first, second];
    let listed = super::super::selection::rendezvous_order(&nodes, "coverage-w3-os")
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    assert_eq!(
        pick_node_with(&nodes, "coverage-w3-os", Some("rust"), Some("macos"), None)
            .await
            .unwrap_err()
            .to_string(),
        format!("no reachable gateway runs macOS (reachable without it: {listed})")
    );
}

#[tokio::test]
async fn coverage_w2_pick_refuses_missing_engines_and_replaces_absent_placement() {
    assert_eq!(
        pick_node_with(&[], "sample", None, None, None)
            .await
            .unwrap_err()
            .to_string(),
        "no gateway addresses given"
    );
    let unsupported = node_on(&["go"], Some("linux x86_64")).await;
    assert_eq!(
        pick_node_with(&[unsupported], "sample", Some("rust"), None, None)
            .await
            .unwrap_err()
            .to_string(),
        format!(
            "no reachable gateway serves rust (reachable without it: {unsupported}); add a node with the rust language server installed"
        )
    );
    let selected = node_on(&["rust"], Some("linux x86_64")).await;
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("placement.json");
    let mut placement = Placement::default();
    placement.workspaces.insert("sample".into(), unsupported);
    save_placement(&path, &placement);
    assert_eq!(
        pick_node_with(
            &[selected, unsupported],
            "sample",
            Some("rust"),
            None,
            Some(&path)
        )
        .await
        .unwrap(),
        selected
    );
    assert_eq!(
        load_placement(&path).workspaces,
        std::collections::BTreeMap::from([("sample".into(), selected)])
    );
}

/// The nodes are asked for up to seconds, and another process can remember its own meanwhile.
#[tokio::test]
async fn a_choice_keeps_what_another_process_remembered_meanwhile() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("placement.json");
    let store = PlacementStore::at(&path);
    let node = node_on(&["rust"], Some("linux x86_64")).await;
    // Who asks here comes to the node, after the other process has written.
    let door = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let nodes = [door.local_addr().unwrap(), node];
    let theirs = store.clone();
    tokio::spawn(async move {
        while let Ok((mut from, _)) = door.accept().await {
            theirs.remember("theirs", node);
            let mut to = tokio::net::TcpStream::connect(node).await.unwrap();
            tokio::spawn(async move { tokio::io::copy_bidirectional(&mut from, &mut to).await });
        }
    });
    let chosen = pick_node_with(&nodes, "ours", Some("rust"), None, Some(&path)).await;
    assert_eq!(store.remembered("ours"), Some(chosen.unwrap()));
    assert_eq!(store.remembered("theirs"), Some(node));
}

/// Without a cluster answer, a node short of memory or disk is passed over for a busier one
/// that has room, and taken only when every node is short (#396).
#[tokio::test]
async fn a_node_short_of_disk_is_passed_over_without_a_cluster_view() {
    let temp = tempfile::tempdir().unwrap();
    let placement = temp.path().join("placement.json");
    let full_disk = HostResources {
        storage_free_millis: Some(20),
        ..HostResources::default()
    };
    let roomy = HostResources {
        storage_free_millis: Some(600),
        ..HostResources::default()
    };
    let quiet_but_full = node_with(&["rust"], Some("linux x86_64"), 40, full_disk.clone()).await;
    let busier = node_with(&["rust"], Some("linux x86_64"), 2000, roomy).await;
    let chosen = pick_node_with(
        &[quiet_but_full, busier],
        "subject",
        Some("rust"),
        None,
        Some(&placement),
    )
    .await
    .unwrap();
    assert_eq!(chosen, busier);

    let also_full = node_with(&["rust"], Some("linux x86_64"), 2000, full_disk).await;
    let chosen = pick_node_with(
        &[quiet_but_full, also_full],
        "other",
        Some("rust"),
        None,
        None,
    )
    .await
    .unwrap();
    assert_eq!(chosen, quiet_but_full, "every node is short: the quietest");
}

/// A checkout that needs macOS leaves a remembered Linux node for the macOS one, and a node
/// too old to report its platform does not count as macOS. Without a macOS node the error
/// says so, with one node or several; a checkout that needs no OS still takes Linux (#248).
#[tokio::test]
async fn a_checkout_that_needs_macos_is_placed_on_a_macos_node() {
    let temp = tempfile::tempdir().unwrap();
    let placement = temp.path().join("placement.json");
    let linux = node_on(&["go"], Some("linux x86_64")).await;
    let old = node_on(&["go"], None).await;
    let mac = node_on(&["go", "swift (sourcekit-lsp)"], Some("macos aarch64")).await;
    let mut remembered = Placement::default();
    remembered.workspaces.insert("cgo".to_string(), linux);
    save_placement(&placement, &remembered);

    let nodes = [linux, old, mac];
    let picked = pick_node_with(&nodes, "cgo", Some("go"), Some("macos"), Some(&placement))
        .await
        .unwrap();
    assert_eq!(picked, mac);
    assert_eq!(load_placement(&placement).workspaces.get("cgo"), Some(&mac));
    let anywhere = pick_node_with(&[linux, old], "plain", Some("go"), None, None)
        .await
        .unwrap();
    assert!(anywhere == linux || anywhere == old, "{anywhere}");

    let err = pick_node_with(&[linux, old], "cgo", Some("go"), Some("macos"), None)
        .await
        .expect_err("no node runs macOS");
    let text = format!("{err:#}");
    assert!(text.contains("no reachable gateway runs macOS"), "{text}");
    assert!(text.contains(&linux.to_string()), "{text}");
    assert!(text.contains(&old.to_string()), "{text}");
    let err = pick_node_with(&[linux], "cgo", Some("go"), Some("macos"), None)
        .await
        .expect_err("the one node runs Linux");
    assert!(
        format!("{err:#}").contains("no reachable gateway runs macOS"),
        "{err:#}"
    );
    assert_eq!(
        pick_node_with(&[mac], "cgo", Some("go"), Some("macos"), None)
            .await
            .unwrap(),
        mac
    );
}

/// Without a cluster answer, work that does not need macOS still keeps off a macOS node
/// while another node serves it, whatever the rendezvous order says, and takes the Mac only
/// when nothing else can (#308).
#[tokio::test]
async fn plain_work_keeps_off_a_macos_node_while_another_node_serves_it() {
    let linux = node_on(&["go"], Some("linux x86_64")).await;
    let mac = node_on(&["go", "swift (sourcekit-lsp)"], Some("macos aarch64")).await;
    for i in 0..20 {
        let name = format!("plain-{i}");
        let picked = pick_node_with(&[mac, linux], &name, Some("go"), None, None)
            .await
            .unwrap();
        assert_eq!(picked, linux, "{name} went to the Mac");
    }
    assert_eq!(
        pick_node_with(&[mac, linux], "app", Some("swift"), None, None)
            .await
            .unwrap(),
        mac,
        "only the Mac serves Swift"
    );
    assert_eq!(
        pick_node_with(&[mac], "plain", Some("go"), None, None)
            .await
            .unwrap(),
        mac,
        "alone, the Mac takes plain Go"
    );
}

/// A remembered node that is down for a moment, as a gateway is while it restarts, keeps the
/// workspace; one that stays down loses it to a live node (#238).
#[tokio::test]
async fn a_remembered_node_that_restarts_keeps_the_workspace() {
    let temp = tempfile::tempdir().unwrap();
    let placement = temp.path().join("placement.json");
    let other = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let other_addr = other.local_addr().unwrap();
    let closed = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let home = closed.local_addr().unwrap();
    drop(closed);
    let mut remembered = Placement::default();
    remembered.workspaces.insert("ws".to_string(), home);
    save_placement(&placement, &remembered);
    let revived = tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(900)).await;
        let listener = tokio::net::TcpListener::bind(home).await.unwrap();
        tokio::time::sleep(std::time::Duration::from_secs(10)).await;
        drop(listener);
    });
    let picked = pick_node_with(&[other_addr, home], "ws", None, None, Some(&placement))
        .await
        .unwrap();
    assert_eq!(picked, home, "the restarted node keeps the workspace");
    revived.abort();

    // Down for good: after the retries the workspace moves to the live node.
    let gone = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let gone_addr = gone.local_addr().unwrap();
    drop(gone);
    let mut remembered = Placement::default();
    remembered.workspaces.insert("ws2".to_string(), gone_addr);
    save_placement(&placement, &remembered);
    let picked = pick_node_with(
        &[other_addr, gone_addr],
        "ws2",
        None,
        None,
        Some(&placement),
    )
    .await
    .unwrap();
    assert_eq!(picked, other_addr);
    drop(other);
}

#[tokio::test]
async fn picks_alive_node_and_remembers_it() {
    let temp = tempfile::tempdir().unwrap();
    let placement = temp.path().join("placement.json");
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let alive = listener.local_addr().unwrap();
    let dead: SocketAddr = "127.0.0.1:1".parse().unwrap();
    let nodes = vec![dead, alive];
    let picked = pick_node_with(&nodes, "ws", None, None, Some(&placement))
        .await
        .unwrap();
    assert_eq!(picked, alive);
    let saved = load_placement(&placement);
    assert_eq!(saved.workspaces.get("ws"), Some(&alive));
    // A single node is used without probing.
    assert_eq!(
        pick_node_with(&[dead], "ws", None, None, None)
            .await
            .unwrap(),
        dead
    );
    assert!(pick_node_with(&[dead], "", None, None, None).await.is_ok());
    assert!(pick_node_with(&[], "ws", None, None, None).await.is_err());
}

/// When no node answers, the error says why the first did not (#340).
#[tokio::test]
async fn no_node_reachable_names_why_the_first_did_not_answer() {
    let dead: SocketAddr = "127.0.0.1:1".parse().unwrap();
    let also_dead: SocketAddr = "127.0.0.1:2".parse().unwrap();
    let err = pick_node_with(&[dead, also_dead], "ws", Some("rust"), None, None)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.starts_with("no gateway reachable among"), "{err}");
    assert!(
        err.contains("127.0.0.1:") && err.to_lowercase().contains("refused"),
        "the operating system's reason is named: {err}"
    );
    assert!(err.contains("ssh -NL 9400:localhost:9400"), "{err}");
}

#[tokio::test]
async fn a_cached_worker_is_eligible_only_while_registered() {
    let temp = tempfile::tempdir().unwrap();
    let placement = temp.path().join("placement.json");
    // Use a real listener on an ephemeral port so machine services cannot affect placement.
    const ENGINE: &str = "fixture-swift";
    let mac = node_on(&[ENGINE], Some("macos aarch64")).await;
    let mut remembered = Placement::default();
    remembered.workspaces.insert("ws#swift".to_string(), mac);
    save_placement(&placement, &remembered);

    let other = node_on(&["go"], Some("linux x86_64")).await;
    let denied = pick_node_with(&[other], "ws#swift", Some(ENGINE), None, Some(&placement))
        .await
        .unwrap_err();
    assert!(denied.to_string().contains(ENGINE), "{denied}");
    let picked = pick_node_with(
        &[other, mac],
        "ws#swift",
        Some(ENGINE),
        None,
        Some(&placement),
    )
    .await
    .unwrap();
    assert_eq!(picked, mac);
}
