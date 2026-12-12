/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A hypothesis whose command is `mitts` on a node without it reports the hint to install Mitts
//! or opt into Cargo; a Mitts that is there and exits 127 keeps its exit code and no error.

use std::os::unix::fs::PermissionsExt;
use std::path::Path;

use super::super::in_place::run_in_place;
use super::super::overlay::run_overlay;
use super::super::root::overlay_unavailable;
use super::fixtures::{delta, job, output};
use crate::runner::missing_mitts::MISSING_MITTS;

/// A directory with `sh` (the in-place wrapper) and, when asked, an executable `mitts` that
/// prints `mitts: config not found` and exits 127.
fn bin(with_mitts: bool) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    std::os::unix::fs::symlink("/bin/sh", dir.path().join("sh")).unwrap();
    if with_mitts {
        let mitts = dir.path().join("mitts");
        std::fs::write(
            &mitts,
            "#!/bin/sh\necho 'mitts: config not found'\nexit 127\n",
        )
        .unwrap();
        std::fs::set_permissions(&mitts, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
    dir
}

async fn run_mitts(bin: &Path) -> prod_code_protocol::ShadowHypothesisResult {
    let ws = tempfile::tempdir().unwrap();
    let shadow = tempfile::tempdir().unwrap();
    let mut job = job(
        ws.path(),
        shadow.path(),
        "mitts",
        Vec::new(),
        &["mitts", "check", "--workspace"],
    );
    job.env = vec![("PATH".to_string(), bin.to_string_lossy().into_owned())];
    let (_tx, rx) = tokio::sync::watch::channel(false);
    run_in_place(job, rx).await
}

#[tokio::test]
async fn a_hypothesis_without_mitts_on_its_path_reports_the_hint() {
    let bin = bin(false);
    let result = run_mitts(bin.path()).await;
    assert_eq!(result.exit_code, Some(127), "{}", output(&result));
    let error = result.error.as_deref().unwrap_or_default();
    assert_eq!(error, MISSING_MITTS);
    assert!(error.contains("Mitts must be installed on the build node"));
    assert!(error.contains("`[rust] runner = \"cargo\"`"));
}

#[tokio::test]
async fn a_mitts_that_exits_127_keeps_its_exit_code_without_an_error() {
    let bin = bin(true);
    let result = run_mitts(bin.path()).await;
    assert_eq!(result.exit_code, Some(127));
    assert_eq!(result.error, None);
    assert!(output(&result).contains("mitts: config not found"));
}

/// An overlay hypothesis whose PATH is a workspace directory holding an executable `mitts` that
/// exits 127; `delete` makes the hypothesis delete that `mitts`.
async fn run_overlay_mitts(delete: bool) -> Option<prod_code_protocol::ShadowHypothesisResult> {
    if overlay_unavailable().is_some() {
        return None;
    }
    let ws = tempfile::tempdir().unwrap();
    let tools = ws.path().join("tools");
    std::fs::create_dir(&tools).unwrap();
    let mitts = tools.join("mitts");
    std::fs::write(
        &mitts,
        "#!/bin/sh\necho 'mitts: config not found'\nexit 127\n",
    )
    .unwrap();
    std::fs::set_permissions(&mitts, std::fs::Permissions::from_mode(0o755)).unwrap();
    let shadow = tempfile::tempdir().unwrap();
    let files = if delete {
        vec![delta("tools/mitts", None)]
    } else {
        Vec::new()
    };
    let mut job = job(
        ws.path(),
        shadow.path(),
        "overlay-mitts",
        files,
        &["mitts", "check", "--workspace"],
    );
    job.env = vec![("PATH".to_string(), tools.to_string_lossy().into_owned())];
    let (_tx, rx) = tokio::sync::watch::channel(false);
    Some(run_overlay(job, rx).await)
}

#[tokio::test]
async fn an_overlay_hypothesis_that_deletes_mitts_from_its_path_reports_the_hint() {
    let Some(result) = run_overlay_mitts(true).await else {
        return;
    };
    assert_eq!(result.exit_code, Some(127), "{}", output(&result));
    assert_eq!(result.error.as_deref(), Some(MISSING_MITTS));
}

#[tokio::test]
async fn an_overlay_hypothesis_whose_mitts_exits_127_keeps_no_error() {
    let Some(result) = run_overlay_mitts(false).await else {
        return;
    };
    assert_eq!(result.exit_code, Some(127), "{}", output(&result));
    assert_eq!(result.error, None);
    assert!(output(&result).contains("mitts: config not found"));
}
