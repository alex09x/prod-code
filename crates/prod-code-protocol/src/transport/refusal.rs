/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The refusal of a plaintext connection to a non-loopback address. It names the settings that
//! would make the connection allowed, so that a client without them knows what to set.

use super::client::LOCAL_TLS_CONFIG_MESSAGE;
use crate::tls::{
    TLS_CA_ENV, TLS_CERT_ENV, TLS_KEY_ENV, TLS_MODE_ENV, TLS_PIN_ENV, TLS_SERVER_NAME_ENV, TlsMode,
};
use std::net::SocketAddr;

/// The text that opens every plaintext refusal. Callers that retry a failed connection elsewhere
/// must recognise it and never retry it: a refused address is not re-routed to another node.
pub const PLAINTEXT_REFUSAL_PREFIX: &str = "refusing plaintext connection to";

/// The error for a connection to `addr` that has neither mutual TLS nor a loopback SSH tunnel.
/// It is returned before any connection attempt is made, and it is the only outcome for such an
/// address: there is no plaintext retry and no other node is tried in its place.
pub(super) fn remote_plaintext_refusal(addr: SocketAddr, mode: TlsMode) -> std::io::Error {
    let port = addr.port();
    std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        format!(
            "{PLAINTEXT_REFUSAL_PREFIX} {addr}: the gateway {LOCAL_TLS_CONFIG_MESSAGE} \
             (PROD_CODE_TLS_MODE is {mode:?}). Remote connections require mutual TLS or a loopback \
             SSH tunnel. For mutual TLS set {TLS_MODE_ENV}=mutual, {TLS_CERT_ENV} and {TLS_KEY_ENV} \
             (this client's certificate and key), {TLS_CA_ENV} (the CA that signed the gateway's \
             certificate), and {TLS_SERVER_NAME_ENV} (the name on that certificate) or {TLS_PIN_ENV} \
             (the gateway certificate's pin). For a loopback SSH tunnel, run `ssh -L \
             {port}:127.0.0.1:{port} <gateway-host>` and connect to 127.0.0.1:{port}; the gateway \
             must then bind loopback with `--bind 127.0.0.1:{port}`. No other node is tried for \
             this address."
        ),
    )
}
