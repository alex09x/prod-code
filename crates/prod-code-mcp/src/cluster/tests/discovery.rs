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

use super::helpers::{node_on, node_with, seed_node_with_peers};
use crate::cluster::discover::discover_nodes_with_paths;
use crate::cluster::pick::pick_node_with;
use crate::cluster::placement::{Placement, load_placement, save_placement};
use crate::cluster::rebalance::evaluate_cluster_rebalance_with;
use crate::cluster::selection::{choose_best_node, is_alive};

#[tokio::test]
async fn discover_nodes_preserves_remembered_placement_when_seed_view_omits_it() {
    let temp = tempfile::tempdir().unwrap();
    let placement = temp.path().join("placement.json");
    let cache = temp.path().join("cluster.json");

    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let seed_addr = listener.local_addr().unwrap();
    drop(listener);
    let seed = seed_node_with_peers(vec![seed_addr]).await;

    let mac = node_on(&["swift (sourcekit-lsp)"], Some("macos aarch64")).await;
    let mut rem = Placement::default();
    rem.workspaces.insert("ws#swift".to_string(), mac);
    save_placement(&placement, &rem);

    let discovered = discover_nodes_with_paths(&[seed], Some(&placement), Some(&cache)).await;

    assert!(
        discovered.contains(&mac),
        "discovered nodes must include remembered placement {mac}: {discovered:?}"
    );
    assert!(
        discovered.contains(&seed),
        "discovered nodes must include seed {seed}: {discovered:?}"
    );

    let picked = pick_node_with(
        &discovered,
        "ws#swift",
        Some("swift"),
        None,
        Some(&placement),
    )
    .await
    .unwrap();
    assert_eq!(
        picked, mac,
        "pick_node_with must choose remembered mac node"
    );
}

/// What the machine remembers of a forgotten address goes with it (#1973): the node cache that
/// `PROD_CODE_REMOTE=auto` reads its seeds from, and the nodes checkouts were last placed on.
/// Otherwise the next `prod-code cluster` reads it back and lists it as down.
#[test]
fn forgetting_an_address_removes_it_from_the_cache_and_the_placements() {
    let temp = tempfile::tempdir().unwrap();
    let placement = temp.path().join("placement.json");
    let cache = temp.path().join("cluster.json");
    let gone: SocketAddr = "192.0.2.40:9400".parse().unwrap();
    let kept: SocketAddr = "192.0.2.41:9400".parse().unwrap();
    std::fs::write(&cache, format!(r#"{{"nodes":["{gone}","{kept}"]}}"#)).unwrap();
    let mut rem = Placement::default();
    rem.workspaces.insert("a".to_string(), gone);
    rem.workspaces.insert("b".to_string(), kept);
    save_placement(&placement, &rem);

    crate::cluster::discover::forget_local_at(&gone.to_string(), Some(&placement), Some(&cache));

    let cached = std::fs::read_to_string(&cache).unwrap();
    assert!(
        !cached.contains("192.0.2.40") && cached.contains("192.0.2.41"),
        "{cached}"
    );
    let left = load_placement(&placement);
    assert_eq!(left.workspaces.len(), 1);
    assert_eq!(left.workspaces.get("b"), Some(&kept));
    // Files that are not there are not an error.
    crate::cluster::discover::forget_local_at("192.0.2.1:9400", None, None);
}

#[tokio::test]
async fn explicit_remote_does_not_fall_back_to_remembered_placement() {
    let temp = tempfile::tempdir().unwrap();
    let placement = temp.path().join("placement.json");

    let remembered = node_on(&["rust"], Some("linux x86_64")).await;
    let mut rem = Placement::default();
    rem.workspaces.insert("subject".to_string(), remembered);
    save_placement(&placement, &rem);

    let explicit_remote: SocketAddr = "192.0.2.168:9400".parse().unwrap();
    let picked = pick_node_with(
        &[explicit_remote],
        "subject",
        Some("rust"),
        None,
        Some(&placement),
    )
    .await
    .unwrap();

    assert_eq!(picked, explicit_remote);
}

#[tokio::test]
async fn default_loopback_remote_falls_back_to_remembered_placement_when_dead() {
    let temp = tempfile::tempdir().unwrap();
    let placement = temp.path().join("placement.json");

    let remembered = node_on(&["rust"], Some("linux x86_64")).await;
    let mut rem = Placement::default();
    rem.workspaces.insert("subject".to_string(), remembered);
    save_placement(&placement, &rem);

    let default_loopback: SocketAddr = "127.0.0.1:9400".parse().unwrap();
    if !is_alive(default_loopback).await {
        let picked = pick_node_with(
            &[default_loopback],
            "subject",
            Some("rust"),
            None,
            Some(&placement),
        )
        .await
        .unwrap();
        assert_eq!(picked, remembered);
    }
}

#[test]
fn choose_best_node_picks_lowest_congestion_score() {
    let node1: SocketAddr = "192.0.2.1:9400".parse().unwrap();
    let node2: SocketAddr = "192.0.2.2:9400".parse().unwrap();
    let node3: SocketAddr = "192.0.2.3:9400".parse().unwrap();

    let candidates = vec![(node1, 1.45), (node2, 0.05), (node3, 0.82)];

    assert_eq!(choose_best_node(&candidates), Some(node2));
}

#[tokio::test]
async fn pick_node_with_rebalances_when_remembered_node_is_congested() {
    let temp = tempfile::tempdir().unwrap();
    let placement = temp.path().join("placement.json");

    let roomy_disk = HostResources {
        storage_free_millis: Some(600),
        ..HostResources::default()
    };

    // Congested node: 4.8 load / 4 cpus = 1.2 load/cpu, score ~1.2
    let congested = node_with(&["rust"], Some("linux x86_64"), 4800, roomy_disk.clone()).await;
    // Roomy node: 0.08 load / 4 cpus = 0.02 load/cpu, score ~0.02
    let roomy = node_with(&["rust"], Some("linux x86_64"), 80, roomy_disk).await;

    let mut rem = Placement::default();
    rem.workspaces.insert("subject".to_string(), congested);
    save_placement(&placement, &rem);

    // Before picking, placement points to `congested`
    assert_eq!(
        load_placement(&placement).workspaces.get("subject"),
        Some(&congested)
    );

    // When picking, it detects that `congested` has score >= 0.80 and `roomy` is >2x better,
    // so it rebalances to `roomy` and updates placement.json!
    let chosen = pick_node_with(
        &[congested, roomy],
        "subject",
        Some("rust"),
        None,
        Some(&placement),
    )
    .await
    .unwrap();

    assert_eq!(chosen, roomy);
    assert_eq!(
        load_placement(&placement).workspaces.get("subject"),
        Some(&roomy)
    );
}

/// Owns a bound, non-listening TCP socket; closes it on drop.
struct BoundSocket(libc::c_int);

impl Drop for BoundSocket {
    fn drop(&mut self) {
        unsafe { libc::close(self.0) };
    }
}

/// An address on loopback that is exclusively held and guaranteed to refuse connections.
fn refusing_addr() -> (SocketAddr, BoundSocket) {
    unsafe {
        let fd = libc::socket(libc::AF_INET, libc::SOCK_STREAM, 0);
        assert!(fd >= 0, "socket() failed");
        let guard = BoundSocket(fd);
        let mut sa: libc::sockaddr_in = std::mem::zeroed();
        sa.sin_family = libc::AF_INET as libc::sa_family_t;
        sa.sin_addr.s_addr = u32::from_ne_bytes([127, 0, 0, 1]);
        sa.sin_port = 0;
        let len = std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t;
        let rc = libc::bind(fd, &sa as *const _ as *const libc::sockaddr, len);
        assert_eq!(rc, 0, "bind() failed");
        let mut out: libc::sockaddr_in = std::mem::zeroed();
        let mut out_len = len;
        let rc = libc::getsockname(fd, &mut out as *mut _ as *mut libc::sockaddr, &mut out_len);
        assert_eq!(rc, 0, "getsockname() failed");
        let port = u16::from_be(out.sin_port);
        (SocketAddr::from(([127, 0, 0, 1], port)), guard)
    }
}

#[tokio::test]
async fn unreachable_node_failover_avoids_macos_when_linux_peer_available() {
    let temp = tempfile::tempdir().unwrap();
    let placement = temp.path().join("placement.json");

    // Dead node: a port held by a bound but never listening socket, so the kernel
    // refuses connections to it and nothing else can be assigned that port while
    // the guard lives (it is kept until the end of the test).
    let (dead, _dead_guard) = refusing_addr();

    // macOS node: very quiet (load 0)
    let mac_node = node_with(
        &["rust", "swift"],
        Some("macos aarch64"),
        0,
        HostResources::default(),
    )
    .await;

    // Linux node: moderate load
    let linux_node = node_with(
        &["rust"],
        Some("linux x86_64"),
        100,
        HostResources::default(),
    )
    .await;

    let mut rem = Placement::default();
    rem.workspaces.insert("generic-work".to_string(), dead);
    save_placement(&placement, &rem);

    // When dead node is evaluated for generic work (os = None), it must pick the Linux node,
    // despite the macOS node having lower load.
    let rebalance = evaluate_cluster_rebalance_with(
        &[dead, mac_node, linux_node],
        dead,
        "generic-work",
        Some("rust"),
        None,
    )
    .await;

    assert_eq!(rebalance.map(|(addr, _)| addr), Some(linux_node));
}
