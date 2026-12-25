/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::class_commands::ClassCommands;
use super::commands::Commands;
use super::edit_commands::EditCommands;
use super::member_commands::MemberCommands;
use super::ops_commands::OpsCommands;
use super::param_commands::ParamCommands;
use super::query_commands::QueryCommands;
use super::run_commands::RunCommands;
use std::path::{Path, PathBuf};

/// A named local HTML definition can be served by the bounded source fallback. Keep endpoint
/// selection/pins, but defer the optional language capability decision to the tool executor.
pub fn can_defer_html_definition(command: Option<&Commands>, root: Option<&Path>) -> bool {
    let (
        Some(Commands::Query(QueryCommands::Def {
            file: Some(file),
            symbol,
            ..
        })),
        Some(root),
    ) = (command, root)
    else {
        return false;
    };
    if symbol.is_empty()
        || !file
            .extension()
            .and_then(|s| s.to_str())
            .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "html" | "htm"))
    {
        return false;
    }
    matches!(prod_code_mcp::remote_fs::checkout_source_path(root, &file.to_string_lossy()),
        Ok(Some(path)) if path.is_file())
}

pub fn command_path_tokens(command: Option<&Commands>) -> Vec<PathBuf> {
    let mut paths = Vec::new();
    match command {
        Some(Commands::Ops(cmd)) => ops_paths(cmd, &mut paths),
        Some(Commands::Query(cmd)) => query_paths(cmd, &mut paths),
        Some(Commands::Run(cmd)) => run_paths(cmd, &mut paths),
        Some(Commands::Edit(cmd)) => edit_paths(cmd, &mut paths),
        Some(Commands::Params(cmd)) => param_paths(cmd, &mut paths),
        Some(Commands::Class(cmd)) => class_paths(cmd, &mut paths),
        Some(Commands::Members(cmd)) => member_paths(cmd, &mut paths),
        None => {}
    }
    paths
}

fn ops_paths(cmd: &OpsCommands, paths: &mut Vec<PathBuf>) {
    match cmd {
        OpsCommands::ProposeExpression { file: f, .. } => paths.push(f.clone()),
        OpsCommands::Sync { path: Some(p), .. } => paths.push(p.clone()),
        _ => {}
    }
}

fn query_paths(cmd: &QueryCommands, paths: &mut Vec<PathBuf>) {
    match cmd {
        QueryCommands::Def { file: Some(f), .. }
        | QueryCommands::Hover { file: Some(f), .. }
        | QueryCommands::Refs { file: Some(f), .. }
        | QueryCommands::Callers { file: Some(f), .. }
        | QueryCommands::Callees { file: Some(f), .. }
        | QueryCommands::Impls { file: Some(f), .. }
        | QueryCommands::Supertypes { file: Some(f), .. }
        | QueryCommands::Diagnostics { file: f, .. } => paths.push(f.clone()),
        // An outline read from the file itself (a shell script, assembly, Markdown, Protobuf)
        // needs no node that serves its language (#1851).
        QueryCommands::Outline { file: f, .. } => {
            if !prod_code_mcp::tools::outline::is_read_locally(f) {
                paths.push(f.clone());
            }
        }
        QueryCommands::Search { path, .. } => {
            if let Some(p) = path {
                paths.push(PathBuf::from(p));
            }
        }
        QueryCommands::Grep {
            target_path, path, ..
        } => {
            if let Some(p) = path.as_ref().or(target_path.as_ref()) {
                paths.push(PathBuf::from(p));
            }
        }
        QueryCommands::Symbols { target } | QueryCommands::Slice { target, .. } => {
            paths.push(PathBuf::from(target));
        }
        QueryCommands::Source { path, .. } => paths.push(PathBuf::from(path)),
        QueryCommands::Dependencies { path: Some(p), .. }
        | QueryCommands::Duplicates { path: Some(p), .. }
        | QueryCommands::StructuralSearch { path: Some(p), .. } => paths.push(p.clone()),
        _ => {}
    }
}

fn run_paths(cmd: &RunCommands, paths: &mut Vec<PathBuf>) {
    match cmd {
        RunCommands::Check { path: Some(p), .. }
        | RunCommands::Lint { path: Some(p), .. }
        | RunCommands::Test { path: Some(p), .. }
        | RunCommands::Benchmarks { path: Some(p), .. } => paths.push(p.clone()),
        RunCommands::Validate {
            file,
            from,
            diff,
            with,
            ..
        } => {
            if let Some(f) = file {
                paths.push(f.clone());
            }
            if let Some(fr) = from {
                paths.push(fr.clone());
            }
            if let Some(d) = diff {
                paths.push(d.clone());
            }
            for w in with {
                if let Some((target, replacement)) = w.split_once('=') {
                    paths.push(PathBuf::from(target));
                    paths.push(PathBuf::from(replacement));
                } else {
                    paths.push(PathBuf::from(w));
                }
            }
        }
        _ => {}
    }
}

fn edit_paths(cmd: &EditCommands, paths: &mut Vec<PathBuf>) {
    match cmd {
        EditCommands::SafeDelete { file: f, .. }
        | EditCommands::Rename { file: f, .. }
        | EditCommands::Assists { file: f, .. }
        | EditCommands::Assist { file: f, .. }
        | EditCommands::MoveMethod { file: f, .. } => paths.push(f.clone()),
        EditCommands::MoveModule { file, to, .. } => {
            paths.push(file.clone());
            paths.push(to.clone());
        }
        EditCommands::Move { to, path, .. } => {
            paths.push(PathBuf::from(to));
            if let Some(p) = path {
                paths.push(PathBuf::from(p));
            }
        }
        EditCommands::MigrateType { path, symbol, .. } => symbol_paths(path, symbol, paths),
        EditCommands::SchemaRename { path, .. }
        | EditCommands::Codemod { path, .. }
        | EditCommands::ChangeSignature { path, .. }
        | EditCommands::Fixture { path, .. } => {
            if let Some(p) = path {
                paths.push(PathBuf::from(p));
            }
        }
    }
}

fn param_paths(cmd: &ParamCommands, paths: &mut Vec<PathBuf>) {
    match cmd {
        ParamCommands::ExtractParameter { file: f, .. } => paths.push(f.clone()),
        ParamCommands::ParameterObject { path, symbol, .. }
        | ParamCommands::EncapsulateField { path, symbol, .. } => symbol_paths(path, symbol, paths),
    }
}

fn class_paths(cmd: &ClassCommands, paths: &mut Vec<PathBuf>) {
    match cmd {
        ClassCommands::InlineParameter { file: f, .. }
        | ClassCommands::ExtractDelegate { file: f, .. }
        | ClassCommands::ExtractTrait { file: f, .. }
        | ClassCommands::LoopToIterator { file: f, .. } => paths.push(f.clone()),
        ClassCommands::MakeStatic { path, symbol, .. }
        | ClassCommands::WrapReturn { path, symbol, .. }
        | ClassCommands::Generify { path, symbol, .. }
        | ClassCommands::InvertBoolean { path, symbol, .. }
        | ClassCommands::ConvertToMethod { path, symbol, .. } => symbol_paths(path, symbol, paths),
    }
}

fn member_paths(cmd: &MemberCommands, paths: &mut Vec<PathBuf>) {
    match cmd {
        MemberCommands::ExtractFunction { file: f, .. }
        | MemberCommands::IntroduceVariable { file: f, .. }
        | MemberCommands::ReplaceConstructorWithFactory { file: f, .. }
        | MemberCommands::ReplaceConstructorWithBuilder { file: f, .. }
        | MemberCommands::PullUp { file: f, .. }
        | MemberCommands::PushDown { file: f, .. }
        | MemberCommands::ReplaceInheritanceWithDelegation { file: f, .. }
        | MemberCommands::ReplaceConditionalWithPolymorphism { file: f, .. }
        | MemberCommands::ExtractInterface { file: f, .. } => paths.push(f.clone()),
        MemberCommands::ExtractField { .. } => {}
    }
}

/// The path a refactoring names, when it has one, and its symbol.
fn symbol_paths(path: &Option<String>, symbol: &str, paths: &mut Vec<PathBuf>) {
    if let Some(p) = path {
        paths.push(PathBuf::from(p));
    }
    paths.push(PathBuf::from(symbol));
}

/// Where a command's placement is judged: the first file it names, else the first directory,
/// else the current directory, all inside `root`; `root` when none is. A relative path is the
/// one the command itself will use, from `cwd` (`check --path nested` in a subdirectory), and
/// only else from `root`, so that the node chosen at startup serves the project the command
/// runs (#1478).
pub fn placement_hint(root: &Path, cwd: &Path, tokens: &[PathBuf]) -> PathBuf {
    let canonical_root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let resolved = |p: &PathBuf| -> Vec<PathBuf> {
        if p.is_absolute() {
            vec![p.clone()]
        } else {
            vec![cwd.join(p), root.join(p)]
        }
    };
    let inside = |candidate: &Path| {
        std::fs::canonicalize(candidate)
            .ok()
            .filter(|c| c.starts_with(&canonical_root))
    };
    let file = tokens.iter().find_map(|p| {
        resolved(p)
            .into_iter()
            .find(|c| c.is_file())
            .and_then(|c| inside(&c))
    });
    let dir = || {
        tokens.iter().find_map(|p| {
            resolved(p)
                .into_iter()
                .find(|c| c.is_dir())
                .and_then(|c| inside(&c))
                .filter(|c| *c != canonical_root)
        })
    };
    file.or_else(dir)
        .or_else(|| inside(cwd))
        .unwrap_or(canonical_root)
}

#[cfg(test)]
mod tests {
    use super::{command_path_tokens, placement_hint};
    use crate::cli::{Commands, OpsCommands, RunCommands};
    use std::path::PathBuf;

    #[test]
    fn exec_and_pull_do_not_extract_language_hint_paths() {
        let exec_cmd = Commands::Run(RunCommands::Exec {
            timeout_secs: 0,
            idle_timeout_secs: 0,
            no_pull: false,
            env: vec![],
            command: vec![
                "python3".to_string(),
                "scripts/cluster-rollout.py".to_string(),
                "--status".to_string(),
            ],
        });
        assert!(
            command_path_tokens(Some(&exec_cmd)).is_empty(),
            "exec command arguments must not force a script language engine (#1088)"
        );

        let pull_cmd = Commands::Ops(OpsCommands::Pull {
            files: vec![PathBuf::from("target/release/prod-code")],
            list: false,
        });
        assert!(
            command_path_tokens(Some(&pull_cmd)).is_empty(),
            "pull paths must use the base workspace placement (#1087)"
        );
    }

    /// #1478: run from a subdirectory, `check --path nested` names the project under that
    /// subdirectory, as the command itself resolves it, not one under the checkout root.
    #[test]
    fn a_relative_path_is_placed_from_where_the_command_runs() {
        let temp = tempfile::tempdir().unwrap();
        let root = std::fs::canonicalize(temp.path()).unwrap();
        std::fs::create_dir_all(root.join("tools/nested")).unwrap();
        std::fs::create_dir_all(root.join("nested")).unwrap();
        std::fs::write(root.join("tools/main.rs"), "").unwrap();
        let cwd = root.join("tools");
        let nested = vec![PathBuf::from("nested")];
        assert_eq!(
            placement_hint(&root, &cwd, &nested),
            root.join("tools/nested")
        );
        // From the root itself the same token is the root's `nested`.
        assert_eq!(placement_hint(&root, &root, &nested), root.join("nested"));
        // A file named relative to the root, which the subdirectory does not have, still counts.
        let file = vec![PathBuf::from("tools/main.rs")];
        assert_eq!(
            placement_hint(&root, &cwd, &file),
            root.join("tools/main.rs")
        );
        // Nothing named: the current directory; outside the checkout: the root.
        assert_eq!(placement_hint(&root, &cwd, &[]), cwd);
        let outside = tempfile::tempdir().unwrap();
        assert_eq!(placement_hint(&root, outside.path(), &[]), root);
        let elsewhere = vec![outside.path().to_path_buf()];
        assert_eq!(placement_hint(&root, &cwd, &elsewhere), cwd);
    }
}
