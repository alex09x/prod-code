/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

pub use crate::sync::file_write::write_synced_file;
use crate::*;

/// The path in the node's copy that a synced file `relative` is written to or deleted at. A path
/// that is absolute, climbs out, or passes through a link or a file is refused.
///
/// `deletes` marks the path of a deletion, whose last component may be a link: removing it
/// unlinks the link and leaves what it points to. A directory link that a later commit deleted
/// stayed on the node otherwise, and every sync of that checkout failed on it (#2106). A write
/// still never goes through a link, and no path passes through one.
pub async fn safe_sync_target(
    server_workspace: &Path,
    relative: &str,
    deletes: bool,
) -> std::io::Result<PathBuf> {
    let invalid_path = || {
        std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("unsafe sync path: {relative:?}"),
        )
    };
    let relative_path = Path::new(relative);
    if relative.is_empty() || relative.contains('\\') || relative_path.is_absolute() {
        return Err(invalid_path());
    }
    let components: Vec<&str> = relative.split('/').collect();
    if components
        .iter()
        .any(|component| component.is_empty() || *component == "." || *component == "..")
        || relative_path
            .components()
            .any(|component| !matches!(component, std::path::Component::Normal(_)))
    {
        return Err(invalid_path());
    }

    let mut current = server_workspace.to_path_buf();
    for (index, component) in components.iter().enumerate() {
        current.push(*component);
        match tokio::fs::symlink_metadata(&current).await {
            Ok(metadata) => {
                let last = index + 1 == components.len();
                if (metadata.file_type().is_symlink() && !(deletes && last))
                    || (!last && !metadata.is_dir())
                {
                    return Err(invalid_path());
                }
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => break,
            Err(error) => return Err(error),
        }
    }

    Ok(server_workspace.join(relative_path))
}

/// Removes `dir` and every parent left empty by that, up to but not including `root`: a directory
/// whose last file was deleted or moved away locally goes away on the copy too (#124). A
/// directory that still holds anything stops the climb.
pub fn prune_empty_parents(root: &std::path::Path, dir: Option<&std::path::Path>) {
    let mut dir = dir;
    while let Some(d) = dir {
        if d == root || !d.starts_with(root) || std::fs::remove_dir(d).is_err() {
            return;
        }
        dir = d.parent();
    }
}

/// Removes every directory under `dir` that holds no file, however deeply, except the per-node
/// caches: what an earlier deletion left behind before empty directories were pruned (#124).
/// Returns whether `dir` itself is now empty.
pub fn prune_empty_dirs(root: &std::path::Path, dir: &std::path::Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut empty = true;
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if path.is_dir() && !path.is_symlink() && !is_node_cache(&name) {
            if prune_empty_dirs(root, &path) {
                let _ = std::fs::remove_dir(&path);
            } else {
                empty = false;
            }
        } else {
            empty = false;
        }
    }
    empty && dir != root
}

/// Compares the workspace directory with the client's manifest: deletes files the client does
/// not have, and the directories that leaves empty, and returns `(missing, deleted)` where
/// `missing` are manifest paths the server lacks or holds with different content.
pub use super::manifest::{reconcile_manifest, reconcile_manifest_with_ownership};

/// A probe that takes this long is logged as a warning (#1155).
const SLOW_PROBE: std::time::Duration = std::time::Duration::from_secs(20);

/// Answers a manifest probe: seeds a fresh workspace from the origin repository's copy,
/// reconciles it with the client's manifest, and reports what the client must still upload.
pub async fn apply_sync_probe(
    storage_root: &std::path::Path,
    workspace_manager: &WorkspaceManager,
    req: SyncProbeRequest,
) -> SyncProbeResponse {
    let start = Instant::now();
    let target = workspace::server_workspace_path(
        storage_root,
        &req.client_workspace_root,
        req.base_workspace_name.as_deref(),
    );
    // The client sends only what this answer says is missing, so the copy must not be pruned until
    // it carries a fresh last-used marker. The copy it is seeded from stays until the base is
    // recorded below, which protects it from then on.
    let _in_use = workspace::WorkspaceUse::hold(&target);
    let _seed_in_use = req.seed_from.as_deref().map(|seed| {
        let seed = workspace::sanitize_identifier(seed.trim());
        workspace::WorkspaceUse::hold(&storage_root.join(seed))
    });
    let _sync_guard =
        crate::sync::lock_workspace_sync(&target, "probe", crate::sync::SYNC_LOCK_REPORT_EVERY)
            .await;
    let fresh = !target.exists()
        || std::fs::read_dir(&target)
            .map(|mut d| d.next().is_none())
            .unwrap_or(true);
    let mut seeded = false;
    if fresh && let Some(seed) = req.seed_from.as_deref() {
        let seed_dir = storage_root.join(workspace::sanitize_identifier(seed.trim()));
        if seed_dir.is_dir() && seed_dir != target {
            let (from, to) = (seed_dir.clone(), target.clone());
            let incoming = req.files.clone();
            match tokio::task::spawn_blocking(move || {
                let seed_manifest = super::manifest::load(&from);
                let files = copy_synced_sources(&from, &to, &seed_manifest)?;
                if !seed_manifest.is_empty()
                    && let Err(error) = super::manifest::save(&to, &seed_manifest)
                {
                    tracing::warn!(error = %error, "failed to copy client sync ownership from seed workspace");
                }
                if let Err(error) = crate::sync::config_meta::copy_workspace(&from, &to) {
                    tracing::warn!(error = %error, "failed to seed coordinated config metadata");
                }
                let started = Instant::now();
                let cache = seed_build_cache(&from, &to).unwrap_or_else(|e| {
                    tracing::warn!(error = %e, "seeding the build cache failed");
                    None
                });
                let cache_took = started.elapsed();
                let started = Instant::now();
                let packages = seed_dependency_trees(&from, &to, &incoming).unwrap_or_else(|e| {
                    tracing::warn!(error = %e, "seeding node_modules and virtual environments failed");
                    None
                });
                let packages_took = started.elapsed();
                let started = Instant::now();
                let cpp_cache = cpp_index::seed_cpp_worktree(&from, &to).unwrap_or_else(|e| {
                    tracing::warn!(error = %e, "seeding C/C++ clangd index and compilation database failed");
                    None
                });
                let cpp_took = started.elapsed();
                let started = Instant::now();
                let swift_cache = swift_cache::seed_swift_worktree(&from, &to).unwrap_or_else(|e| {
                    tracing::warn!(error = %e, "seeding Swift module cache and package checkouts failed");
                    None
                });
                let swift_took = started.elapsed();
                let started = Instant::now();
                let python_cache = python_cache::seed_python_worktree(&from, &to).unwrap_or_else(|e| {
                    tracing::warn!(error = %e, "seeding Python virtual-environment stub cache failed");
                    None
                });
                let python_took = started.elapsed();
                let started = Instant::now();
                let ts_cache = ts_cache::seed_typescript_worktree(&from, &to).unwrap_or_else(|e| {
                    tracing::warn!(error = %e, "seeding TypeScript type declaration cache and configuration failed");
                    None
                });
                let ts_took = started.elapsed();
                Ok::<_, std::io::Error>((
                    files,
                    cache,
                    cache_took,
                    packages,
                    packages_took,
                    cpp_cache,
                    cpp_took,
                    swift_cache,
                    swift_took,
                    python_cache,
                    python_took,
                    ts_cache,
                    ts_took,
                ))
            })
            .await
            {
                Ok(Ok((
                    files,
                    cache,
                    cache_took,
                    packages,
                    packages_took,
                    cpp_cache,
                    cpp_took,
                    swift_cache,
                    swift_took,
                    python_cache,
                    python_took,
                    ts_cache,
                    ts_took,
                ))) => {
                    seeded = true;
                    tracing::info!(
                        workspace = %target.display(),
                        seed = %seed_dir.display(),
                        files,
                        build_cache_mb = cache.map(|bytes| bytes / (1024 * 1024)),
                        build_cache_ms = cache_took.as_millis() as u64,
                        dependencies_mb = packages.map(|bytes| bytes / (1024 * 1024)),
                        dependencies_ms = packages_took.as_millis() as u64,
                        cpp_cache_mb = cpp_cache.map(|bytes| bytes / (1024 * 1024)),
                        cpp_cache_ms = cpp_took.as_millis() as u64,
                        swift_cache_mb = swift_cache.map(|bytes| bytes / (1024 * 1024)),
                        swift_cache_ms = swift_took.as_millis() as u64,
                        python_cache_kb = python_cache.map(|bytes| bytes / 1024),
                        python_cache_ms = python_took.as_millis() as u64,
                        ts_cache_kb = ts_cache.map(|bytes| bytes / 1024),
                        ts_cache_ms = ts_took.as_millis() as u64,
                        "🌱 [SEED] new worktree workspace seeded from origin copy"
                    );
                }
                Ok(Err(e)) => {
                    tracing::warn!(error = %e, seed = %seed_dir.display(), "seeding failed")
                }
                Err(e) => tracing::warn!(error = %e, "seeding task failed"),
            }
        }
    }
    let _ = std::fs::create_dir_all(&target);
    if let Some(base) = req.seed_from.as_deref() {
        workspace::base_link::record(&target, base);
    }

    let root = target.clone();
    let stamps = req.files;
    let config_stamps: Vec<FileStamp> = stamps
        .iter()
        .filter(|stamp| {
            matches!(
                stamp.relative_path.as_str(),
                "tsconfig.json" | "jsconfig.json"
            )
        })
        .cloned()
        .collect();
    let manifest_len = stamps.len();
    let every_path: Vec<String> = stamps.iter().map(|s| s.relative_path.clone()).collect();
    let (mut missing, deleted) = tokio::task::spawn_blocking(move || {
        let previously_managed = super::manifest::load(&root);
        let reconciled = reconcile_manifest_with_ownership(&root, &stamps, &previously_managed);
        let current_manifest = stamps
            .iter()
            .map(|stamp| stamp.relative_path.clone())
            .collect();
        if let Err(error) = super::manifest::save(&root, &current_manifest) {
            tracing::warn!(error = %error, "failed to persist client sync manifest");
        }
        workspace::forget_stale_paths(&root);
        reconciled
    })
    .await
    .unwrap_or_else(|error| {
        // Reconciliation stopped partway: "nothing missing" would leave the copy stale, so the
        // client is asked for every file instead.
        tracing::error!(%error, "sync reconciliation failed; asking for every file");
        (every_path, Vec::new())
    });

    // Coordinate typeRoots only after the client manifest has been reconciled, so this
    // server-side config change cannot make a matching client file appear missing. The writer
    // records the client and coordinated hashes together so later probes can recognize this copy.
    for stamp in config_stamps {
        if missing.contains(&stamp.relative_path) {
            continue;
        }
        let config_path = target.join(&stamp.relative_path);
        let Ok(content) = tokio::fs::read(&config_path).await else {
            continue;
        };
        if content.len() as u64 != stamp.size || content_hash(&content) != stamp.hash {
            continue;
        }
        // Writing the same text again would change the file's time, and the next session would
        // take that for an edited project and restart the language server (#2403).
        if crate::ts_cache::seed::coordinate_tsconfig_content(&content).is_none() {
            continue;
        }
        if let Err(error) = crate::sync::file_write::write_synced_file_for_workspace(
            &target,
            &config_path,
            &content,
            false,
        )
        .await
        {
            tracing::warn!(error = %error, path = %config_path.display(), "failed to coordinate TypeScript config after manifest reconciliation");
            missing.push(stamp.relative_path);
        }
    }
    missing.sort();
    missing.dedup();
    if !fresh || seeded || missing.is_empty() {
        workspace::touch_last_used(&target);
    }

    if !deleted.is_empty() {
        let changes: Vec<_> = deleted
            .iter()
            .map(|rel| (target.join(rel), crate::workspace::WatchedChange::Deleted))
            .collect();
        for ws in workspace_manager.loaded_under(&target).await {
            ws.notify_watched_files(&changes).await;
        }
        workspace_manager.editor_servers.notify(&changes).await;
    }

    // The client gives a probe 30 s; one this slow (a large seed) is close to failing there.
    if start.elapsed() >= SLOW_PROBE {
        tracing::warn!(
            workspace = %target.display(),
            seeded,
            duration_ms = start.elapsed().as_millis() as u64,
            "🔎 [PROBE] slow manifest probe: the client stops waiting after 30 s"
        );
    }
    tracing::info!(
        workspace = %target.display(),
        manifest = manifest_len,
        missing = missing.len(),
        deleted = deleted.len(),
        seeded,
        duration_ms = %format!("{}ms", start.elapsed().as_millis()),
        "🔎 [PROBE] manifest reconciled"
    );

    SyncProbeResponse {
        server_workspace_root: target.to_string_lossy().to_string(),
        seeded,
        files_deleted: deleted.len(),
        missing,
    }
}
