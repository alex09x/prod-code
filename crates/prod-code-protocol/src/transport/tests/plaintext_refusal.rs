/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::super::client::{clear_client_tls_cache, connect_stream_with_client_config};
use super::super::stream::AnyStream;
use crate::tls::{
    TLS_CA_ENV, TLS_CERT_ENV, TLS_KEY_ENV, TLS_MODE_ENV, TLS_PIN_ENV, TLS_SERVER_NAME_ENV,
};
use std::time::{Duration, Instant};

/// Clears every client TLS setting so that the test sees a bare process environment.
fn clear_tls_env() {
    clear_client_tls_cache();
    for var in [
        TLS_MODE_ENV,
        TLS_CERT_ENV,
        TLS_KEY_ENV,
        TLS_CA_ENV,
        TLS_PIN_ENV,
        TLS_SERVER_NAME_ENV,
    ] {
        unsafe {
            std::env::remove_var(var);
        }
    }
}

/// A non-loopback address from the documentation range: a connection attempt to it would hang
/// until the connect timeout, so an immediate answer shows that none was made.
const REMOTE: &str = "192.0.2.1:9400";

#[tokio::test]
async fn remote_plaintext_refusal_names_every_setting_and_fails_before_any_attempt() {
    let _lock = crate::tls::tests::TEST_ENV_LOCK.lock().await;
    clear_tls_env();
    let addr: std::net::SocketAddr = REMOTE.parse().unwrap();

    let started = Instant::now();
    let err = tokio::time::timeout(
        Duration::from_secs(1),
        connect_stream_with_client_config(addr, Some("token"), None),
    )
    .await
    .expect("refusal must not wait for a connection attempt")
    .err()
    .expect("plaintext remote connection must be refused");

    assert!(started.elapsed() < Duration::from_secs(1));
    assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
    let message = err.to_string();
    assert!(message.contains(REMOTE), "{message}");
    for name in [
        TLS_MODE_ENV,
        TLS_CERT_ENV,
        TLS_KEY_ENV,
        TLS_CA_ENV,
        TLS_SERVER_NAME_ENV,
        TLS_PIN_ENV,
    ] {
        assert!(message.contains(name), "missing {name}: {message}");
    }
    assert!(message.contains("=mutual"), "{message}");
    assert!(message.contains("--bind 127.0.0.1:9400"), "{message}");
    assert!(message.contains("127.0.0.1:9400"), "{message}");
}

#[tokio::test]
async fn loopback_plaintext_connection_still_succeeds_without_tls_settings() {
    let _lock = crate::tls::tests::TEST_ENV_LOCK.lock().await;
    clear_tls_env();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let addr = listener.local_addr().unwrap();
    let accept = tokio::spawn(async move { listener.accept().await.map(|_| ()) });

    let stream = connect_stream_with_client_config(addr, None, None)
        .await
        .unwrap();
    assert!(matches!(stream, AnyStream::Tcp(_)));
    accept.await.unwrap().unwrap();
}
