/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A call that names a file of a worktree inside the opened checkout runs in that worktree, as
//! if `workspace` had named it (#2402). The opened checkout's analyzer never receives the
//! files of such a worktree: it answered from one open file, so references and callers were
//! missing and a rename changed the declaration alone.

use super::super::compile_gate::resolve_file_path;
use super::super::schemas::WORKSPACE_SELECTABLE_MUTATIONS;
use crate::sync::nested_worktree;
use anyhow::{Result, bail};
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The arguments that hold a file. `package` and `crate` can hold a name.
const FILE_KEYS: [&str; 3] = ["path", "file_path", "file"];

/// Tools that ask an analyzer about the file their path names, or change it. `code_grep` and
/// `code_outline` read the named files whatever checkout is opened, and `code_test`,
/// `code_exec`, `code_diagnostics` and `code_validate_edit` infer their checkout themselves.
fn follows_path(tool: &str) -> bool {
    matches!(
        tool,
        "code_definition"
            | "code_references"
            | "code_callers"
            | "code_callees"
            | "code_hover"
            | "code_implementations"
            | "code_supertypes"
            | "code_type_at"
            | "code_symbols"
            | "code_assists"
            | "code_slice"
            | "code_propose_expression"
    ) || WORKSPACE_SELECTABLE_MUTATIONS.contains(&tool)
}

/// The nested worktree the call's file is in. Paths that were relative to the checkout at
/// `opened` are rewritten to name the same files from that worktree.
pub(super) fn select(opened: &Path, tool: &str, args: &mut Value) -> Result<Option<PathBuf>> {
    let several_repositories = args
        .get("repos")
        .and_then(Value::as_array)
        .is_some_and(|repos| !repos.is_empty());
    if !follows_path(tool) || several_repositories {
        return Ok(None);
    }
    let Some((key, raw)) = FILE_KEYS.iter().find_map(|key| {
        let raw = args.get(*key)?.as_str()?.trim();
        (!raw.is_empty()).then(|| (*key, raw.to_string()))
    }) else {
        return Ok(None);
    };
    let Some(worktree) = nested_worktree(opened, &resolve_file_path(opened, &raw)) else {
        return Ok(None);
    };
    if let Some(path) = rebase(opened, &worktree, &raw) {
        args[key] = path.into();
    }
    if matches!(tool, "code_move" | "code_move_module")
        && let Some(to) = args.get("to").and_then(Value::as_str).map(str::to_string)
    {
        let Some(path) = rebase(opened, &worktree, to.trim()) else {
            bail!(
                "`to` ({to}) is outside the worktree {worktree} that `{key}` is in, and a move \
                 stays in one checkout. Give the destination as an absolute path in that \
                 worktree, or pass `workspace: \"{worktree}\"` and a path relative to it",
                worktree = worktree.display()
            );
        };
        args["to"] = path.into();
    }
    if let Some(others) = args.get_mut("also_in").and_then(Value::as_array_mut) {
        for other in others {
            if let Some(dir) = other.as_str().filter(|dir| Path::new(dir).is_relative()) {
                *other = opened.join(dir).to_string_lossy().into_owned().into();
            }
        }
    }
    Ok(Some(worktree))
}

/// `raw`, a path as the caller wrote it, for a call that runs in `worktree`: an absolute path
/// stays as it is and a relative one is made relative to the worktree. `None` when it names a
/// place outside the worktree. The last components need not exist yet.
fn rebase(opened: &Path, worktree: &Path, raw: &str) -> Option<String> {
    let named = opened.join(raw);
    let existing = named.ancestors().find(|dir| dir.exists())?;
    if nested_worktree(opened, existing).as_deref() != Some(worktree) {
        return None;
    }
    if Path::new(raw).is_absolute() {
        return Some(raw.to_string());
    }
    let mut real = std::fs::canonicalize(existing).ok()?;
    // Component by component: joining an empty rest would end a file's path with a slash.
    real.extend(named.strip_prefix(existing).ok()?);
    let inside = real.strip_prefix(worktree).ok()?;
    if inside.as_os_str().is_empty() {
        return Some(".".to_string());
    }
    Some(inside.to_string_lossy().into_owned())
}

/// What the caller is told when the path moved the call from the checkout at `opened` to
/// `selected`: relative paths in the answer are the worktree's, and the opened checkout often
/// has a file with the same one. `chosen` when the call named its `workspace` itself.
pub fn worktree_note(opened: &Path, selected: &Path, tool: &str, chosen: bool) -> Option<String> {
    let opened = std::fs::canonicalize(opened).unwrap_or_else(|_| opened.to_path_buf());
    let inside = selected.strip_prefix(&opened).ok()?;
    // The short form of `code_workflow` takes a path too, and selects as `code_definition`.
    let follows = follows_path(tool) || tool == "code_workflow";
    if chosen || !follows || inside.as_os_str().is_empty() {
        return None;
    }
    Some(format!(
        "(answered in the Git worktree {}, which the given path is in; relative paths in the \
         answer start there)",
        inside.display()
    ))
}

#[cfg(test)]
#[path = "nested_tests.rs"]
mod tests;
