/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::buffer::tune;
use super::stream::{AUTH_TOKEN_ENV, AUTH_TOKEN_FILE_ENV, AnyStream};
use crate::messages::{AuthToken, WireMessage};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::sync::{Arc, RwLock};
use std::time::Duration;
use tokio::io::AsyncWriteExt;
use tokio::net::TcpStream;
use tokio_util::codec::Encoder;

/// Resolves the cluster authentication token from [`AUTH_TOKEN_ENV`] or [`AUTH_TOKEN_FILE_ENV`],
/// distinguishing absent configuration (`Ok(None)`) from an invalid or unreadable selected
/// token file or a non-UTF-8 direct token (`Err`) (#1246).
pub fn try_auth_token() -> std::io::Result<Option<String>> {
    let env = match std::env::var(AUTH_TOKEN_ENV) {
        Ok(val) => Some(val),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{AUTH_TOKEN_ENV} contains invalid UTF-8"),
            ));
        }
    };
    let file = std::env::var_os(AUTH_TOKEN_FILE_ENV).map(PathBuf::from);
    resolve_token(env.as_deref(), file.as_deref())
}

/// The token every connection of this cluster opens with (#402), for clients and gateways
/// alike: [`AUTH_TOKEN_ENV`], else the first line of the file [`AUTH_TOKEN_FILE_ENV`] names.
///
/// Prefer [`try_auth_token`] in callers that can propagate [`std::io::Result`].
///
/// # Panics
///
/// Panics (failing closed) if [`AUTH_TOKEN_ENV`] is not valid UTF-8, or if the selected
/// [`AUTH_TOKEN_FILE_ENV`] path is empty, unreadable, not valid UTF-8, or has no nonblank
/// first line (#1246). A blank direct token falls back to the file; without a configured
/// file it preserves tokenless (`None`) mode. Legacy callers expecting `Option<String>`
/// never silently treat a broken selected token file as tokenless mode.
pub fn auth_token() -> Option<String> {
    try_auth_token()
        .unwrap_or_else(|err| panic!("invalid cluster authentication token configuration: {err}"))
}

/// The token from the variable's value `env` when it has one, otherwise from the first line of
/// `file`; blank direct values fall back to `file`, while a configured `file` that cannot be
/// read, is not valid UTF-8, or has a blank first line is an error (#1246).
pub(crate) fn resolve_token(
    env: Option<&str>,
    file: Option<&Path>,
) -> std::io::Result<Option<String>> {
    if let Some(token) = env.map(str::trim).filter(|t| !t.is_empty()) {
        return Ok(Some(token.to_string()));
    }
    let Some(path) = file else {
        return Ok(None);
    };
    if path.as_os_str().is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("{AUTH_TOKEN_FILE_ENV} is set to an empty path"),
        ));
    }
    let text = std::fs::read_to_string(path).map_err(|e| {
        std::io::Error::new(
            e.kind(),
            format!(
                "failed to read auth token file {} ({AUTH_TOKEN_FILE_ENV}): {e}",
                path.display()
            ),
        )
    })?;
    let token = text.lines().next().map(str::trim).unwrap_or("");
    if token.is_empty() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            format!(
                "auth token file {} ({AUTH_TOKEN_FILE_ENV}) is empty or has a blank first line",
                path.display()
            ),
        ));
    }
    Ok(Some(token.to_string()))
}

/// How long a node gets to accept a connection before it is reported as not answering. Without
/// a limit the operating system's own connect timeout applies, once per attempt (#1938).
pub const CONNECT_TIMEOUT: Duration = Duration::from_secs(8);

/// `connect` under `limit`: a node that does not answer in time is a `TimedOut` error that names
/// the node and what to do about it, not the bare "Connection timed out" of the system, and
/// it is not tried again.
pub(crate) async fn connect_within<T>(
    addr: SocketAddr,
    limit: Duration,
    connect: impl std::future::Future<Output = std::io::Result<T>>,
) -> std::io::Result<T> {
    match tokio::time::timeout(limit, connect).await {
        Ok(result) => result,
        Err(_) => Err(std::io::Error::new(
            std::io::ErrorKind::TimedOut,
            format!(
                "no answer from {addr} within {}s: the node is down or not reachable from here; \
                 check it with `prod-code status`, or run on another node with `--remote` or \
                 `--pin-node`",
                limit.as_secs().max(1)
            ),
        )),
    }
}

/// Establishes a raw tuned TCP connection to `addr` with backoff retries for transient ARP/network errors.
pub(crate) async fn connect_raw_tcp(addr: SocketAddr) -> std::io::Result<TcpStream> {
    let mut last_err = None;
    for attempt in 0..3 {
        if attempt > 0 {
            let backoff = match last_err
                .as_ref()
                .and_then(|e: &std::io::Error| e.raw_os_error())
            {
                Some(65) => Duration::from_millis(100 * attempt as u64),
                _ => Duration::from_millis(50 * (1 << (attempt - 1))),
            };
            tokio::time::sleep(backoff).await;
        }
        match connect_within(addr, CONNECT_TIMEOUT, TcpStream::connect(addr)).await {
            Ok(stream) => {
                tune(&stream);
                return Ok(stream);
            }
            // A node that does not answer is not asked again at once: that only repeats the wait.
            Err(e) if e.kind() == std::io::ErrorKind::TimedOut => return Err(e),
            Err(e) => {
                last_err = Some(e);
            }
        }
    }
    Err(last_err.unwrap())
}

/// Connects to `addr` with a raw tuned TCP stream, failing closed if TLS is strictly required.
pub(crate) async fn connect_raw_tcp_with(
    addr: SocketAddr,
    token: Option<&str>,
) -> std::io::Result<TcpStream> {
    let mode = crate::tls::TlsMode::from_env()?;
    if mode.is_required() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "Refusing plaintext TCP connection to {addr}: TLS mode '{mode:?}' is strictly required"
            ),
        ));
    }
    let mut stream = connect_raw_tcp(addr).await?;
    if let Some(token) = token {
        let mut frame = bytes::BytesMut::new();
        crate::codec::ProdCodeCodec::new()
            .encode(WireMessage::Auth(AuthToken(token.to_string())), &mut frame)?;
        stream.write_all(&frame).await?;
    }
    Ok(stream)
}

/// Pre-negotiated/built client TLS 1.3 configuration and SNI server name.
pub type BuiltClientTls = (
    Arc<rustls::ClientConfig>,
    rustls::pki_types::ServerName<'static>,
);

static DEFAULT_CLIENT_TLS: RwLock<Option<Option<BuiltClientTls>>> = RwLock::new(None);

#[cfg(unix)]
static WORKERS: std::sync::OnceLock<std::collections::BTreeMap<SocketAddr, PathBuf>> =
    std::sync::OnceLock::new();

/// The CLI installs this closed set once, before routing any requests.
#[cfg(unix)]
pub fn install_worker_routes(routes: std::collections::BTreeMap<SocketAddr, PathBuf>) {
    WORKERS
        .set(routes)
        .expect("worker routes already installed");
}

/// Pre-sets or caches built client TLS configuration for the current process.
pub fn set_default_client_tls_built(built: Option<BuiltClientTls>) {
    if let Ok(mut guard) = DEFAULT_CLIENT_TLS.write() {
        *guard = Some(built);
    }
}

/// Sets and caches default client TLS configuration from an existing [`crate::tls::ClientTlsConfig`].
pub fn set_default_client_tls(config: Option<crate::tls::ClientTlsConfig>) -> std::io::Result<()> {
    let built = match config {
        Some(cfg) => Some(cfg.build()?),
        None => None,
    };
    set_default_client_tls_built(built);
    Ok(())
}

/// Initializes and caches client TLS configuration from the process environment before credentials are scrubbed.
pub fn init_client_tls_from_env() -> std::io::Result<()> {
    let config = crate::tls::ClientTlsConfig::from_env()?;
    set_default_client_tls(config)
}

/// Returns the currently cached default client TLS configuration, if explicitly configured or cached.
pub fn default_client_tls_built() -> Option<Option<BuiltClientTls>> {
    DEFAULT_CLIENT_TLS
        .read()
        .ok()
        .and_then(|guard| guard.clone())
}

/// Clears the cached client TLS configuration (primarily for unit tests).
pub fn clear_client_tls_cache() {
    if let Ok(mut guard) = DEFAULT_CLIENT_TLS.write() {
        *guard = None;
    }
}

/// Connects to `addr`, negotiating TLS 1.3 / mTLS if configured in the environment,
/// and sending the cluster's auth token strictly inside the encrypted channel.
pub async fn connect_stream(addr: SocketAddr) -> std::io::Result<AnyStream> {
    let token = try_auth_token()?;
    connect_stream_with(addr, token.as_deref()).await
}

/// The wording of the local configuration error for a non-loopback gateway without mutual TLS.
/// Clients match it to tell a configuration failure from an unreachable gateway: it is never
/// retried on another node or route.
pub const LOCAL_TLS_CONFIG_MESSAGE: &str = "is not on loopback and no mutual TLS is configured";

/// Rejects a non-loopback `addr` unless the TLS mode is [`crate::tls::TlsMode::Mutual`].
///
/// Runs before any connection attempt. The message names the local settings that are missing,
/// so the failure points at configuration rather than at an unreachable gateway. Loopback
/// addresses (plain or SSH-tunnelled) are never rejected here.
pub(crate) fn require_remote_tls_mode(
    addr: SocketAddr,
    mode: crate::tls::TlsMode,
) -> std::io::Result<()> {
    if addr.ip().is_loopback() || mode == crate::tls::TlsMode::Mutual {
        return Ok(());
    }
    Err(std::io::Error::new(
        std::io::ErrorKind::PermissionDenied,
        format!(
            "remote gateway {addr} {LOCAL_TLS_CONFIG_MESSAGE} (PROD_CODE_TLS_MODE is {mode:?}): \
             set PROD_CODE_TLS_MODE=mutual with a client certificate (PROD_CODE_TLS_CERT and PROD_CODE_TLS_KEY), \
             or reach the gateway through a loopback SSH tunnel (for example ssh -L {port}:127.0.0.1:{port})",
            port = addr.port(),
        ),
    ))
}

/// Connects to `addr`, negotiating TLS 1.3 / mTLS using the provided client TLS configuration.
pub async fn connect_stream_with_client_config(
    addr: SocketAddr,
    token: Option<&str>,
    client_config: Option<BuiltClientTls>,
) -> std::io::Result<AnyStream> {
    #[cfg(unix)]
    if let Some(routes) = WORKERS.get() {
        let path = routes.get(&addr).ok_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "worker is not registered",
            )
        })?;
        let stream = connect_unix_with(path, token).await?;
        // The routing address names the node: that is what exec and pull record changes under.
        return Ok(AnyStream::Unix(stream).with_label(addr.to_string()));
    }
    let mode = crate::tls::TlsMode::from_env()?;
    require_remote_tls_mode(addr, mode)?;
    let configured_tls = match client_config {
        Some(c) => Some(c),
        None => {
            if let Some(cached) = default_client_tls_built() {
                cached
            } else if let Some(client_tls) = crate::tls::ClientTlsConfig::from_env()? {
                Some(client_tls.build()?)
            } else {
                None
            }
        }
    };

    if let Some((config, server_name)) = configured_tls {
        let tcp = connect_raw_tcp(addr).await?;
        // A peer that takes the socket and never finishes the handshake no longer holds the
        // caller forever.
        let mut tls = tokio::time::timeout(
            std::time::Duration::from_secs(8),
            crate::tls::upgrade_client_stream(tcp, config, server_name),
        )
        .await
        .map_err(|_| {
            std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                format!("TLS handshake with {addr} did not finish within 8 s"),
            )
        })??;
        if let Some(token) = token {
            let mut frame = bytes::BytesMut::new();
            crate::codec::ProdCodeCodec::new()
                .encode(WireMessage::Auth(AuthToken(token.to_string())), &mut frame)?;
            tls.write_all(&frame).await?;
            tls.flush().await?;
        }
        return Ok(AnyStream::TlsClient(tls));
    } else if mode.is_required() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::PermissionDenied,
            format!(
                "TLS is strictly required by PROD_CODE_TLS_MODE ({mode:?}), but no valid client TLS credentials/CA or pins are configured"
            ),
        ));
    }

    connect_raw_tcp_with(addr, token).await.map(AnyStream::Tcp)
}

/// Connects to `addr`, negotiating TLS 1.3 / mTLS with an optional explicit [`crate::tls::ClientTlsConfig`].
pub async fn connect_stream_with_tls(
    addr: SocketAddr,
    token: Option<&str>,
    client_tls: Option<&crate::tls::ClientTlsConfig>,
) -> std::io::Result<AnyStream> {
    let client_config = match client_tls {
        Some(cfg) => Some(cfg.clone().build()?),
        None => None,
    };
    connect_stream_with_client_config(addr, token, client_config).await
}

/// Connects to `addr`, negotiating TLS 1.3 / mTLS if configured, and transmitting `token` inside TLS.
pub async fn connect_stream_with(
    addr: SocketAddr,
    token: Option<&str>,
) -> std::io::Result<AnyStream> {
    connect_stream_with_client_config(addr, token, None).await
}

/// Connects to `addr`, [`tune`]s the connection, and sends `token` as its first frame when one is given.
pub async fn connect_with(addr: SocketAddr, token: Option<&str>) -> std::io::Result<AnyStream> {
    connect_stream_with(addr, token).await
}

/// Connects to `addr` using the default auth token and TLS 1.3 negotiation when configured.
pub async fn connect(addr: SocketAddr) -> std::io::Result<AnyStream> {
    connect_stream(addr).await
}

/// Connects to the Unix domain socket at `path` and opens it with the cluster's [`try_auth_token`].
#[cfg(unix)]
pub async fn connect_unix(path: impl AsRef<Path>) -> std::io::Result<tokio::net::UnixStream> {
    let token = try_auth_token()?;
    connect_unix_with(path, token.as_deref()).await
}

/// Connects to the Unix domain socket at `path` and sends `token` as its first frame when one is given.
#[cfg(unix)]
pub async fn connect_unix_with(
    path: impl AsRef<Path>,
    token: Option<&str>,
) -> std::io::Result<tokio::net::UnixStream> {
    let mut stream = tokio::net::UnixStream::connect(path).await?;
    if let Some(token) = token {
        let mut frame = bytes::BytesMut::new();
        crate::codec::ProdCodeCodec::new()
            .encode(WireMessage::Auth(AuthToken(token.to_string())), &mut frame)?;
        stream.write_all(&frame).await?;
    }
    Ok(stream)
}

/// Connects to the Windows named pipe at `path` and opens it with the cluster's [`try_auth_token`].
#[cfg(windows)]
pub async fn connect_named_pipe(
    path: impl AsRef<Path>,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    let token = try_auth_token()?;
    connect_named_pipe_with(path, token.as_deref()).await
}

/// Connects to the Windows named pipe at `path` and sends `token` as its first frame when one is given.
#[cfg(windows)]
pub async fn connect_named_pipe_with(
    path: impl AsRef<Path>,
    token: Option<&str>,
) -> std::io::Result<tokio::net::windows::named_pipe::NamedPipeClient> {
    let mut client = tokio::net::windows::named_pipe::ClientOptions::new().open(path.as_ref())?;
    if let Some(token) = token {
        let mut frame = bytes::BytesMut::new();
        crate::codec::ProdCodeCodec::new()
            .encode(WireMessage::Auth(AuthToken(token.to_string())), &mut frame)?;
        client.write_all(&frame).await?;
    }
    Ok(client)
}
