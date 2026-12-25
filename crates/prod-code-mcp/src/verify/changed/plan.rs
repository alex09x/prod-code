/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The plan: every changed path with its owner, and every check with the reason for it.

use super::command::{NoCommand, commands};
use super::contract::{consumers, contract_kind};
use super::owner::{LANGUAGES, Owner, Ownership, owner_of};
use super::select::Selection;
use super::tree::{Tree, join};
use super::{Check, Request, Scope, Skipped, dependents::dependents, shown, trust};
use serde::Serialize;
use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

/// A changed path, or a file that uses a changed contract.
#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct PathPlan {
    pub path: String,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub gone: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub language: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<String>,
    /// The kind of contract it is.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contract: Option<&'static str>,
    /// The changed contract it names. The file itself did not change.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub uses: Option<String>,
    /// The ids of the checks that cover it.
    pub checks: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize)]
pub(crate) struct Plan {
    pub paths: Vec<PathPlan>,
    pub checks: Vec<Check>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub skipped: Vec<Skipped>,
    /// What the change may reach and the checks do not cover.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub uncertain: Vec<String>,
}

#[derive(Default)]
struct Planner {
    plan: Plan,
    selections: BTreeMap<(usize, String), Selection>,
}

pub(crate) fn plan(root: &Path, request: &Request) -> Plan {
    let tree = Tree::new(root, &request.files);
    let mut planner = Planner::default();
    let kinds: BTreeMap<&str, &'static str> = request
        .files
        .iter()
        .filter_map(|file| Some((file.path.as_str(), contract_kind(&tree, &file.path)?)))
        .collect();
    let users = consumers(&tree, &kinds.keys().map(|path| path.to_string()).collect());
    let mut seen = BTreeSet::new();
    for file in &request.files {
        if !seen.insert(&file.path) {
            continue;
        }
        let entry = PathPlan {
            path: file.path.clone(),
            gone: file.gone,
            contract: kinds.get(file.path.as_str()).copied(),
            ..PathPlan::default()
        };
        let used = users.found.iter().any(|user| user.contract == file.path);
        if used {
            planner.plan.paths.push(entry);
        } else {
            planner.assign(&tree, entry, true);
        }
    }
    for user in &users.found {
        if !seen.insert(&user.path) {
            continue;
        }
        let entry = PathPlan {
            path: user.path.clone(),
            uses: Some(user.contract.clone()),
            contract: contract_kind(&tree, &user.path),
            ..PathPlan::default()
        };
        if entry.contract.is_some() {
            planner.plan.paths.push(entry);
        } else {
            planner.assign(&tree, entry, false);
        }
    }
    planner.plan.uncertain.extend(users.uncertain);
    planner.finish(&tree, request)
}

impl Planner {
    /// Gives `entry` to the project that owns it.
    fn assign(&mut self, tree: &Tree, mut entry: PathPlan, changed: bool) {
        match owner_of(tree, &entry.path) {
            Ownership::Owned(owner) => {
                let key = (order(owner.language), owner.project.clone());
                let selection = self
                    .selections
                    .entry(key)
                    .or_insert_with(|| Selection::new(&owner));
                let open = selection.add(tree, &entry.path, owner.role, changed);
                self.plan.uncertain.extend(open);
                entry.language = Some(owner.language);
                entry.project = Some(shown(&owner.project));
            }
            Ownership::Ambiguous(owners) => {
                let owners: Vec<_> = owners.iter().map(describe).collect();
                let note = format!("several projects hold it: {}", owners.join(", "));
                self.plan
                    .uncertain
                    .push(format!("{}: {note}; none was chosen", entry.path));
                entry.note = Some(note);
            }
            Ownership::ProjectGone(owner) => {
                let note = format!("its {} is not there any more", describe(&owner));
                self.plan.uncertain.push(format!(
                    "{}: {note}; what used it is not checked",
                    entry.path
                ));
                entry.language = Some(owner.language);
                entry.project = Some(shown(&owner.project));
                entry.note = Some(note);
            }
            Ownership::Nobody(reason) => entry.note = Some(reason.to_string()),
        }
        self.plan.paths.push(entry);
    }

    fn finish(mut self, tree: &Tree, request: &Request) -> Plan {
        for selection in self.selections.values_mut() {
            selection.whole |= request.scope == Scope::Project;
            if !selection.whole {
                let users = dependents(tree, selection);
                if request.dependents {
                    selection.units.extend(users);
                } else if !users.is_empty() {
                    let users: Vec<_> = users.iter().map(|unit| shown(unit)).collect();
                    self.plan.uncertain.push(format!(
                        "{} {}: {} use(s) a changed package and is not checked; dependents:true adds it",
                        selection.language,
                        shown(&selection.project),
                        users.join(", ")
                    ));
                }
            }
            add_checks(&mut self.plan, tree, request, selection);
        }
        let mut open = BTreeSet::new();
        self.plan.uncertain.retain(|note| open.insert(note.clone()));
        self.plan
    }
}

fn add_checks(plan: &mut Plan, tree: &Tree, request: &Request, selection: &Selection) {
    let trusted = trust::tools(tree, request, selection);
    for &kind in &request.checks {
        let refused = trusted.refusal(kind);
        let planned = match refused {
            Some(reason) => Err(NoCommand("refused", reason)),
            None => commands(
                tree,
                selection,
                kind,
                &trusted.tools,
                request.filter.as_deref(),
            ),
        };
        let commands = match planned {
            Ok(commands) => commands,
            Err(NoCommand(status, reason)) => {
                plan.skipped.push(Skipped {
                    check: kind,
                    language: selection.language,
                    project: shown(&selection.project),
                    status,
                    reason,
                });
                continue;
            }
        };
        for command in commands {
            if request.filter.is_some()
                && command.extent == "test target"
                && !command.targets.is_empty()
                && selection.units.contains(&command.targets[0])
            {
                plan.uncertain.push(format!(
                    "rust {}: the filter names a test of {} only, so the other targets of {} are not built",
                    shown(&selection.project),
                    command.tests.join(", "),
                    command.targets.join(", ")
                ));
            }
            let id = format!("c{}", plan.checks.len() + 1);
            for path in &mut plan.paths {
                let covers = selection.causes.contains(&path.path)
                    // A contract is checked through the files that use it.
                    || path.contract.is_some()
                        && selection.causes.iter().any(|cause| {
                            cause != &path.path && !request.files.iter().any(|f| &f.path == cause)
                        });
                if covers {
                    path.checks.push(id.clone());
                }
            }
            plan.checks.push(Check {
                id,
                check: kind,
                language: selection.language,
                project: shown(&selection.project),
                extent: command.extent,
                targets: command.targets,
                tests: command.tests,
                tool: super::probe::tool_name(&command.argv),
                shown: super::command_line(&command.argv, command.extent == "configured"),
                command: command.argv,
                configured_by: trusted.source(selection.language, kind),
                why: why(selection),
                tools: trusted.tools.clone(),
                available: None,
            });
        }
    }
}

fn why(selection: &Selection) -> String {
    const NAMED: usize = 3;
    let names: Vec<_> = selection.causes.iter().take(NAMED).cloned().collect();
    let more = selection.causes.len().saturating_sub(NAMED);
    let more = if more > 0 {
        format!(" and {more} more")
    } else {
        String::new()
    };
    format!("owns {}{more}", names.join(", "))
}

fn order(language: &str) -> usize {
    LANGUAGES
        .iter()
        .position(|name| *name == language)
        .unwrap_or(LANGUAGES.len())
}

fn describe(owner: &Owner) -> String {
    format!("{} project {}", owner.language, shown(&owner.project))
}

/// Where the settings of a project's commands are looked for, nearest first.
pub(super) fn settings_files(project: &str) -> Vec<String> {
    let mut files = vec![join(project, "prod-code.toml")];
    if !project.is_empty() {
        files.push("prod-code.toml".to_string());
    }
    files
}
