/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Issue #2266: a loopback pin wins over a non-loopback configured gateway. The command runs on
//! the pinned node, as it does from the CLI, and the configured gateway is never dialled.

use std::net::SocketAddr;

use crate::cluster::pin_fake::{FakeGateway, Kind, checkout, strict};
use crate::cluster::pin_scope::with_root_policy;
use crate::cluster::{Endpoint, NodePolicy, PinMode};

/// #2266: a pinned endpoint that resolves to two addresses, the first of which refuses, still
/// runs the command on the pinned node: the other allowed address is tried before anything is
/// sent, and the run is recorded against the address that answered.
#[tokio::test]
async fn issue_2266_a_refused_pinned_address_falls_back_to_the_other_pinned_address() {
    let (_dir, root) = checkout(&[]);
    let pinned = FakeGateway::start(Kind::Current).await;
    // A port nothing listens on: the first pinned address refuses the connection.
    let refused = {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.local_addr().unwrap()
    };
    let policy = NodePolicy {
        mode: PinMode::Strict,
        endpoints: vec![Endpoint {
            name: "pinned-node.example:9400".into(),
            addrs: vec![refused, pinned.addr],
        }],
        source: "PROD_CODE_PIN_NODE".into(),
    };
    let configured: SocketAddr = "192.0.2.10:9400".parse().unwrap();
    let outcome = with_root_policy(
        &root,
        policy,
        crate::exec::run_remote(
            configured,
            &root,
            None,
            vec!["true".to_string()],
            vec![],
            0,
            false,
            |_, _| {},
        ),
    )
    .await
    .unwrap_or_else(|error| {
        panic!(
            "run failed; refused pinned address {refused}, other pinned address {}: {error:?}",
            pinned.addr
        )
    });
    assert_eq!(outcome.exit.exit_code, Some(0));
    assert_eq!(outcome.executor.node, pinned.addr.to_string());
    assert_eq!(pinned.exec_argvs(), vec![vec!["true".to_string()]]);
}

#[tokio::test]
async fn issue_2266_a_loopback_pin_runs_the_command_on_the_pinned_node() {
    let (_dir, root) = checkout(&[]);
    let pinned = FakeGateway::start(Kind::Current).await;
    // TEST-NET-1 address: the configured gateway. Under the pin it is replaced before dialling.
    let configured: SocketAddr = "192.0.2.10:9400".parse().unwrap();
    let outcome = with_root_policy(
        &root,
        strict(pinned.addr, "PROD_CODE_PIN_NODE"),
        crate::exec::run_remote(
            configured,
            &root,
            None,
            vec!["true".to_string()],
            vec![],
            0,
            false,
            |_, _| {},
        ),
    )
    .await
    .unwrap();
    assert_eq!(outcome.exit.exit_code, Some(0));
    assert_eq!(pinned.exec_argvs(), vec![vec!["true".to_string()]]);
}
