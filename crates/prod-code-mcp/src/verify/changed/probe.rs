/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Whether the node that would run a check has its tool. The question is asked with a fixed
//! script outside the checkout's directories, so it runs no project code.

use super::{Check, Plan};
use crate::verify::types::VerifyKind;
use serde::Serialize;
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::Path;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub(crate) struct Availability {
    pub ok: bool,
    /// The interpreter or program found, and the node it is on.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub found: Vec<String>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub missing: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub node: Option<String>,
}

/// Every argument is `directory|kind|name`. It prints a line for each: `yes` with what was
/// found, or `no`.
const SCRIPT: &str = r#"top=$PWD; for spec in "$@"; do
dir=${spec%%|*}; rest=${spec#*|}; kind=${rest%%|*}; name=${rest#*|}; found=
case "$kind" in
cmd) found=$(command -v "$name" 2>/dev/null) ;;
file) [ -x "$top/$dir/$name" ] && found=$name ;;
bin) at=$top/$dir; while :; do
  if [ -e "$at/node_modules/.bin/$name" ]; then found=node_modules/.bin/$name; break; fi
  [ "$at" = "$top" ] || [ "$at" = / ] && break; at=$(dirname "$at"); done ;;
module) found=$(cd / && python3 -c 'import importlib.util as u, sys
if u.find_spec(sys.argv[1]): print(sys.executable, sys.version.split()[0])' "$name" 2>/dev/null) ;;
esac
if [ -n "$found" ]; then echo "yes $found"; else echo no; fi; done"#;

/// The program a command comes down to, without the launcher in front of it.
pub(super) fn tool_name(argv: &[String]) -> String {
    let mut parts = argv
        .iter()
        .map(String::as_str)
        .skip_while(|arg| *arg == "env" || arg.contains('='));
    let first = parts.next().unwrap_or_default();
    let mut rest = parts.filter(|arg| !arg.starts_with('-'));
    let tool = match first {
        "npx" | "bunx" | "yarn" => rest.next(),
        "pnpm" => rest.find(|arg| !matches!(*arg, "exec" | "run")),
        "uv" => match rest.find(|arg| *arg != "run") {
            Some("python") => rest.next(),
            tool => tool,
        },
        "sh" => argv.get(2).map(|script| script_tool(script)),
        _ if first.ends_with("python3") || first.ends_with("python") => rest.next(),
        _ => None,
    };
    tool.unwrap_or(first).to_string()
}

pub(super) fn script_tool(script: &str) -> &'static str {
    [
        "golangci-lint",
        "gofmt",
        "clang-format",
        "clang-tidy",
        "xcodebuild",
        "ctest",
        "cmake",
        "meson",
    ]
    .into_iter()
    .find(|tool| script.contains(tool))
    .unwrap_or("sh")
}

/// What `check` needs on the node, as `kind|name`.
fn needs(check: &Check) -> Vec<String> {
    let argv: Vec<&str> = check
        .command
        .iter()
        .map(String::as_str)
        .skip_while(|arg| *arg == "env" || arg.contains('='))
        .collect();
    let first = argv.first().copied().unwrap_or_default();
    let command = |name: &str| format!("cmd|{name}");
    match first {
        // The script itself falls back to `go vet`.
        "sh" if check.language == "go" && check.check == VerifyKind::Lint => vec![command("go")],
        "sh" => vec![command(&check.tool)],
        "npx" | "pnpm" | "yarn" if check.tool != "test" => {
            vec![command(first), format!("bin|{}", check.tool)]
        }
        "python3" if argv.get(1) == Some(&"-m") => {
            vec![command(first), format!("module|{}", check.tool)]
        }
        _ if first.contains('/') => vec![format!("file|{first}")],
        _ => vec![command(first)],
    }
}

/// Asks the node of each check whether it has the check's tool. One that cannot be asked leaves
/// its checks without an answer.
pub(crate) async fn probe(remote: SocketAddr, root: &Path, plan: &mut Plan) {
    let mut by_node: BTreeMap<SocketAddr, Vec<usize>> = BTreeMap::new();
    for (index, check) in plan.checks.iter().enumerate() {
        if let Ok(node) = super::run::node_for(remote, root, check).await {
            by_node.entry(node).or_default().push(index);
        }
    }
    for (node, checks) in by_node {
        let mut specs: Vec<String> = Vec::new();
        let mut asked: Vec<(usize, Vec<usize>)> = Vec::new();
        for index in checks {
            let check = &plan.checks[index];
            let wanted = needs(check)
                .into_iter()
                .map(|need| {
                    let spec = format!("{}|{need}", check.project);
                    specs
                        .iter()
                        .position(|known| *known == spec)
                        .unwrap_or_else(|| {
                            specs.push(spec);
                            specs.len() - 1
                        })
                })
                .collect();
            asked.push((index, wanted));
        }
        let Some((answers, name)) = ask(node, root, &specs).await else {
            continue;
        };
        for (index, wanted) in asked {
            let mut result = Availability {
                ok: true,
                node: Some(name.clone()),
                ..Availability::default()
            };
            for spec in wanted {
                match answers.get(spec).and_then(|line| line.strip_prefix("yes ")) {
                    Some(found) => result.found.push(found.to_string()),
                    None => {
                        result.ok = false;
                        let need = specs[spec].split_once('|').map_or("", |(_, need)| need);
                        result.missing.push(missing(need));
                    }
                }
            }
            plan.checks[index].available = Some(result);
        }
    }
}

fn missing(need: &str) -> String {
    match need.split_once('|') {
        Some(("module", name)) => format!("the Python module {name}"),
        Some(("bin", name)) => format!("node_modules/.bin/{name}"),
        Some((_, name)) => name.to_string(),
        None => need.to_string(),
    }
}

async fn ask(node: SocketAddr, root: &Path, specs: &[String]) -> Option<(Vec<String>, String)> {
    let mut command = crate::verify::plan::strs(&["sh", "-c", SCRIPT, "sh"]);
    command.extend(specs.iter().cloned());
    let mut output = Vec::new();
    let outcome = crate::exec::run_remote_rooted(
        node,
        root,
        None,
        command,
        Vec::new(),
        20,
        false,
        |_| {},
        |is_stderr, bytes| {
            if !is_stderr {
                output.extend_from_slice(bytes);
            }
        },
    )
    .await
    .ok()?;
    // Another node answered, which says nothing about this one.
    if outcome.executor.node != node.to_string() {
        return None;
    }
    let answers: Vec<String> = String::from_utf8_lossy(&output)
        .lines()
        .map(str::to_string)
        .collect();
    let answered = outcome.exit.exit_code == Some(0) && answers.len() == specs.len();
    let platform = outcome.exit.platform.unwrap_or_default();
    answered.then(|| (answers, format!("{node} {platform}")))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::plan::strs;

    #[test]
    fn the_tool_is_named_without_its_launcher() {
        for (argv, tool) in [
            (&["mitts", "check", "-p", "a"][..], "mitts"),
            (&["env", "RUSTUP_TOOLCHAIN=1", "cargo", "test"], "cargo"),
            (&["python3", "-m", "pytest", "-q"], "pytest"),
            (&["uv", "run", "python", "-m", "pytest"], "pytest"),
            (&["uv", "run", "ruff", "check"], "ruff"),
            (&["npx", "--no-install", "vitest", "run"], "vitest"),
            (&["pnpm", "exec", "eslint", "."], "eslint"),
            (&["bun", "test"], "bun"),
            (&["sh", "-c", "files=$(gofmt -l \"$@\")"], "gofmt"),
        ] {
            assert_eq!(tool_name(&strs(argv)), tool, "{argv:?}");
        }
    }

    /// The script answers for the directory it is given, on this machine's own shell.
    #[test]
    fn the_script_answers_one_line_for_each_need() {
        let temp = tempfile::tempdir().unwrap();
        let bin = temp.path().join("web/node_modules/.bin");
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(bin.join("vitest"), "").unwrap();
        std::fs::create_dir_all(temp.path().join("web/app")).unwrap();
        let output = std::process::Command::new("sh")
            .args(["-c", SCRIPT, "sh"])
            .args([
                "web/app|bin|vitest",
                ".|bin|vitest",
                ".|cmd|sh",
                ".|cmd|no-such-tool",
            ])
            .current_dir(temp.path())
            .output()
            .unwrap();
        let answers = String::from_utf8(output.stdout).unwrap();
        let answers: Vec<_> = answers.lines().collect();
        assert_eq!(answers.len(), 4, "{answers:?}");
        assert_eq!(answers[0], "yes node_modules/.bin/vitest");
        assert_eq!((answers[1], answers[3]), ("no", "no"));
        assert!(answers[2].starts_with("yes "), "{answers:?}");
    }
}
