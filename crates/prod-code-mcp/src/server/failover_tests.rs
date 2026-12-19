/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::{is_retryable_connection_error, rediscover_node_with};
use crate::server::failover_pin::{is_plaintext_refusal, is_unstarted_connection_error};
use anyhow::anyhow;
use prod_code_protocol::StatusResponse;
use prod_code_protocol::transport::PLAINTEXT_REFUSAL_PREFIX;

use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::PathBuf;

fn addr(port: u16) -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], port))
}

#[test]
fn retryable_errors_are_the_ones_where_nothing_ran() {
    let retryable = [
        "Failed to connect to remote gateway at 127.0.0.1:9400",
        "Connection refused (os error 111)",
        "No route to host",
        "Network is unreachable",
        "operation TIMED OUT",
        "request timeout",
        "Broken pipe",
        "Connection reset by peer",
        "connection closed before the reply",
        "the peer closed the connection",
        "Transport closed",
        "server closed connection",
        "capacity: this node has no memory for a new engine",
        "the gateway refused the session: capacity: busy",
        "this node has no memory for a new rust engine",
        "session refused for capacity",
        "capacity admission failed",
        "No space left on device",
        "node is short of disk",
        "pre-flight workspace sync failed",
        "unexpected sync probe response",
    ];
    for msg in retryable {
        let e = anyhow!("{msg}");
        assert!(
            is_retryable_connection_error("code_definition", &e),
            "{msg}"
        );
        // A command moves only when nothing could have started it (#2110).
        assert_eq!(
            is_retryable_connection_error("code_exec", &e),
            crate::server::failover_pin::is_unstarted_connection_error(&e),
            "{msg}"
        );
    }
    for unstarted in [
        "failed to connect to remote gateway at 127.0.0.1:9400: Host is down (os error 64)",
        "timed out connecting to gateway; check `prod-code status`",
        "pre-flight workspace sync failed",
    ] {
        let e = anyhow!("{unstarted}");
        assert!(
            is_retryable_connection_error("code_exec", &e),
            "{unstarted}"
        );
    }
    for maybe_ran in [
        "operation TIMED OUT",
        "Connection reset by peer",
        "server closed connection",
        "lost the connection to the gateway during exec (connection reset); the command's result is unknown",
    ] {
        let e = anyhow!("{maybe_ran}");
        assert!(
            !is_retryable_connection_error("code_exec", &e),
            "{maybe_ran}"
        );
    }
    let not_retryable = [
        "syntax error in file.rs",
        "",
        "lost the connection to the gateway during exec (connection reset); the command's result is unknown",
        "gateway closed the connection; the result is unknown",
        "connection refused, but the command's result is unknown",
    ];
    for msg in not_retryable {
        let e = anyhow!("{msg}");
        assert!(!is_retryable_connection_error("code_check", &e), "{msg}");
    }
    // The whole context chain is read, not only the outermost message.
    let chained = anyhow!("Connection refused (os error 111)").context("tool call failed");
    assert!(is_retryable_connection_error("code_symbols", &chained));
}

#[test]
fn local_tls_configuration_error_is_never_retried() {
    // The error a remote client raises when no mutual TLS or tunnel is configured, wrapped by
    // the remote_fs / cluster connect path as "failed to connect to remote gateway".
    let config = anyhow!(
        "failed to connect to remote gateway at 203.0.113.7:9400: remote gateway 203.0.113.7:9400 {} \
         (PROD_CODE_TLS_MODE is Disabled): set PROD_CODE_TLS_MODE=mutual with a client certificate",
        prod_code_protocol::transport::client::LOCAL_TLS_CONFIG_MESSAGE
    );
    for tool in ["code_symbols", "code_definition", "code_exec", "code_check"] {
        assert!(!is_retryable_connection_error(tool, &config), "{tool}");
    }
    // A genuine refusal of the same gateway still fails over.
    let refused = anyhow!(
        "failed to connect to remote gateway at 203.0.113.7:9400: Connection refused (os error 111)"
    );
    assert!(is_retryable_connection_error("code_symbols", &refused));
    assert!(is_retryable_connection_error("code_exec", &refused));
}

/// A checkout named `app` holding `files`, so the workspace identity and engine are known.
fn checkout(files: &[(&str, &str)]) -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("app");
    std::fs::create_dir_all(&root).unwrap();
    for (name, text) in files {
        std::fs::write(root.join(name), text).unwrap();
    }
    (dir, root)
}

const OLD: u16 = 9400;
const CARGO: (&str, &str) = (
    "Cargo.toml",
    "[package]\nname = \"app\"\nversion = \"0.1.0\"\n",
);

fn status(platform: &str, engines: &[&str], load_millis: u32) -> StatusResponse {
    StatusResponse {
        detected_engines: engines.iter().map(|e| e.to_string()).collect(),
        platform: Some(platform.into()),
        load_average_millis: Some(load_millis),
        cpu_count: Some(1),
        ..StatusResponse::default()
    }
}

async fn fallback(
    root: &std::path::Path,
    known: Vec<SocketAddr>,
    table: Vec<(u16, StatusResponse)>,
) -> Option<SocketAddr> {
    let table: HashMap<SocketAddr, StatusResponse> =
        table.into_iter().map(|(p, s)| (addr(p), s)).collect();
    rediscover_node_with(addr(OLD), root, Some(known), |a| {
        std::future::ready(table.get(&a).cloned().ok_or_else(|| anyhow!("{a} is down")))
    })
    .await
}

#[tokio::test]
async fn only_configured_workers_are_candidates_for_failover() {
    let (_dir, plain) = checkout(&[]);
    let (_rdir, rust) = checkout(&[CARGO]);
    let (_sdir, swift) = checkout(&[("Package.swift", "// swift-tools-version:5.9\n")]);
    let known = vec![addr(9411), addr(9412), addr(9413)];
    let linux = |engines: &[&str], load| status("linux x86_64", engines, load);
    let mac = |engines: &[&str], load| status("macos aarch64", engines, load);

    // The quietest answering peer; the old node is never asked, an unreachable one is skipped.
    let busy_and_quiet = vec![
        (OLD, linux(&[], 0)),
        (9411, linux(&[], 900)),
        (9412, linux(&[], 100)),
    ];
    assert_eq!(
        fallback(&plain, known.clone(), busy_and_quiet).await,
        Some(addr(9412))
    );
    assert_eq!(fallback(&plain, known.clone(), vec![]).await, None);
    assert_eq!(
        fallback(&plain, vec![], vec![(OLD, linux(&[], 0))]).await,
        None
    );

    // The engine filter.
    let by_engine = vec![
        (9411, linux(&["go"], 0)),
        (9412, linux(&["rust (rust-analyzer)"], 800)),
    ];
    assert_eq!(
        fallback(&rust, known.clone(), by_engine).await,
        Some(addr(9412))
    );

    // A Swift checkout needs a macOS node that serves swift.
    let by_os = vec![
        (9411, linux(&["swift (sourcekit-lsp)"], 0)),
        (9412, mac(&["rust"], 0)),
        (9413, mac(&["swift (sourcekit-lsp)"], 500)),
    ];
    assert_eq!(fallback(&swift, known, by_os).await, Some(addr(9413)));
}

/// The refusal of a plaintext connection is wrapped the way the MCP call sites wrap a failed
/// connect. It is never retried, for any tool, so no other configured node is tried.
#[test]
fn plaintext_refusal_is_never_retried_or_rerouted() {
    let refusal = std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        format!(
            "{} 192.0.2.1:9400: remote connections require mutual TLS",
            PLAINTEXT_REFUSAL_PREFIX
        ),
    );
    let e = anyhow::Error::new(refusal)
        .context("failed to connect to remote gateway at 192.0.2.1:9400");
    assert!(is_plaintext_refusal(&e));
    for tool in ["code_definition", "code_exec", "code_test"] {
        assert!(!is_retryable_connection_error(tool, &e), "{tool}");
        assert!(!is_unstarted_connection_error(&e), "{tool}");
    }
    // A genuine unreachable gateway still moves.
    let down = anyhow!("failed to connect to remote gateway at 127.0.0.1:9400: Host is down");
    assert!(!is_plaintext_refusal(&down));
    assert!(is_retryable_connection_error("code_definition", &down));
}
