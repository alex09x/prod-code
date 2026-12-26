/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::net::SocketAddr;
use std::path::Path;
use std::time::Duration;

use anyhow::{Context, Result};

use super::discover::node_status;
use super::pick::pick_node_with;
use super::pin::{NodePolicy, PinMode};
use super::placement::placement_path;
use super::selection::{node_fits, supports_engine};

#[cfg(test)]
#[path = "routing_tests.rs"]
mod tests;

/// How long a node has to accept a TCP connection before it counts as down.
pub const PROBE_TIMEOUT: Duration = Duration::from_millis(1500);

/// The cluster a process may route a request to by the path it names, and the workspace name
/// placements are remembered under. Set once at startup; unset in tests and in library use,
/// where every request goes to the node it was given.
pub(crate) struct Routing {
    pub(crate) nodes: Vec<SocketAddr>,
    pub(crate) workspace: String,
    /// Where this workspace's work may run (#1793); unpinned by default.
    pub(crate) policy: NodePolicy,
}

pub(crate) static ROUTING: std::sync::OnceLock<Routing> = std::sync::OnceLock::new();

/// Lets requests that name a path be sent to a node that serves that path's engine (#125).
pub fn set_routing(nodes: Vec<SocketAddr>, workspace: String) {
    set_routing_with_policy(nodes, workspace, NodePolicy::default());
}

/// [`set_routing`] under a node policy: per-call routing, failover, rebalancing and commands of
/// this process stay where `policy` allows (#1793).
pub fn set_routing_with_policy(nodes: Vec<SocketAddr>, workspace: String, policy: NodePolicy) {
    let _ = ROUTING.set(Routing {
        nodes,
        workspace,
        policy,
    });
}

/// The known cluster nodes configured for this session, if any.
pub fn known_cluster_nodes() -> Option<Vec<SocketAddr>> {
    ROUTING.get().map(|r| r.nodes.clone())
}

/// The node for a request about `path` in the checkout at `root`: `default` when the path
/// belongs to the checkout's own project, otherwise a node that serves the engine of the
/// nested project the path is in (a SwiftPM package or Xcode project under a Rust repository
/// needs the macOS node). That placement is remembered under its own key, `<workspace>#swift`,
/// so it does not displace the checkout's. Without routing set, or with one node, `default`.
pub async fn route_for_path(
    default: SocketAddr,
    root: &Path,
    path: Option<&str>,
) -> Result<SocketAddr> {
    let (Some(routing), Some(path)) = (ROUTING.get(), path) else {
        return Ok(default);
    };
    route_with(routing, default, root, path, placement_path().as_deref()).await
}

/// [`route_for_path`] in `routing`'s cluster. A nested placement is remembered under the
/// checkout at `root`, the one being asked about, not the checkout this process started in:
/// an `also_in` root's nested project gets its own `<workspace>#<engine>` (#1424).
pub(crate) async fn route_with(
    routing: &Routing,
    default: SocketAddr,
    root: &Path,
    path: &str,
    placement_file: Option<&Path>,
) -> Result<SocketAddr> {
    // A strict pin keeps every call on its node: no probe that could fail once and move it
    // (#1793). A node that cannot serve the path says so itself. The pin is that of the
    // checkout asked about, which an MCP call may have selected.
    let policy = super::pin_scope::effective_policy(root, &routing.policy)?;
    if policy.mode == PinMode::Strict {
        policy.check(default, "this request")?;
        return Ok(default);
    }
    let workspace = placement_workspace(root);
    // On the heap: every tool call that names a path awaits this, and in a debug build the
    // extra layer of an inline future overflowed the stack of deep callers such as the Go
    // reorder tool.
    Box::pin(route_in(
        &routing.nodes,
        &workspace,
        default,
        root,
        path,
        placement_file,
    ))
    .await
}

/// The name placements of the checkout at `root` are remembered under: its origin repository's
/// for a worktree, as the CLI names the checkout it starts in.
pub(crate) fn placement_workspace(root: &Path) -> String {
    let identity = crate::sync::workspace_identity(root);
    identity.base.unwrap_or(identity.name)
}

/// The name under which the node that serves `engine` in the checkout at `root` is remembered.
/// The checkout's own engine, or none, stands for the checkout.
pub fn placement_name(root: &Path, engine: Option<&str>) -> String {
    let workspace = placement_workspace(root);
    match engine {
        Some(engine) if Some(engine) != crate::sync::expected_engine(root) => {
            format!("{workspace}#{engine}")
        }
        _ => workspace,
    }
}

/// The name under which the node of `path` in the checkout at `root` is remembered: a project
/// of another language inside the checkout has a node of its own (#125).
pub(crate) fn placement_key(root: &Path, path: &str) -> String {
    let workspace = placement_workspace(root);
    match nested_engine(root, path) {
        Some(engine) => format!("{workspace}#{engine}"),
        None => workspace,
    }
}

/// The node for a query about another whole checkout at `root`: the one its own workspace is
/// placed on, picked as the CLI picks it when started there, so that checkout's warm analyzer
/// answers instead of a cold copy on this checkout's node (#375). Without routing set, or for
/// this checkout itself, `default`.
pub async fn route_for_checkout(default: SocketAddr, root: &Path) -> Result<SocketAddr> {
    let Some(routing) = ROUTING.get() else {
        return Ok(default);
    };
    // That checkout's own pin decides, unless the command line pinned every checkout (#1793).
    let policy = super::pin_scope::effective_policy(root, &routing.policy)?;
    match policy.mode {
        PinMode::Strict => super::pin_scope::place_within(&policy, default),
        PinMode::Listed => {
            checkout_node_listed(&routing.nodes, &routing.workspace, default, root).await
        }
        PinMode::Auto => {
            checkout_node_in(
                &routing.nodes,
                &routing.workspace,
                default,
                root,
                placement_path().as_deref(),
            )
            .await
        }
    }
}

/// [`checkout_node_in`] among the gateways listed on the command line only.
async fn checkout_node_listed(
    nodes: &[SocketAddr],
    workspace: &str,
    default: SocketAddr,
    root: &Path,
) -> Result<SocketAddr> {
    let identity = crate::sync::workspace_identity(root);
    let name = identity.base.unwrap_or(identity.name);
    if name == workspace {
        return Ok(default);
    }
    let (_, engine) = crate::sync::engine_project(root, root);
    pick_node_with(nodes, &name, engine, None, placement_path().as_deref()).await
}

/// [`route_for_checkout`] over an explicit cluster, remembering placements in `placement_file`.
pub async fn checkout_node_in(
    nodes: &[SocketAddr],
    workspace: &str,
    default: SocketAddr,
    root: &Path,
    placement_file: Option<&Path>,
) -> Result<SocketAddr> {
    let identity = crate::sync::workspace_identity(root);
    let name = identity.base.unwrap_or(identity.name);
    if name == workspace {
        return Ok(default);
    }
    let (_, engine) = crate::sync::engine_project(root, root);
    let os = if engine == Some("go") {
        crate::sync::macos_only_cgo(root).map(|_| "macos")
    } else {
        None
    };
    pick_node_with(nodes, &name, engine, os, placement_file).await
}

/// [`route_for_path`] over an explicit cluster, remembering placements in `placement_file`.
pub async fn route_in(
    nodes: &[SocketAddr],
    workspace: &str,
    default: SocketAddr,
    root: &Path,
    path: &str,
    placement_file: Option<&Path>,
) -> Result<SocketAddr> {
    let engine = engine_for_path(root, path);
    let Some(engine) = engine else {
        return Ok(default);
    };
    let os = needed_os(root, path, engine);
    if node_fits(default, Some(engine), os).await {
        return Ok(default);
    }
    let key = format!("{workspace}#{engine}");
    pick_node_with(nodes, &key, Some(engine), os, placement_file)
        .await
        .map_err(|error| {
            if engine == "rust" {
                super::rust_unavailable::explain(error)
            } else {
                error
            }
        })
        .with_context(|| format!("`{path}` is in a {engine} project"))
}

/// The operating system that the project of `path` needs: macOS for a Go module with cgo code that
/// includes macOS headers. Only that project counts. A Rust root may contain unrelated Go
/// utilities, which must not constrain Rust requests.
pub(crate) fn needed_os(root: &Path, path: &str, engine: &str) -> Option<&'static str> {
    if engine != "go" {
        return None;
    }
    let hint = root.join(path);
    let project = hint
        .ancestors()
        .take_while(|dir| dir.starts_with(root))
        .find(|dir| dir.join("go.mod").is_file())
        .map(Path::to_path_buf)
        .or_else(|| {
            let (project, _) = crate::sync::engine_project(root, &hint);
            project.map(|project| root.join(project))
        });
    crate::sync::macos_only_cgo(project.as_deref().unwrap_or(root)).map(|_| "macos")
}

/// The engine of the nested project `path` is in, when that is not the checkout's own project:
/// `swift` for `swift/Sources/App/main.swift` under a Rust root. `None` for a path of the root
/// project.
pub fn nested_engine(root: &Path, path: &str) -> Option<&'static str> {
    let p = Path::new(path);
    let hint = if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    };
    match crate::sync::engine_project(root, &hint) {
        (Some(_), Some(engine)) => Some(engine),
        _ => None,
    }
}

/// The engine required by `path` under `root`: checks nested subprojects, path manifests,
/// file extensions, directory contents, and the root project's expected engine.
pub fn engine_for_path(root: &Path, path: &str) -> Option<&'static str> {
    if let Some(engine) = nested_engine(root, path) {
        return Some(engine);
    }
    let p = Path::new(path);
    let hint = if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    };
    if let (_, Some(engine)) = crate::verify::verify_project(root, Some(&hint)) {
        return Some(engine);
    }
    if let Some(engine) = crate::sync::engine_for_file(&hint) {
        return Some(engine);
    }
    let root_engine = crate::sync::expected_engine(root);
    if hint.is_dir()
        && let Ok(entries) = std::fs::read_dir(&hint)
    {
        let mut paths: Vec<std::path::PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_file())
            .collect();
        paths.sort();
        let mut fallback = None;
        for p in paths {
            if let Some(engine) = crate::sync::engine_for_file(&p)
                && !matches!(
                    engine,
                    "markdown" | "yaml" | "toml" | "json" | "html" | "css"
                )
            {
                if Some(engine) == root_engine {
                    return Some(engine);
                }
                if fallback.is_none() {
                    fallback = Some(engine);
                }
            }
        }
        if fallback.is_some() {
            return fallback;
        }
    }
    root_engine
}

/// Whether `node` lists `engine`.
pub async fn default_serves(node: SocketAddr, engine: &str) -> bool {
    node_status(node)
        .await
        .is_ok_and(|status| supports_engine(&status, engine))
}
