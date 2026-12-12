/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A RemoteExec request for `mitts` on a node without it is answered with the hint to install
//! Mitts or opt into Cargo; a Mitts that is there and exits 127 keeps its own result.

use super::{request, run};
use crate::runner::missing_mitts::MISSING_MITTS;
use std::os::unix::fs::PermissionsExt;

fn with_path(dir: &std::path::Path) -> prod_code_protocol::RemoteExecRequest {
    let mut req = request("mitts", &["check", "--workspace"]);
    req.env = vec![("PATH".to_string(), dir.to_string_lossy().into_owned())];
    req
}

#[tokio::test]
async fn a_request_for_a_missing_mitts_fails_with_the_hint() {
    let empty = tempfile::tempdir().unwrap();
    let run = run(with_path(empty.path()), &[], true).await;
    let result = run.result();
    let error = result.error.as_deref().unwrap_or_default();
    assert_eq!(error, MISSING_MITTS);
    assert!(error.contains("Mitts must be installed on the build node"));
    assert!(error.contains("`[rust] runner = \"cargo\"`"));
    assert_eq!(result.exit_code, None);
}

#[tokio::test]
async fn a_mitts_on_the_path_that_exits_127_keeps_its_exit_code() {
    let bin = tempfile::tempdir().unwrap();
    let mitts = bin.path().join("mitts");
    std::fs::write(
        &mitts,
        "#!/bin/sh\necho 'mitts: config not found' >&2\nexit 127\n",
    )
    .unwrap();
    std::fs::set_permissions(&mitts, std::fs::Permissions::from_mode(0o755)).unwrap();
    let run = run(with_path(bin.path()), &[], true).await;
    let result = run.result();
    assert_eq!(result.exit_code, Some(127));
    assert_eq!(result.error, None);
    assert!(run.output(true).contains("mitts: config not found"));
}
