/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use crate::*;

/// Puts the user's toolchain directories (`~/.cargo/bin`, `~/go/bin`) first on PATH so remote
/// commands, rust-analyzer's `cargo metadata` and the gopls engine use the toolchains the
/// workspaces were built with, not a distro/snap binary a systemd user session resolves first.
/// The engines this host can actually serve: Rust is in-process, the others need their
/// language server on PATH. Clients place a workspace only on a node that lists its engine.
/// How long a probe for installed engines is reused. Engines appear when somebody installs
/// one, which is rare; the probe costs a `npm root -g` and half a dozen `which` calls, which
/// is 200 ms and more, and it used to run on every status, gossip and placement request.
pub(crate) const ENGINE_CACHE_TTL: std::time::Duration = std::time::Duration::from_secs(300);

/// The probe's answer and the moment it stops being used. An expiry rather than the time of
/// the probe, so that a test can seed an entry that is already stale without subtracting from
/// a monotonic clock.
pub(crate) type EngineCache = std::sync::RwLock<Option<(Instant, Vec<String>)>>;

fn engine_cache() -> &'static EngineCache {
    static CACHE: std::sync::OnceLock<EngineCache> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::RwLock::new(None))
}

/// [`available_engines`], answered from the last probe until it expires. Everything that
/// serves a request asks through here; the probe itself runs at startup and on the janitor's
/// tick, off the request path.
pub fn cached_available_engines() -> Vec<String> {
    cached_in(engine_cache())
}

/// [`cached_available_engines`] over `cache`: the process's own, or a test's, which then
/// cannot race the status requests of other tests for the shared one (#1487).
pub(crate) fn cached_in(cache: &EngineCache) -> Vec<String> {
    if let Ok(entry) = cache.read()
        && let Some((expires_at, engines)) = entry.as_ref()
        && Instant::now() < *expires_at
    {
        return engines.clone();
    }
    refresh_in(cache)
}

/// Probes for installed engines and stores the answer. Blocking: call it from a place that
/// is allowed to block, never from a request handler.
pub fn refresh_available_engines() -> Vec<String> {
    refresh_in(engine_cache())
}

fn refresh_in(cache: &EngineCache) -> Vec<String> {
    let engines = available_engines();
    store_in(cache, Instant::now() + ENGINE_CACHE_TTL, engines.clone());
    engines
}

pub(crate) fn store_in(cache: &EngineCache, expires_at: Instant, engines: Vec<String>) {
    if let Ok(mut entry) = cache.write() {
        *entry = Some((expires_at, engines));
    }
}

/// The Rust entry of the engine list. Peers read only its first word; the rest tells a person
/// which server answers Rust: `status` said `ra_ap_ide` on nodes that ran ridx.
fn rust_engine_label(server: prod_code_engine_generic::RustServer) -> &'static str {
    match server {
        prod_code_engine_generic::RustServer::Ridx => "rust (ridx)",
        prod_code_engine_generic::RustServer::RustAnalyzer => "rust (ra_ap_ide)",
    }
}

#[cfg(test)]
#[test]
fn the_rust_label_names_the_configured_server_and_keeps_the_engine_word() {
    use prod_code_engine_generic::RustServer;
    assert_eq!(rust_engine_label(RustServer::Ridx), "rust (ridx)");
    assert_eq!(
        rust_engine_label(RustServer::RustAnalyzer),
        "rust (ra_ap_ide)"
    );
    for server in [RustServer::Ridx, RustServer::RustAnalyzer] {
        assert_eq!(rust_engine_label(server).split(' ').next(), Some("rust"));
    }
}

pub(crate) fn available_engines() -> Vec<String> {
    available_engines_for(
        prod_code_engine_generic::RustServer::configured(),
        prod_code_engine_generic::ridx_binary().as_deref(),
    )
}

/// [`available_engines`] for a configured Rust `server` and the `ridx` this node resolves
/// (`None`: nowhere). A node that cannot start its Rust server leaves Rust out, so peers
/// place it elsewhere.
fn available_engines_for(
    server: prod_code_engine_generic::RustServer,
    ridx: Option<&std::path::Path>,
) -> Vec<String> {
    let mut engines = Vec::new();
    if server.launchable_with(ridx) {
        engines.push(rust_engine_label(server).to_string());
    }
    // gopls is useless without the go tool it drives ("no views" for every file).
    if prod_code_engine_generic::which_bin("gopls").is_ok()
        && prod_code_engine_generic::which_bin("go").is_ok()
    {
        engines.push("go (gopls)".to_string());
    }
    for engine in [
        "cpp",
        "swift",
        "python",
        "typescript",
        "java",
        "kotlin",
        "csharp",
        "php",
        "ruby",
        "dart",
        "zig",
        "elixir",
        "scala",
        "lua",
        "haskell",
        "ocaml",
        "clojure",
        "julia",
        "shell",
        "r",
        "erlang",
        "fsharp",
        "perl",
        "solidity",
        "nim",
        "d",
        "fortran",
        "sql",
        "graphql",
        "protobuf",
        "crystal",
        "groovy",
        "ada",
        "v",
        "racket",
        "terraform",
        "nix",
        "markdown",
        "yaml",
        "toml",
        "json",
        "html",
        "css",
        "dockerfile",
        "svelte",
        "vue",
        "assembly",
    ] {
        if let Some(server) = prod_code_engine_generic::GenericLspConfig::installed_server(engine) {
            engines.push(format!("{engine} ({server})"));
        }
    }
    engines.push("generic-lsp".to_string());
    engines
}

#[cfg(test)]
#[test]
fn a_node_without_a_launchable_ridx_does_not_list_rust() {
    use prod_code_engine_generic::RustServer;
    let rust = |engines: &[String]| engines.iter().any(|e| e.split(' ').next() == Some("rust"));
    let found = std::path::Path::new("/x/ridx");
    assert!(!rust(&available_engines_for(RustServer::Ridx, None)));
    assert!(
        available_engines_for(RustServer::Ridx, Some(found)).contains(&"rust (ridx)".to_string())
    );
    assert!(
        available_engines_for(RustServer::RustAnalyzer, None)
            .contains(&"rust (ra_ap_ide)".to_string())
    );
}

#[cfg(test)]
#[test]
fn a_status_without_rust_is_not_chosen_for_rust_while_another_node_lists_it() {
    use crate::gossip::cluster_supports_engine;
    use prod_code_engine_generic::RustServer;
    let status = |engines: Vec<String>| prod_code_protocol::StatusResponse {
        detected_engines: engines,
        ..Default::default()
    };
    let broken = status(available_engines_for(RustServer::Ridx, None));
    let healthy = status(available_engines_for(
        RustServer::Ridx,
        Some(std::path::Path::new("/x/ridx")),
    ));
    let nodes = [("broken", &broken), ("healthy", &healthy)];
    let chosen: Vec<_> = nodes
        .iter()
        .filter(|(_, s)| cluster_supports_engine(s, "rust"))
        .map(|(n, _)| *n)
        .collect();
    assert_eq!(chosen, ["healthy"]);
}

pub fn prefer_rustup_toolchain() {
    let Some(home) = std::env::var_os("HOME") else {
        return;
    };
    let home = PathBuf::from(home);
    let preferred: Vec<PathBuf> = [
        ".cargo/bin",
        "go/bin",
        ".local/go/bin",
        ".local/bin",
        ".npm-global/bin",
        ".bun/bin",
    ]
    .iter()
    .map(|rel| home.join(rel))
    .filter(|dir| dir.is_dir())
    .collect();
    if preferred.is_empty() {
        return;
    }
    let current = std::env::var_os("PATH").unwrap_or_default();
    let mut paths: Vec<PathBuf> = std::env::split_paths(&current)
        .filter(|p| !preferred.contains(p))
        .collect();
    for dir in preferred.iter().rev() {
        paths.insert(0, dir.clone());
    }
    if let Ok(joined) = std::env::join_paths(paths) {
        // SAFETY: called once at startup before any other thread exists.
        unsafe { std::env::set_var("PATH", joined) };
        tracing::info!(dirs = ?preferred, "user toolchain directories put first on PATH");
    }
}
