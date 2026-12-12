/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Wire framing, codecs, and transport types for prod-code Remote Code Intelligence.

pub mod codec;
pub mod discovery;
pub mod disk_guard;
pub mod dns;
pub mod messages;
pub mod negotiation;
pub mod path;
pub mod readiness;
pub mod source_roots;
pub mod tls;
pub mod transport;

pub use codec::ProdCodeCodec;
pub use disk_guard::with_guidance as disk_hint;
pub use messages::{
    ANALYZER_PANIC_CODE, ARTIFACT_LIST_LIMIT, ArtifactEntry, ArtifactListing, AuthToken,
    ClientCapabilities, ClusterResponse, DenseStatus, DropOutcome, DropWorkspaceRequest,
    DropWorkspaceResponse, EngineToolchainInfo, ExecChanges, ExecChunk, ExecExit, ExecMetric,
    ExecRequest, ExecUsage, FileDelta, FileStamp, ForgetPeerRequest, ForgetPeerResponse,
    HandshakeRequest, HandshakeResponse, HostResources, HostSnapshot, IndexPhase,
    LoadedWorkspaceInfo, MEMORY_PRESSURE_USED, MetricsRequest, MetricsResponse, NodeGossip,
    NodePinRequest, NodePinResponse, OperationMetric, PROTOCOL_VERSION, PULL_CHUNK_BYTES,
    PURPOSE_EDITOR, PURPOSE_VALIDATION, PeerInfo, PlaceRequest, PlaceResponse, PullFileRequest,
    PullFileResponse, QueryMetric, ReadFileRequest, ReadFileResponse, RemoteExecCommand,
    RemoteExecDiagnostic, RemoteExecFormat, RemoteExecLanguage, RemoteExecRequest,
    RemoteExecResult, RemoteExecSpan, RemoteExecStream, RemoteExecTestEvent, RunningCommand,
    STORAGE_PRESSURE_FREE, SearchHit, SearchRequest, SearchResponse, ServerCapabilities,
    ShadowHypothesis, ShadowHypothesisResult, ShadowRunRequest, ShadowRunResponse, StatusResponse,
    SyncProbeRequest, SyncProbeResponse, SyncRequest, SyncResponse, TelemetryRecord,
    ToolchainInventory, ToolchainVersion, WireMessage, WorkspaceIndex, client_host, content_hash,
    detect_client_agent, parse_cargo_json_event, parse_go_test_json_event, platform,
};
pub use negotiation::{
    ProtocolNegotiationError, SUPPORTED_PROTOCOL_VERSIONS, default_server_capabilities,
    negotiate_capabilities, negotiate_protocol_version, supported_protocol_versions,
    validate_selected_protocol_version,
};
pub use path::PathTranslator;
pub use tls::{
    ClientTlsConfig, DEFAULT_TLS_SERVER_NAME, ServerTlsConfig, TLS_CA_ENV, TLS_CERT_ENV,
    TLS_ENV_VARS, TLS_KEY_ENV, TLS_MODE_ENV, TLS_PIN_ENV, TLS_SERVER_NAME_ENV, TlsMode,
    cert_sha256_fingerprint, parse_pins,
};
pub use transport::{
    AnyStream, ScrubSecrets, auth_token, clear_client_tls_cache, connect, connect_stream,
    connect_stream_with, connect_stream_with_client_config, connect_stream_with_tls, connect_with,
    default_client_tls_built, init_client_tls_from_env, set_default_client_tls,
    set_default_client_tls_built, try_auth_token,
};
#[cfg(unix)]
pub use transport::{connect_unix, connect_unix_with};

pub const DEFAULT_PORT: u16 = 9400;

/// A workspace was unloaded after its project model changed; reconnect before the next request.
pub const WORKSPACE_MODEL_CHANGED_REASON: &str = "workspace project model changed; reconnect";

/// The short git commit hash prod-code was built from, or "unknown".
pub fn git_commit() -> &'static str {
    option_env!("PROD_CODE_GIT_COMMIT").unwrap_or("unknown")
}
