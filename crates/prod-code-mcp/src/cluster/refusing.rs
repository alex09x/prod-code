/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! An address for tests that refuses connections.

use std::net::SocketAddr;
use tokio::net::TcpSocket;

/// An address on this machine that refuses connections as long as the socket lives. It is bound
/// and does not listen, so that no other test gets its port. On macOS such a socket can leave a
/// connection without an answer, so the port is free there.
pub(crate) fn address() -> (SocketAddr, Option<TcpSocket>) {
    let socket = TcpSocket::new_v4().unwrap();
    socket.bind("127.0.0.1:0".parse().unwrap()).unwrap();
    let address = socket.local_addr().unwrap();
    (address, (!cfg!(target_os = "macos")).then_some(socket))
}
