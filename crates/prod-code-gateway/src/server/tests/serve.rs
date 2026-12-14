/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A gateway that really starts: it accepts on TCP and on a socket path, answers, and stops
//! on the signal a supervisor sends. Each test runs alone in a child process (`isolated!`),
//! because delivering a signal and setting the environment are process-wide.

use super::*;
use futures_util::{SinkExt, StreamExt};
use prod_code_protocol::{AuthToken, ProdCodeCodec, WireMessage};
use serde_json::{Value, json};
use std::net::SocketAddr;
use tokio_util::codec::Framed;

pub(super) fn configure_environment(token: Option<&str>) {
    for var in prod_code_protocol::tls::TLS_ENV_VARS {
        unsafe {
            std::env::remove_var(var);
        }
    }
    unsafe {
        std::env::set_var("PROD_CODE_TLS_MODE", "disabled");
        std::env::remove_var("PROD_CODE_AUTH_TOKEN_FILE");
        match token {
            Some(token) => std::env::set_var("PROD_CODE_AUTH_TOKEN", token),
            None => std::env::remove_var("PROD_CODE_AUTH_TOKEN"),
        }
    }
}

async fn ask<T>(client: &mut Framed<T, ProdCodeCodec>, message: WireMessage) -> WireMessage
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    client.send(message).await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), client.next())
        .await
        .expect("an answer")
        .expect("the connection stays open")
        .expect("a frame")
}

/// A plain HTTP request, the way a load balancer's health check makes it: the gateway answers
/// in HTTP and closes.
async fn http_get<T>(mut stream: T, path: &str) -> (u16, Value)
where
    T: tokio::io::AsyncRead + tokio::io::AsyncWrite + Unpin,
{
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let request = format!("GET {path} HTTP/1.1\r\nHost: sample\r\n\r\n");
    stream.write_all(request.as_bytes()).await.unwrap();
    let mut raw = String::new();
    tokio::time::timeout(Duration::from_secs(10), stream.read_to_string(&mut raw))
        .await
        .expect("the gateway answers")
        .unwrap();
    let (head, body) = raw.split_once("\r\n\r\n").expect("a complete answer");
    assert!(head.contains("Content-Type: application/json"), "{head}");
    let status = head.split_whitespace().nth(1).unwrap().parse().unwrap();
    (status, serde_json::from_str(body).unwrap())
}

async fn tcp_stream(addr: SocketAddr) -> tokio::net::TcpStream {
    let loopback = SocketAddr::from(([127, 0, 0, 1], addr.port()));
    tokio::net::TcpStream::connect(loopback).await.unwrap()
}

async fn tcp(addr: SocketAddr) -> Framed<tokio::net::TcpStream, ProdCodeCodec> {
    Framed::new(tcp_stream(addr).await, ProdCodeCodec::new())
}

/// Starts the gateway, runs `exercise` against the address it announces, then stops it with
/// `signal` and returns what `run` returned.
pub(super) async fn serve_then_stop<F, Fut>(
    cli: ServerCli,
    signal: libc::c_int,
    exercise: F,
) -> Result<()>
where
    F: FnOnce(SocketAddr) -> Fut,
    Fut: std::future::Future<Output = ()>,
{
    let (announce, announced) = tokio::sync::oneshot::channel();
    let server = run_announcing(cli, Some(announce));
    let driver = async {
        let addr = tokio::time::timeout(Duration::from_secs(20), announced)
            .await
            .expect("the gateway starts")
            .expect("the gateway announces its address");
        exercise(addr).await;
        assert_eq!(unsafe { libc::kill(libc::getpid(), signal) }, 0);
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(server, driver)
    })
    .await
    .expect("the gateway stops on the signal");
    result
}

/// A scrape port already taken does not stop the gateway, and the Pushgateway client posts
/// the metrics under the configured job and instance.
#[tokio::test]
async fn metrics_push_runs_and_an_occupied_scrape_port_leaves_the_gateway_serving() {
    crate::test_cache_support::isolated!();
    configure_environment(None);
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let temp = tempfile::tempdir().unwrap();
    let occupied = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let pushgateway = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let mut cli =
        ServerCli::try_parse_from(["gateway", "--bind", "127.0.0.1:0", "--no-admission"]).unwrap();
    cli.storage = temp.path().join("storage");
    cli.prometheus_listen = Some(occupied.local_addr().unwrap());
    cli.prometheus_push_url = Some(format!("http://{}", pushgateway.local_addr().unwrap()));
    cli.prometheus_job = "sample-job".into();
    cli.prometheus_instance = Some("sample-instance".into());
    cli.prometheus_push_interval_secs = 1;

    let result = serve_then_stop(cli, libc::SIGTERM, |addr| async move {
        let (status, _) = http_get(tcp_stream(addr).await, "/health").await;
        assert_eq!(status, 200);
        let (mut push, _) = tokio::time::timeout(Duration::from_secs(10), pushgateway.accept())
            .await
            .expect("the metrics are pushed")
            .unwrap();
        let mut head = Vec::new();
        let mut byte = [0u8; 1];
        while !head.ends_with(b"\r\n\r\n") && push.read(&mut byte).await.unwrap() == 1 {
            head.push(byte[0]);
        }
        let head = String::from_utf8(head).unwrap();
        assert!(
            head.starts_with("POST /metrics/job/sample-job/instance/sample-instance HTTP/1.1\r\n"),
            "{head}"
        );
        push.write_all(b"HTTP/1.1 202 Accepted\r\nContent-Length: 0\r\n\r\n")
            .await
            .unwrap();
    })
    .await;
    assert!(result.is_ok(), "{result:?}");
    drop(occupied);
}

/// With TLS required and credentials configured, a plaintext connection gets an HTTP 426 and
/// is closed instead of reaching a session.
#[tokio::test]
async fn a_strict_tls_gateway_turns_plaintext_connections_away() {
    crate::test_cache_support::isolated!();
    configure_environment(None);
    use prod_code_protocol::tls::pki;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    let temp = tempfile::tempdir().unwrap();
    let (ca_cert, ca_key) = pki::generate_ca("sample-ca").unwrap();
    let (node_cert, node_key) = pki::generate_node_cert(
        &ca_cert,
        &ca_key,
        &["localhost".to_string()],
        &["127.0.0.1".parse().unwrap()],
    )
    .unwrap();
    let pki_dir = temp.path().join("pki");
    let (ca_path, _) = pki::write_cert_and_key(&pki_dir, "ca", &ca_cert, &ca_key).unwrap();
    let (cert_path, key_path) =
        pki::write_cert_and_key(&pki_dir, "node", &node_cert, &node_key).unwrap();
    unsafe {
        std::env::set_var("PROD_CODE_TLS_MODE", "strict");
        std::env::set_var("PROD_CODE_TLS_CERT", &cert_path);
        std::env::set_var("PROD_CODE_TLS_KEY", &key_path);
        std::env::set_var("PROD_CODE_TLS_CA", &ca_path);
    }
    let mut cli =
        ServerCli::try_parse_from(["gateway", "--bind", "127.0.0.1:0", "--no-admission"]).unwrap();
    cli.storage = temp.path().join("storage");

    let result = serve_then_stop(cli, libc::SIGTERM, |addr| async move {
        let mut stream = tcp_stream(addr).await;
        stream
            .write_all(b"GET /health HTTP/1.1\r\nHost: sample\r\n\r\n")
            .await
            .unwrap();
        let mut answer = String::new();
        tokio::time::timeout(Duration::from_secs(10), stream.read_to_string(&mut answer))
            .await
            .expect("the gateway answers and closes")
            .unwrap();
        assert!(
            answer.starts_with("HTTP/1.1 426 Upgrade Required\r\n"),
            "{answer}"
        );
    })
    .await;
    assert!(result.is_ok(), "{result:?}");
}

#[tokio::test]
async fn a_running_gateway_serves_tcp_and_a_socket_then_stops_on_sigterm() {
    crate::test_cache_support::isolated!();
    configure_environment(None);
    let temp = tempfile::tempdir().unwrap();
    let shadow = temp.path().join("shadow");
    std::fs::create_dir_all(shadow.join(".prod-code-hypothesis-abandoned")).unwrap();
    std::fs::write(shadow.join("keep.txt"), "kept").unwrap();
    let build_cache = temp.path().join("build-cache");
    std::fs::create_dir_all(build_cache.join("idle")).unwrap();
    let socket = temp.path().join("gateway.sock");
    let mut cli =
        ServerCli::try_parse_from(["gateway", "--bind", "127.0.0.1:0", "--no-admission"]).unwrap();
    cli.storage = temp.path().join("storage");
    cli.shadow_dir = Some(shadow.clone());
    cli.socket_path = Some(socket.clone());
    cli.build_cache_ram = true;
    cli.build_cache_dir = Some(build_cache);
    cli.engines = vec![" UNAVAILABLE-TEST-ENGINE ".into(), " ".into()];
    cli.advertise = Some("sample-node".into());
    cli.peers = "sample-node, 127.0.0.1:1, ".into();

    let socket_path = socket.clone();
    let leftover = shadow.join(".prod-code-hypothesis-abandoned");
    let result = serve_then_stop(cli, libc::SIGTERM, |addr| async move {
        let (status, body) = http_get(tcp_stream(addr).await, "/health").await;
        assert_eq!(status, 200);
        assert_eq!(
            body,
            json!({ "status": "ok", "service": "prod-code-gateway" })
        );
        let mut over_tcp = tcp(addr).await;
        match ask(&mut over_tcp, WireMessage::StatusRequest).await {
            WireMessage::StatusResponse(status) => {
                assert_eq!(status.server_pid, std::process::id());
            }
            other => panic!("expected a status, got {other:?}"),
        }
        match ask(&mut over_tcp, WireMessage::ClusterRequest).await {
            WireMessage::ClusterResponse(view) => assert_eq!(view.this_node, "sample-node"),
            other => panic!("expected a cluster view, got {other:?}"),
        }

        let stream = tokio::net::UnixStream::connect(&socket_path).await.unwrap();
        let (status, body) = http_get(stream, "/elsewhere").await;
        assert_eq!(status, 426);
        assert_eq!(body["error"], "protocol_mismatch");
    })
    .await;
    result.unwrap();
    assert!(!leftover.exists(), "an abandoned hypothesis is swept");
    assert_eq!(
        std::fs::read_to_string(shadow.join("keep.txt")).unwrap(),
        "kept"
    );
    assert!(!socket.exists(), "the socket path is removed on exit");
}

#[tokio::test]
async fn a_gateway_with_a_token_serves_only_connections_that_open_with_it_and_stops_on_sigint() {
    crate::test_cache_support::isolated!();
    configure_environment(Some("sample-token"));
    let temp = tempfile::tempdir().unwrap();
    let mut cli =
        ServerCli::try_parse_from(["gateway", "--bind", "127.0.0.1:0", "--no-admission"]).unwrap();
    cli.storage = temp.path().join("storage");
    cli.shadow_dir = Some(temp.path().join("shadow"));

    let result = serve_then_stop(cli, libc::SIGINT, |addr| async move {
        let (status, body) = http_get(tcp_stream(addr).await, "/healthz").await;
        assert_eq!(status, 200);
        assert_eq!(body["service"], "prod-code-gateway");
        for first in [
            WireMessage::StatusRequest,
            WireMessage::Auth(AuthToken("another-token".into())),
        ] {
            match ask(&mut tcp(addr).await, first).await {
                WireMessage::Disconnect { reason } => assert_eq!(reason, AUTH_REFUSED),
                other => panic!("expected a refusal, got {other:?}"),
            }
        }
        let mut client = tcp(addr).await;
        client
            .send(WireMessage::Auth(AuthToken("sample-token".into())))
            .await
            .unwrap();
        // With no advertised address the gateway names itself by the bound port.
        match ask(&mut client, WireMessage::ClusterRequest).await {
            WireMessage::ClusterResponse(view) => {
                assert!(
                    view.this_node.ends_with(&format!(":{}", addr.port())),
                    "{view:?}"
                );
            }
            other => panic!("expected a cluster view, got {other:?}"),
        }
    })
    .await;
    result.unwrap();
}

/// #1486: SIGTERM stops accepting, but a session that is open goes on being answered, and `run`
/// returns only once it has finished, not while it is still being served.
#[tokio::test]
async fn sigterm_waits_for_open_sessions_before_returning() {
    crate::test_cache_support::isolated!();
    configure_environment(None);
    let temp = tempfile::tempdir().unwrap();
    let mut cli =
        ServerCli::try_parse_from(["gateway", "--bind", "127.0.0.1:0", "--no-admission"]).unwrap();
    cli.storage = temp.path().join("storage");
    let closed = std::sync::Arc::new(std::sync::Mutex::new(None::<std::time::Instant>));
    let closed_by_client = std::sync::Arc::clone(&closed);
    let (announce, announced) = tokio::sync::oneshot::channel();
    let closed_at_return = std::sync::Arc::clone(&closed);
    // What the session had done when `run` returned.
    let server = async move {
        let result = run_announcing(cli, Some(announce)).await;
        (result, closed_at_return.lock().unwrap().is_some())
    };
    let driver = async move {
        let addr = tokio::time::timeout(Duration::from_secs(20), announced)
            .await
            .expect("the gateway starts")
            .expect("the gateway announces its address");
        let mut session = tcp(addr).await;
        assert!(matches!(
            ask(&mut session, WireMessage::StatusRequest).await,
            WireMessage::StatusResponse(_)
        ));
        assert_eq!(unsafe { libc::kill(libc::getpid(), libc::SIGTERM) }, 0);
        // Still served after the signal.
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(matches!(
            ask(&mut session, WireMessage::StatusRequest).await,
            WireMessage::StatusResponse(_)
        ));
        // A new connection is no longer accepted.
        let refused =
            tokio::net::TcpStream::connect(SocketAddr::from(([127, 0, 0, 1], addr.port()))).await;
        assert!(refused.is_err(), "the listener is closed after SIGTERM");
        *closed_by_client.lock().unwrap() = Some(std::time::Instant::now());
        drop(session);
    };
    let ((result, session_done), ()) = tokio::time::timeout(Duration::from_secs(30), async {
        tokio::join!(server, driver)
    })
    .await
    .expect("the gateway stops once its session is done");
    result.unwrap();
    assert!(
        session_done,
        "run returned before its open session was done"
    );
}
