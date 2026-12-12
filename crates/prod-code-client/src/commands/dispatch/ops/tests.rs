/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `sync --pull` and `pull` need the workspace root and a gateway before they pull anything;
//! relative file names are taken from the directory the command runs in, absolute ones as
//! they are.

use crate::commands::dispatch::tests::{answered_locally, refusal_in};
use std::path::Path;

#[test]
fn coverage_w2_sync_pull_without_a_path_has_an_actionable_refusal() {
    assert_eq!(
        refusal_in(None, &["sync", "--pull"]),
        "--pull requires at least one file or path to pull (e.g. `prod-code sync --pull path/to/file.rs` or `prod-code pull <files...>`); to push current changes omit --pull"
    );
}

#[test]
fn coverage_w2_expression_text_dispatch_renders_a_local_proposal() {
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("proposal.rs");
    std::fs::write(
        &file,
        "fn sample() {\n    let value: u32 = 7;\n    value\n}\n",
    )
    .unwrap();
    let output = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "commands::dispatch::ops::tests::coverage_w2_expression_text_child",
            "--nocapture",
        ])
        .env("PROD_CODE_W2_PROPOSAL_FILE", &file)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    let stdout = String::from_utf8(output.stdout).unwrap();
    assert!(
        stdout.contains("Exact type match: `value` is declared as `u32`"),
        "{stdout}"
    );
    assert!(stdout.contains("value"), "{stdout}");
}

#[test]
fn coverage_w2_expression_text_child() {
    let Ok(file) = std::env::var("PROD_CODE_W2_PROPOSAL_FILE") else {
        return;
    };
    answered_locally(&["propose-expression", &file, "3", "u32"]).unwrap();
}

#[test]
fn pulling_needs_a_workspace_root() {
    for args in [vec!["pull", "src/a.rs"], vec!["sync", "--pull", "src/a.rs"]] {
        assert_eq!(
            refusal_in(None, &args),
            "Failed to resolve workspace root",
            "{args:?}"
        );
    }
}

#[test]
fn relative_and_absolute_files_reach_the_pull_and_stop_at_the_unreachable_gateway() {
    let root: &'static Path = Box::leak(std::env::temp_dir().into_boxed_path());
    let absolute = root.join("abs.rs").to_string_lossy().into_owned();
    for args in [
        vec!["pull", "src/a.rs", absolute.as_str()],
        vec!["sync", "--pull", "src/a.rs"],
        vec!["sync", "--pull", absolute.as_str()],
    ] {
        let message = refusal_in(Some(root), &args);
        assert!(
            message.starts_with(
                "cannot pull from node 127.0.0.1:9; use the node printed by prod-code exec (--remote NODE)"
            ),
            "{args:?}: {message}"
        );
    }
}

#[test]
fn expression_proposals_and_the_cluster_report_are_answered_from_the_checkout() {
    let file = std::env::current_dir()
        .expect("cwd")
        .join("src/commands/common.rs");
    let file = file.to_string_lossy().into_owned();
    answered_locally(&["propose-expression", &file, "20", "String", "--json"])
        .expect("the proposal is answered locally");
    let message = refusal_in(
        None,
        &[
            "propose-expression",
            "missing_scratch_file.rs",
            "1",
            "String",
            "--json",
        ],
    );
    assert!(message.starts_with("Failed to read file "), "{message}");
    assert!(
        message.ends_with("/missing_scratch_file.rs: No such file or directory (os error 2)"),
        "{message}"
    );
    answered_locally(&["cluster", "--json"]).expect("a report of no nodes");
}

#[test]
#[should_panic(expected = "handled before placement")]
fn status_never_reaches_the_ops_dispatcher() {
    let _ = answered_locally(&["status"]);
}

#[test]
#[should_panic(expected = "handled before placement")]
fn report_issue_never_reaches_the_ops_dispatcher() {
    let _ = answered_locally(&["report-issue", "--title", "scratch", "--body", "scratch"]);
}

#[test]
fn an_internal_domain_is_resolved_without_a_lookup() {
    answered_locally(&["resolve", "shop.code.internal", "--json"])
        .expect("an internal domain resolves from the cluster view alone");
}

#[test]
fn coverage_w3_metrics_with_no_nodes_is_a_successful_empty_report() {
    for args in [vec!["metrics"], vec!["metrics", "--json"]] {
        answered_locally(&args).unwrap();
    }
}

#[test]
fn coverage_w3_expression_relative_path_and_refusal_are_rendered() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(
        dir.path().join("proposal.rs"),
        "fn sample() {\n    let value: u32 = 7;\n    value\n}\n",
    )
    .unwrap();
    for mode in ["json", "text", "missing"] {
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .current_dir(dir.path())
            .args([
                "--exact",
                "commands::dispatch::ops::tests::coverage_w3_expression_child",
                "--nocapture",
            ])
            .env("PROD_CODE_W3_EXPRESSION_MODE", mode)
            .output()
            .unwrap();
        let stdout = String::from_utf8(output.stdout).unwrap();
        assert_eq!(
            output.status.code(),
            Some(0),
            "{stdout}\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
        if mode == "json" {
            assert!(stdout.contains("\"candidate_count\": 1"), "{stdout}");
            assert!(stdout.contains("\"expression\": \"value\""), "{stdout}");
        } else if mode == "text" {
            assert!(
                stdout.contains("Exact type match: `value` is declared as `u32`"),
                "{stdout}"
            );
        } else {
            assert!(stdout.contains("Failed to read file"), "{stdout}");
            assert!(stdout.contains("missing.rs"), "{stdout}");
        }
    }
}

#[test]
fn coverage_w3_expression_child() {
    let Ok(mode) = std::env::var("PROD_CODE_W3_EXPRESSION_MODE") else {
        return;
    };
    let file = if mode == "missing" {
        "missing.rs"
    } else {
        "proposal.rs"
    };
    let mut args = vec!["propose-expression", file, "3", "u32"];
    if mode == "json" {
        args.push("--json");
    }
    if mode == "missing" {
        let error = answered_locally(&args).unwrap_err();
        assert_eq!(
            error.to_string(),
            format!(
                "Failed to read file {}",
                std::env::current_dir()
                    .unwrap()
                    .join("missing.rs")
                    .display()
            )
        );
        println!("{error}");
    } else {
        answered_locally(&args).unwrap();
    }
}

#[test]
fn coverage_w3_package_commands_cannot_enter_the_ops_dispatcher() {
    use crate::cli::Commands as Top;
    use crate::commands::dispatch::tests::{on_big_stack, parse};
    // Other groups' commands cannot reach the ops dispatcher at all: its argument type
    // refuses them at compile time.
    for args in [vec!["package", "status"]] {
        let panic = std::panic::catch_unwind(|| {
            on_big_stack(move || {
                let Top::Ops(command) = parse(&args) else {
                    unreachable!("package is an ops command")
                };
                let runtime = tokio::runtime::Builder::new_current_thread()
                    .enable_all()
                    .build()
                    .unwrap();
                let cx = super::DispatchContext {
                    remote: "127.0.0.1:9".parse().unwrap(),
                    remotes: &[],
                    placement_key: "coverage-w3",
                    cwd_engine: None,
                    lsp_engine: None,
                    cwd_root: None,
                };
                runtime.block_on(super::dispatch_ops(command, &cx)).unwrap();
            })
        })
        .unwrap_err();
        assert_eq!(
            panic.downcast_ref::<&str>(),
            Some(&"internal error: entered unreachable code")
        );
    }
}
