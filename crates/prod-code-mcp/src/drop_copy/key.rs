/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Which node copy a drop names: a copy key as given, or the key of a checkout path, also when
//! the path no longer exists.

use anyhow::{Result, bail};
use std::path::{Component, Path, PathBuf};

/// What a drop was pointed at.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DropTarget {
    /// A copy name (`<folder>--<8 hex>`), used as it is.
    Key(String),
    /// A checkout path; it may no longer exist.
    Path(PathBuf),
}

/// Exact main and worktree keys both end in eight lowercase hex digits.
pub fn is_copy_key(text: &str) -> bool {
    let Some((folder, hash)) = text.rsplit_once("--") else {
        return false;
    };
    let hash = hash.strip_prefix("wt-").unwrap_or(hash);
    !folder.is_empty()
        && folder != "."
        && folder != ".."
        && !text.contains(['/', '\\', '\0'])
        && hash.len() == 8
        && hash
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// The key a drop sends for `target`; relative paths are taken against `cwd`.
///
/// A path that exists goes through [`crate::sync::workspace_identity`], like the sync that made
/// the copy. One that does not is named from its nearest existing ancestor's canonical path plus
/// the components below it, so a deleted checkout reached through a symlinked prefix still gets
/// the name the live one had.
pub fn resolve_key(target: &DropTarget, cwd: &Path) -> Result<String> {
    match target {
        DropTarget::Key(key) if is_copy_key(key) => Ok(key.clone()),
        DropTarget::Key(key) => bail!(
            "`{key}` is not a copy key (`<folder>--<8 hex digits>` or `<repo>--wt-<8 hex digits>`, as `prod-code cluster` or \
             the node's storage lists it); pass an existing checkout path or such a key"
        ),
        DropTarget::Path(path) => {
            let absolute = if path.is_absolute() {
                path.clone()
            } else {
                cwd.join(path)
            };
            if absolute.exists() {
                let identity = crate::sync::workspace_identity(&absolute);
                if identity.base.is_some() {
                    bail!(
                        "{} is a live git worktree. To drop its mirror explicitly, pass the key {}",
                        absolute.display(),
                        identity.name
                    );
                }
                return Ok(identity.name);
            }
            Ok(key_for_deleted_path(&absolute))
        }
    }
}

/// Prefer the successful sync receipt when Git metadata has disappeared.
pub fn key_for_deleted_path(path: &Path) -> String {
    let canonical = canonical_even_if_missing(path);
    crate::sync::receipt::remembered(&canonical)
        .unwrap_or_else(|| crate::sync::cache::plain_checkout_name(&canonical))
}

/// The canonical form of `path` as `canonicalize` would give it were it there: components are
/// walked from the root, a symlink is resolved where it stands, and `..` then steps up from the
/// resolved directory (not from the spelled-out one). Below the first missing component the
/// rest is kept as written, `..` folded lexically.
fn canonical_even_if_missing(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    let mut missing = false;
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(component);
                }
            }
            Component::Normal(name) if !missing => {
                out.push(name);
                match std::fs::canonicalize(&out) {
                    Ok(resolved) => out = resolved,
                    Err(_) => missing = true,
                }
            }
            other => out.push(other),
        }
    }
    out
}
