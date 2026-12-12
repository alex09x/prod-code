/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The node a query about a file is asked on: the one the checkout last used, when the policy
//! allows it and it still serves the file's engine, and the default node otherwise.

use anyhow::Result;
use std::net::SocketAddr;
use std::path::Path;

use crate::sync::engine_project;

/// The node to ask about `file` in the checkout at `root`, given the `remote` the caller was
/// pointed at. A remembered node that no longer serves the engine is forgotten.
pub(super) async fn target_remote(
    placement: &crate::cluster::PlacementStore,
    remote: SocketAddr,
    root: &Path,
    file: &Path,
) -> Result<SocketAddr> {
    let mut target_remote = remote;
    let ws_identity = crate::sync::workspace_identity(root);
    let (_, mut file_engine) = engine_project(root, file);
    if let Some(own) = crate::sync::engine_for_file(file)
        && file_engine == crate::sync::expected_engine(root)
        && Some(own) != file_engine
    {
        file_engine = Some(own);
    }
    let root_engine = crate::sync::expected_engine(root);
    let belongs_to_root_engine =
        root_engine.is_none() || file_engine.is_none() || file_engine == root_engine;
    let ws_name = ws_identity.base.as_deref().unwrap_or(&ws_identity.name);
    let engine_key = file_engine.map(|eng| format!("{ws_name}#{eng}"));
    let policy = crate::cluster::policy_for_root(root)?;
    if let Some(ref key) = engine_key
        && let Some(remembered) = placement.remembered(key)
        && policy.allows(remembered)
    {
        let valid = match file_engine {
            Some(eng) => crate::cluster::default_serves(remembered, eng).await,
            None => crate::cluster::is_alive(remembered).await,
        };
        if valid {
            target_remote = remembered;
        } else {
            placement.forget(key);
        }
    } else if belongs_to_root_engine
        && let Some(remembered) = placement.remembered(ws_name)
        && policy.allows(remembered)
    {
        let valid = match file_engine {
            Some(eng) => crate::cluster::default_serves(remembered, eng).await,
            None => crate::cluster::is_alive(remembered).await,
        };
        if valid {
            target_remote = remembered;
        }
    }
    Ok(target_remote)
}
