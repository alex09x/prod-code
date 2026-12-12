/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `fix: true` plans no Cargo command of its own: it runs the planned check or lint, which comes
//! through `RunConfig`, so under a Mitts runner both passes are Mitts commands.

use super::*;

const LIB: &str = "use std::fmt;\npub fn sample() {}\n";

fn project(settings: &str) -> Workspace {
    Workspace::new(&[
        ("Cargo.toml", MANIFEST),
        ("src/lib.rs", LIB),
        ("prod-code.toml", settings),
    ])
}

#[tokio::test]
async fn the_fix_passes_of_lint_and_check_are_mitts_commands_under_mitts() {
    for (kind, subcommand) in [(VerifyKind::Lint, "clippy"), (VerifyKind::Check, "check")] {
        let ws = project("[rust]\nrunner = \"mitts\"\ntoolchain = \"1.97.1\"\n");
        let gateway = Gateway::start(vec![Step::rust(UNUSED), Step::green()]).await;
        let result = check_and_fix(gateway.addr, &ws.root(), None, kind, 10).await;
        let requests = gateway.finish().await;
        let result = result.unwrap();
        assert!(result.ok());
        assert_eq!(requests.len(), 2, "one pass before the fix and one after");
        for request in requests {
            assert_eq!(
                request.command[..4],
                ["env", "RUSTUP_TOOLCHAIN=1.97.1", "mitts", subcommand],
                "{:?}",
                request.command
            );
            assert!(
                !request.command.iter().any(|arg| arg == "cargo"),
                "{:?}",
                request.command
            );
        }
        assert_eq!(ws.read("src/lib.rs").as_bytes(), FIXED.as_bytes());
    }
}

#[tokio::test]
async fn the_fix_passes_stay_cargo_commands_under_cargo() {
    let ws = project("[rust]\nrunner = \"cargo\"\n");
    let gateway = Gateway::start(vec![Step::rust(UNUSED), Step::green()]).await;
    let result = check_and_fix(gateway.addr, &ws.root(), None, VerifyKind::Lint, 10).await;
    let requests = gateway.finish().await;
    result.unwrap();
    assert_eq!(requests.len(), 2);
    for request in requests {
        assert_eq!(request.command[..2], ["cargo", "clippy"]);
        assert!(
            !request.command.iter().any(|arg| arg == "fix"),
            "{:?}",
            request.command
        );
    }
}
