/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `prod-code drop`: hands back the copy a checkout has on every node. It runs before any
//! placement, sync or handshake for the checkout, so it works when the folder is already gone.

use anyhow::{Result, bail};
use prod_code_mcp::drop_copy::{
    DropTarget, REPLY_TIMEOUT, drop_everywhere, is_copy_key, resolve_key,
};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

/// The target the command line names; with neither a key nor a path, the current checkout.
pub fn target_of(
    target: Option<&str>,
    path: Option<&Path>,
    cwd_root: Option<&Path>,
) -> Result<DropTarget> {
    match (target, path) {
        (Some(text), _) if is_copy_key(text) => Ok(DropTarget::Key(text.to_string())),
        (Some(text), _) if Path::new(text).exists() => Ok(DropTarget::Path(PathBuf::from(text))),
        (Some(text), _) => bail!(
            "`{text}` is neither an existing checkout path nor a copy key \
             (`<folder>--<8 hex digits>`); pass one of the two, or `--path` for a deleted checkout"
        ),
        (None, Some(path)) => Ok(DropTarget::Path(path.to_path_buf())),
        (None, None) => match cwd_root {
            Some(root) => Ok(DropTarget::Path(root.to_path_buf())),
            None => bail!(
                "this folder is not a checkout: pass `--path PATH` or a copy key \
                 (`<folder>--<8 hex digits>`)"
            ),
        },
    }
}

/// The seeds a drop starts from: those of the run, and for a pinned checkout (`pinned_remote` is
/// the configured remote list) the seeds the pin left out, so the pin does not narrow the drop.
pub fn drop_seeds(seeds: &[SocketAddr], pinned_remote: Option<&str>) -> Vec<SocketAddr> {
    let mut all = seeds.to_vec();
    if let Some(spec) = pinned_remote {
        let listed = prod_code_mcp::cluster::parse_remotes(spec).unwrap_or_default();
        all.extend(listed.into_iter().filter(|node| !seeds.contains(node)));
    }
    all
}

/// Drops the copy `target` names on every node of the cluster `seeds` belong to, and prints one
/// line per node. A pinned checkout still reaches every node: the pin limits where work runs,
/// not where its copy is removed, so the seeds the pin left out are added by the caller.
/// The cluster is learned from the seeds however they were given, typed with `--remote` or
/// configured: a node only a seed's gossip names holds copies too, and one that is not asked
/// keeps its copy. Exits with status 1 when a node was busy or failed, or no node could be
/// reached.
pub async fn run_drop(
    target: Option<&str>,
    path: Option<&Path>,
    wait_secs: u64,
    seeds: &[SocketAddr],
    cwd_root: Option<&Path>,
) -> Result<()> {
    // The key is settled before the network is touched.
    let target = target_of(target, path, cwd_root)?;
    let cwd = std::env::current_dir().unwrap_or_default();
    let key = resolve_key(&target, &cwd)?;
    let nodes = prod_code_mcp::cluster::discover_nodes(seeds).await;
    let report = drop_everywhere(&nodes, &key, wait_secs, REPLY_TIMEOUT).await;
    print!("{}", report.render());
    if report.failed() {
        std::process::exit(1);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_is_taken_as_given_and_a_stranger_is_refused_naming_both_forms() {
        let key = target_of(Some("app--0123abcd"), None, None).unwrap();
        assert_eq!(key, DropTarget::Key("app--0123abcd".into()));
        let error = target_of(Some("no-such-thing"), None, None).unwrap_err();
        let text = format!("{error:#}");
        assert!(text.contains("existing checkout path"), "{text}");
        assert!(text.contains("copy key"), "{text}");
        assert!(target_of(None, None, None).is_err());
    }
}
