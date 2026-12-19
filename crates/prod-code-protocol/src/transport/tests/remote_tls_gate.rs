/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::super::client::require_remote_tls_mode;
use crate::tls::TlsMode;
use std::net::SocketAddr;

#[test]
fn non_loopback_without_mutual_tls_is_rejected_naming_local_settings() {
    let addr: SocketAddr = "203.0.113.7:9400".parse().unwrap();
    for mode in [TlsMode::Disabled, TlsMode::Auto, TlsMode::Strict] {
        let err = require_remote_tls_mode(addr, mode).expect_err("must reject");
        assert_eq!(err.kind(), std::io::ErrorKind::PermissionDenied);
        let msg = err.to_string();
        assert!(msg.contains("203.0.113.7:9400"), "{msg}");
        assert!(msg.contains("PROD_CODE_TLS_MODE=mutual"), "{msg}");
        assert!(msg.contains("PROD_CODE_TLS_CERT"), "{msg}");
        assert!(msg.contains("PROD_CODE_TLS_KEY"), "{msg}");
        assert!(msg.contains("loopback SSH tunnel"), "{msg}");
    }
}

#[test]
fn non_loopback_with_mutual_tls_is_not_rejected() {
    let addr: SocketAddr = "203.0.113.7:9400".parse().unwrap();
    require_remote_tls_mode(addr, TlsMode::Mutual).expect("mutual TLS passes the gate");
}

#[test]
fn loopback_without_tls_is_not_rejected() {
    for raw in ["127.0.0.1:9400", "[::1]:9400"] {
        let addr: SocketAddr = raw.parse().unwrap();
        for mode in [TlsMode::Disabled, TlsMode::Auto, TlsMode::Strict] {
            require_remote_tls_mode(addr, mode).expect("loopback is never rejected here");
        }
    }
}
