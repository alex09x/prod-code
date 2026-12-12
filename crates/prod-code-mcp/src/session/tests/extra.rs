/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! #2166: which queries may take a session besides the checkout's pooled one.

use super::super::extra::{ExtraSession, MAX_SESSIONS_PER_CHECKOUT};
use super::super::lifecycle::PoolKey;
use std::path::PathBuf;

fn key(engine: &str, checkout: &str) -> PoolKey {
    PoolKey {
        remote: "127.0.0.1:1".parse().unwrap(),
        root: PathBuf::from(format!("/nonexistent/extra-sessions/{checkout}")),
        identity: None,
        subpath: String::new(),
        engine: engine.to_string(),
    }
}

#[test]
fn only_read_only_queries_of_a_typescript_checkout_take_another_session() {
    let typescript = key("typescript", "reads");
    for method in [
        "workspace/symbol",
        "textDocument/definition",
        "textDocument/references",
        "textDocument/hover",
    ] {
        assert!(
            ExtraSession::reserve(&typescript, method).is_some(),
            "{method}"
        );
    }
    // Requests that change files keep the one pooled session and its queue.
    for method in [
        "textDocument/rename",
        "textDocument/prepareRename",
        "workspace/executeCommand",
        "prodCode/structuralReplace",
        "textDocument/codeAction",
    ] {
        assert!(
            ExtraSession::reserve(&typescript, method).is_none(),
            "{method}"
        );
    }
    // Every other engine keeps exactly one pooled session.
    for engine in ["rust", "go", "cpp", "python", "swift", ""] {
        let other = key(engine, "other");
        assert!(
            ExtraSession::reserve(&other, "textDocument/definition").is_none(),
            "{engine}"
        );
    }
}

#[test]
fn a_checkout_never_holds_more_sessions_than_the_limit() {
    let checkout = key("typescript", "limit");
    let extras: Vec<_> = (1..MAX_SESSIONS_PER_CHECKOUT)
        .map(|_| ExtraSession::reserve(&checkout, "workspace/symbol").expect("a session is free"))
        .collect();
    assert!(ExtraSession::reserve(&checkout, "workspace/symbol").is_none());
    // Another checkout has its own sessions.
    let elsewhere = key("typescript", "elsewhere");
    assert!(ExtraSession::reserve(&elsewhere, "workspace/symbol").is_some());
    // A session given back can be taken again.
    drop(extras);
    assert!(ExtraSession::reserve(&checkout, "workspace/symbol").is_some());
}
