/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::super::compile_gate::resolve_file_path;
use super::super::schemas::{
    WORKSPACE_SELECTABLE, WORKSPACE_SELECTABLE_MUTATIONS, is_workspace_selectable,
};
use super::confinement::validate_workspace_paths;
use anyhow::{Context, Result, bail, ensure};
use std::path::{Component, Path, PathBuf};
use std::process::Command;

pub(crate) const PATH_HINT_KEYS: &[&str] = &["path", "file_path", "file", "package", "crate"];

#[cfg(test)]
mod navigation_tests;

/// The checkout an MCP or CLI call runs in, selected before it is dispatched. `code_workflow`
/// selects as `code_definition` does, but the default time limit of such a lookup is no field of
/// its plan, which refused every short form in a TypeScript project for it (#2404).
pub fn select_checkout(
    configured_root: &Path,
    tool_name: &str,
    args: &mut serde_json::Value,
) -> Result<PathBuf> {
    if tool_name != "code_workflow" {
        return resolve_workspace_root(configured_root, tool_name, args);
    }
    let limited = args.get("budget_ms").is_some();
    let selected = resolve_workspace_root(configured_root, "code_definition", args)?;
    if !limited && let Some(plan) = args.as_object_mut() {
        plan.remove("budget_ms");
    }
    Ok(selected)
}

pub fn resolve_workspace_root(
    configured_root: &Path,
    tool_name: &str,
    args: &mut serde_json::Value,
) -> Result<PathBuf> {
    let supported = is_workspace_selectable(tool_name);
    let explicit = match args.get("workspace") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::Bool(_)) if tool_name == "code_coverage" => None,
        Some(value) => {
            ensure!(
                supported,
                "workspace is supported only by {}, {}",
                WORKSPACE_SELECTABLE.join(", "),
                WORKSPACE_SELECTABLE_MUTATIONS.join(", ")
            );
            Some(
                value
                    .as_str()
                    .context("workspace must be an absolute path to a worktree")?
                    .to_string(),
            )
        }
    };
    let configured = std::fs::canonicalize(configured_root)
        .with_context(|| "configured workspace root cannot be read")?;
    if tool_name == "code_source"
        && let Some(raw) = args.get("path").and_then(|value| value.as_str())
        && raw.starts_with("file:")
    {
        args["path"] = crate::remote_fs::uri_to_path(raw).into();
    }
    let has_explicit_workspace = explicit.is_some();
    let hint = implicit_workspace_hint(tool_name, args);
    let selected = if let Some(raw) = explicit {
        explicit_workspace_root(&configured, &raw)?
    } else if tool_name == "code_source" {
        source_workspace_root(&configured, args.get("path").and_then(|v| v.as_str()))?
    } else if let Some((_, raw)) = &hint {
        infer_workspace_from_hint(&configured, raw)?
    } else {
        super::nested::select(&configured, tool_name, args)?.unwrap_or_else(|| configured.clone())
    };
    let rewritten_hint = if !has_explicit_workspace
        && selected != configured
        && let Some((key, raw)) = hint.as_ref()
        && !Path::new(raw).is_absolute()
    {
        let resolved = resolve_file_path(&configured, raw);
        if let Ok(path) = std::fs::canonicalize(resolved)
            && let Ok(relative) = path.strip_prefix(&selected)
        {
            Some((key.clone(), relative.to_string_lossy().into_owned()))
        } else {
            None
        }
    } else {
        None
    };
    if let Some((key, path)) = rewritten_hint
        && let Some(object) = args.as_object_mut()
    {
        object.insert(key, serde_json::Value::String(path));
    }
    validate_workspace_paths(&selected, tool_name, args, has_explicit_workspace)?;
    if tool_name == "code_definition" && args.get("steps").is_none() {
        super::budgets::interactive_default(&selected, args);
    }
    // A mutation handler works on the selected root alone; the selector is consumed here so
    // no handler or nested adapter can reinterpret it (#1811).
    if WORKSPACE_SELECTABLE_MUTATIONS.contains(&tool_name)
        && let Some(object) = args.as_object_mut()
    {
        object.remove("workspace");
    }
    Ok(selected)
}

/// A local definition can name a sibling worktree. Only a proven common Git directory
/// permits selecting that checkout; unrelated absolute SDK/cache paths remain remote reads.
fn source_workspace_root(configured: &Path, raw: Option<&str>) -> Result<PathBuf> {
    let Some(path) = raw.map(Path::new).filter(|path| path.is_absolute()) else {
        return Ok(configured.to_path_buf());
    };
    let Ok(canonical) = path.canonicalize() else {
        return Ok(configured.to_path_buf());
    };
    if canonical.starts_with(configured) {
        return Ok(configured.to_path_buf());
    }
    let Some(parent) = canonical.parent() else {
        return Ok(configured.to_path_buf());
    };
    let (Ok((top, common)), Ok((_, configured_common))) =
        (git_identity(parent), git_identity(configured))
    else {
        return Ok(configured.to_path_buf());
    };
    if common != configured_common {
        return Ok(configured.to_path_buf());
    }
    ensure!(
        !path.components().any(|part| part == Component::ParentDir),
        "source path must not contain '..' segments"
    );
    explicit_workspace_root(configured, &top.to_string_lossy())
}

fn explicit_workspace_root(configured: &Path, raw: &str) -> Result<PathBuf> {
    ensure!(!raw.trim().is_empty(), "workspace path cannot be empty");
    let selected = Path::new(raw);
    ensure!(
        selected.is_absolute(),
        "workspace must be an absolute path to a worktree"
    );
    ensure!(
        !selected
            .components()
            .any(|component| matches!(component, Component::ParentDir)),
        "workspace path '{raw}' must not contain '..' segments"
    );
    let selected = std::fs::canonicalize(selected)
        .with_context(|| format!("workspace path '{raw}' cannot be read"))?;
    ensure!(
        selected.is_dir(),
        "workspace path '{raw}' is not a directory"
    );
    if selected == configured {
        return Ok(selected);
    }
    let (configured_top, configured_common) = git_identity(configured)?;
    ensure!(
        configured_top == configured,
        "configured workspace root is not a Git worktree root"
    );
    let (selected_top, selected_common) = git_identity(&selected)?;
    ensure!(
        selected_top == selected,
        "workspace must name the root of a Git worktree"
    );
    // A separate repository is refused on purpose (#1811): this server writes only into the
    // checkout it was started for and that checkout's worktrees. The caller is told how to
    // reach the other one (#2103).
    ensure!(
        configured_common == selected_common,
        "workspace must be a worktree of the same Git repository as the configured workspace; \
         {raw} is a separate repository. Run the prod-code CLI from that folder (`prod-code \
         def|refs|test|exec ...` there), or start an MCP session with that folder as its \
         workspace"
    );
    Ok(selected)
}

fn implicit_workspace_hint(tool_name: &str, args: &serde_json::Value) -> Option<(String, String)> {
    let keys: &[&str] = match tool_name {
        "code_test" | "code_diagnostics" | "code_validate_edit" => PATH_HINT_KEYS,
        "code_exec" => &["cwd"],
        _ => return None,
    };
    for key in keys {
        if let Some(raw) = args.get(*key).and_then(|v| v.as_str()) {
            let trimmed = raw.trim();
            if !trimmed.is_empty() {
                return Some(((*key).to_string(), trimmed.to_string()));
            }
        }
    }
    None
}

fn infer_workspace_from_hint(configured: &Path, raw: &str) -> Result<PathBuf> {
    let candidate = resolve_file_path(configured, raw);
    if !candidate.exists() {
        if Path::new(raw).is_absolute() && !candidate.starts_with(configured) {
            bail!(
                "path or cwd '{raw}' is outside workspace root {configured_display}",
                configured_display = configured.display()
            );
        }
        return Ok(configured.to_path_buf());
    }
    let candidate = std::fs::canonicalize(candidate)
        .with_context(|| format!("path or cwd '{raw}' cannot be read"))?;
    let directory = if candidate.is_dir() {
        candidate.as_path()
    } else {
        candidate.parent().context("path has no parent directory")?
    };
    match git_identity(directory) {
        Ok((top, common)) => {
            if top == configured {
                return Ok(configured.to_path_buf());
            }
            let (_, configured_common) = git_identity(configured)?;
            ensure!(
                configured_common == common,
                "path or cwd '{raw}' is outside workspace root {configured_display}",
                configured_display = configured.display()
            );
            Ok(top)
        }
        Err(_) if candidate.starts_with(configured) => {
            ensure!(
                !nested_git_marker(configured, &candidate),
                "path or cwd '{raw}' is inside a nested Git worktree or repository; target that checkout directly"
            );
            Ok(configured.to_path_buf())
        }
        Err(_) => bail!(
            "path or cwd '{raw}' is outside workspace root {configured_display}",
            configured_display = configured.display()
        ),
    }
}

pub(super) fn nested_git_marker(root: &Path, path: &Path) -> bool {
    let mut directory = if path.is_dir() {
        path
    } else if let Some(parent) = path.parent() {
        parent
    } else {
        return false;
    };
    while directory.starts_with(root) && directory != root {
        if directory.join(".git").exists() {
            return true;
        }
        let Some(parent) = directory.parent() else {
            break;
        };
        directory = parent;
    }
    false
}

pub(super) fn git_identity(root: &Path) -> Result<(PathBuf, PathBuf)> {
    let top = git_path(root, &["rev-parse", "--show-toplevel"])?;
    let top = std::fs::canonicalize(top).context("Git worktree root cannot be resolved")?;
    let common = git_path(root, &["rev-parse", "--git-common-dir"])?;
    let common = if common.is_absolute() {
        common
    } else {
        root.join(common)
    };
    let common =
        std::fs::canonicalize(common).context("Git common directory cannot be resolved")?;
    Ok((top, common))
}

fn git_path(root: &Path, args: &[&str]) -> Result<PathBuf> {
    let output = Command::new("git")
        .arg("-C")
        .arg(root)
        .args(args)
        .output()
        .with_context(|| format!("git {} could not start", args.join(" ")))?;
    ensure!(output.status.success(), "workspace must be a Git worktree");
    let value = String::from_utf8(output.stdout).context("Git returned a non-UTF-8 path")?;
    let value = value.trim();
    if value.is_empty() {
        bail!("Git returned an empty worktree path");
    }
    Ok(PathBuf::from(value))
}

/// Text search and checkout source reads need no target-language analyzer (#1558, #1818).
/// External SDK/cache sources retain their node affinity. The handler reports local path
/// errors itself, so those do not turn into unrelated language-server requirements.
pub(crate) fn routed_path<'a>(
    tool_name: &str,
    path: Option<&'a str>,
    root: &Path,
) -> Option<&'a str> {
    // An outline read from the file itself (Markdown, protobuf, assembly, shell) needs no node
    // that serves its language; routing by it failed with "no reachable gateway serves shell"
    // before the outline was read (#2035), as the CLI already knew (#1851).
    if tool_name == "code_grep"
        || (tool_name == "code_outline"
            && path.is_some_and(|path| crate::tools::outline::is_read_locally(Path::new(path))))
        || (tool_name == "code_source"
            && path.is_some_and(|path| {
                !matches!(crate::remote_fs::checkout_source_path(root, path), Ok(None))
            }))
    {
        None
    } else if path.is_none() && VERIFY_TOOLS.contains(&tool_name) {
        // A check of the whole checkout needs a node serving the checkout's own engine. The
        // node this process was given was picked when it started, perhaps before the checkout
        // had a `Package.swift`, so a SwiftPM package was tested on a Linux node without
        // `swift` (#2033). Routing the root sends it to a node that serves its engine; a node
        // that already does keeps the call.
        Some(".")
    } else {
        path
    }
}

/// Tools that build, lint or test the checkout's project on a node.
const VERIFY_TOOLS: [&str; 4] = ["code_check", "code_lint", "code_test", "code_benchmarks"];

#[cfg(test)]
mod workspace_tests {
    use super::*;

    #[test]
    fn explicit_current_non_git_workspace_remains_valid() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().canonicalize().unwrap();
        for tool in ["code_exec", "code_test", "code_grep"] {
            let mut args = serde_json::json!({ "workspace": root.to_str().unwrap() });
            assert_eq!(
                resolve_workspace_root(&root, tool, &mut args).unwrap(),
                root
            );
        }
    }

    #[cfg(not(windows))]
    #[test]
    fn explicit_workspace_preserves_trailing_spaces_in_path() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("project ");
        std::fs::create_dir(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let mut args = serde_json::json!({ "workspace": root.to_str().unwrap() });
        assert_eq!(
            resolve_workspace_root(&root, "code_exec", &mut args).unwrap(),
            root
        );
    }
}
