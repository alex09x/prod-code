/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::helpers::{node_on, node_with};
use crate::cluster::reach::Reach;
use crate::cluster::{Endpoint, NodePolicy, PinMode};
use prod_code_protocol::HostResources;
use std::net::SocketAddr;

fn policy(mode: PinMode, nodes: &[SocketAddr]) -> NodePolicy {
    let endpoint = |addr: &SocketAddr| Endpoint {
        name: addr.to_string(),
        addrs: vec![*addr],
    };
    NodePolicy {
        mode,
        endpoints: nodes.iter().map(endpoint).collect(),
        source: "--pin-node".into(),
    }
}

#[tokio::test]
async fn work_goes_to_a_fit_node_with_room_and_to_a_mac_after_the_others() {
    let full = HostResources {
        storage_free_millis: Some(70),
        ..HostResources::default()
    };
    let linux = Some("linux x86_64");
    let own = node_on(&["python"], linux).await;
    let full = node_with(&["python"], linux, 100, full).await;
    let mac = node_on(&["python"], Some("macos aarch64")).await;
    let good = node_on(&["go", "python (basedpyright)"], linux).await;
    let other_language = node_on(&["go"], linux).await;
    let gone = SocketAddr::from(([127, 0, 0, 1], 1));
    let nodes = [full, own, mac, other_language, gone, good];

    // Every name has an order of its own among equal nodes.
    for name in ["app", "shop", "zoo", "notes", "maps", "mail"] {
        let reach = Reach::under(NodePolicy::default(), &nodes, name.into(), None);
        assert_eq!(reach.others(own, "python", None).await, [good, mac, full]);
        assert_eq!(reach.others(own, "python", Some("macos")).await, [mac]);
        assert_eq!(reach.pin, None);
    }

    // Only the listed nodes, although the cluster has more.
    let listed = policy(PinMode::Listed, &[own, mac]);
    let reach = Reach::under(listed, &nodes, "app".into(), None);
    assert_eq!(reach.others(own, "python", None).await, [mac]);
}

#[tokio::test]
async fn a_pinned_checkout_has_no_other_node() {
    let own = node_on(&["python"], Some("linux x86_64")).await;
    let other = node_on(&["python"], Some("linux x86_64")).await;
    let pinned = policy(PinMode::Strict, &[own]);
    let reach = Reach::under(pinned, &[own, other], "app".into(), None);
    assert_eq!(reach.others(own, "python", None).await, []);
    assert_eq!(reach.pin, Some(format!("pinned to {own} (--pin-node)")));
}
