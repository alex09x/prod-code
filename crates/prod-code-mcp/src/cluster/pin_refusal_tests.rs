/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A plaintext refusal of a non-loopback address is final: the dial does not move on to another
//! address the policy allows, so the call is never re-routed to another node.

use std::net::SocketAddr;
use std::time::{Duration, Instant};

use crate::cluster::pin_connect::dial_within;
use crate::cluster::{Endpoint, NodePolicy, PinMode};
use prod_code_protocol::transport::PLAINTEXT_REFUSAL_PREFIX;

#[tokio::test]
async fn a_plaintext_refusal_is_not_rerouted_to_another_pinned_address() {
    // Pinned to a non-loopback address and a loopback one that accepts connections.
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let local = listener.local_addr().unwrap();
    let remote: SocketAddr = "192.0.2.1:9400".parse().unwrap();
    let policy = NodePolicy {
        mode: PinMode::Listed,
        endpoints: vec![
            Endpoint {
                name: "remote.example:9400".into(),
                addrs: vec![remote],
            },
            Endpoint {
                name: "local".into(),
                addrs: vec![local],
            },
        ],
        source: "test".into(),
    };

    let started = Instant::now();
    let err = dial_within(remote, &policy)
        .await
        .err()
        .expect("plaintext remote connection must be refused");
    assert!(started.elapsed() < Duration::from_secs(1));
    let said = format!("{err:#}");
    assert!(said.contains(PLAINTEXT_REFUSAL_PREFIX), "{said}");
    assert!(said.contains("192.0.2.1:9400"), "{said}");
    // The other pinned address was never dialled.
    assert!(
        tokio::time::timeout(Duration::from_millis(200), listener.accept())
            .await
            .is_err(),
        "the refused call was re-routed to another pinned address"
    );
}
