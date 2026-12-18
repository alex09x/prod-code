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
