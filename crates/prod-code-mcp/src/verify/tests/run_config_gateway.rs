/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `run_verify` on a Rust project without a `prod-code.toml` sends Mitts to the gateway and
//! says so on the first line of its output.

use crate::cluster::pin_fake::{FakeGateway, Kind, checkout};
use crate::cluster::{NodePolicy, with_root_policy};
use crate::verify::{VerifyKind, run_verify};

async fn verify_check(root: &std::path::Path, gateway: &FakeGateway) -> String {
    let report = with_root_policy(
        root,
        NodePolicy::default(),
        run_verify(gateway.addr, root, None, VerifyKind::Check, None, 10),
    )
    .await
    .unwrap();
    report.render(40)
}

#[tokio::test]
async fn a_check_without_settings_runs_mitts_on_the_gateway() {
    let (_dir, root) = checkout(&[]);
    let gateway = FakeGateway::start(Kind::Current).await;
    let output = verify_check(&root, &gateway).await;
    assert!(output.starts_with("$ mitts check"), "{output}");
    let argvs = gateway.exec_argvs();
    assert_eq!(argvs.len(), 1, "{argvs:?}");
    assert_eq!(argvs[0][..2], ["mitts", "check"], "{argvs:?}");
}

#[tokio::test]
async fn the_toolchain_wraps_mitts_and_cargo_is_opt_in() {
    let (_dir, root) = checkout(&[("prod-code.toml", "[rust]\ntoolchain = \"1.97.1\"\n")]);
    let gateway = FakeGateway::start(Kind::Current).await;
    let output = verify_check(&root, &gateway).await;
    assert!(
        output.starts_with("$ env RUSTUP_TOOLCHAIN=1.97.1 mitts check"),
        "{output}"
    );
    assert_eq!(
        gateway.exec_argvs()[0][..4],
        ["env", "RUSTUP_TOOLCHAIN=1.97.1", "mitts", "check"]
    );

    let (_dir, root) = checkout(&[("prod-code.toml", "[rust]\nrunner = \"cargo\"\n")]);
    let gateway = FakeGateway::start(Kind::Current).await;
    let output = verify_check(&root, &gateway).await;
    assert!(output.starts_with("$ cargo check"), "{output}");
    assert_eq!(gateway.exec_argvs()[0][..2], ["cargo", "check"]);
}
