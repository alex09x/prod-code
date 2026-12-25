/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The command for one kind of check on what was selected of a project. Every command starts as
//! the one the ordinary planner gives for the whole project and is then limited.

use super::named_test::target_arguments;
use super::owner::package_dir;
use super::select::Selection;
use super::tree::{Tree, dir_of, join, name_of};
use crate::verify::plan::js_scope::test_selection;
use crate::verify::plan::{
    clang_tidy_script, has_xcode_project, is_xcodegen_spec, plan_command_with, plan_xcode_command,
    plan_xcodegen_command, strs,
};
use crate::verify::types::{JsTestRunner, ProjectTools, VerifyKind};

/// A command and how much of the project it covers.
pub(super) struct Command {
    pub argv: Vec<String>,
    pub extent: &'static str,
    pub targets: Vec<String>,
    pub tests: Vec<String>,
    /// The filter names a test of these targets alone, so the others of the package are left out.
    pub by_filter: bool,
}

/// Why there is no command: `unsupported` or `not_selected`, and the reason.
pub(super) struct NoCommand(pub &'static str, pub String);

type Commands = Result<Vec<Command>, NoCommand>;

fn unsupported(reason: impl std::fmt::Display) -> NoCommand {
    NoCommand("unsupported", format!("{reason:#}"))
}

fn nothing(reason: &str) -> NoCommand {
    NoCommand("not_selected", reason.to_string())
}

fn vec(set: &std::collections::BTreeSet<String>) -> Vec<String> {
    set.iter().cloned().collect()
}

pub(super) fn commands(
    tree: &Tree,
    selection: &Selection,
    kind: VerifyKind,
    tools: &ProjectTools,
    filter: Option<&str>,
) -> Commands {
    let language = selection.language;
    let filter = filter.filter(|_| kind == VerifyKind::Test);
    if tools.run.has_command(language, kind) {
        let argv = plan_command_with(tools, language, kind, filter).map_err(unsupported)?;
        return finish(
            selection,
            tools,
            true,
            vec![one(argv, "configured", vec![])],
        );
    }
    let dir = tree.path(&selection.project);
    let base = match language {
        "swift" if has_xcode_project(&dir) => plan_xcode_command(kind, None),
        "swift" if is_xcodegen_spec(&dir) => plan_xcodegen_command(kind, None),
        _ => plan_command_with(tools, language, kind, filter),
    }
    .map_err(unsupported)?;
    // A runner without a place for the filter would run everything.
    if filter.is_some()
        && plan_command_with(tools, language, kind, None).is_ok_and(|all| all == base)
    {
        return Err(unsupported("its test runner takes no name filter"));
    }
    let commands = match language {
        "rust" => rust(tree, selection, kind, base, filter)?,
        "go" => vec![go(selection, kind, base)?],
        "python" => vec![python(selection, kind, base, filter)?],
        "typescript" => vec![typescript(tree, selection, kind, tools, base, filter)?],
        "cpp" => vec![cpp(selection, kind, tools, base, filter)?],
        _ => vec![swift(tree, selection, kind, base, filter)?],
    };
    finish(selection, tools, false, commands)
}

/// The project's Rust runner and toolchain apply last.
fn finish(
    selection: &Selection,
    tools: &ProjectTools,
    custom: bool,
    mut commands: Vec<Command>,
) -> Commands {
    for command in &mut commands {
        let argv = std::mem::take(&mut command.argv);
        command.argv = tools
            .run
            .finish(selection.language, custom, argv)
            .map_err(unsupported)?;
    }
    Ok(commands)
}

fn one(argv: Vec<String>, extent: &'static str, targets: Vec<String>) -> Command {
    Command {
        argv,
        extent,
        targets,
        tests: Vec::new(),
        by_filter: false,
    }
}

/// Puts `with` in the place of the argument `mark`.
fn replace(argv: &mut Vec<String>, mark: &str, with: impl IntoIterator<Item = String>) {
    if let Some(at) = argv.iter().position(|arg| arg == mark) {
        argv.splice(at..=at, with);
    }
}

/// The present files to format or lint.
fn changed_files(selection: &Selection) -> Result<Vec<String>, NoCommand> {
    if selection.files.is_empty() {
        return Err(nothing("no changed source file is left to read"));
    }
    Ok(vec(&selection.files))
}

/// Tests that could only be run all together. In a project of its own that is a bounded set; at
/// the checkout's root it is every test there is.
fn all_tests(
    selection: &Selection,
    base: Vec<String>,
    filter: Option<&str>,
) -> Result<Command, NoCommand> {
    if filter.is_some() {
        return Ok(one(base, "name filter", vec![]));
    }
    if selection.whole || !selection.project.is_empty() {
        return Ok(one(base, "project", vec![]));
    }
    Err(nothing(
        "no test could be matched to the change, and the checkout's whole test suite is not run unasked; scope \"project\" runs it",
    ))
}

fn rust(
    tree: &Tree,
    selection: &Selection,
    kind: VerifyKind,
    base: Vec<String>,
    filter: Option<&str>,
) -> Commands {
    if selection.whole {
        return Ok(vec![one(base, "workspace", vec![])]);
    }
    let packages = |names: Vec<String>| names.into_iter().flat_map(|name| ["-p".to_string(), name]);
    let mark = if kind == VerifyKind::Format {
        "--all"
    } else {
        "--workspace"
    };
    let limited = |names: Vec<String>, extra: Vec<String>| {
        let mut argv = base.clone();
        replace(&mut argv, mark, packages(names).chain(extra));
        argv
    };
    if selection.packages().is_empty() {
        return Err(nothing("no package of this workspace was selected"));
    }
    if kind != VerifyKind::Test {
        let names = vec(&selection.packages());
        return Ok(vec![one(limited(names.clone(), vec![]), "package", names)]);
    }
    let mut commands = Vec::new();
    if !selection.units.is_empty() {
        let names = vec(&selection.units);
        let targets = filter.and_then(|name| only_targets(tree, selection, name));
        let whole = one(vec![], "package", names.clone());
        commands.push(match targets {
            Some(targets) => Command {
                argv: limited(names, targets.clone()),
                extent: "test target",
                tests: targets.into_iter().filter(|arg| arg != "--test").collect(),
                by_filter: true,
                ..whole
            },
            None => Command {
                argv: limited(names, vec![]),
                ..whole
            },
        });
    }
    for (package, targets) in &selection.test_targets {
        let tests = targets
            .iter()
            .flat_map(|name| strs(&["--test", name]))
            .collect();
        commands.push(Command {
            tests: vec(targets),
            ..one(
                limited(vec![package.clone()], tests),
                "test target",
                vec![package.clone()],
            )
        });
    }
    Ok(commands)
}

/// The targets of the one selected package that hold the test a filter names or a changed file,
/// when the sources prove that the others hold no such test.
fn only_targets(tree: &Tree, selection: &Selection, filter: &str) -> Option<Vec<String>> {
    let [package] = &vec(&selection.units)[..] else {
        return None;
    };
    let dir = selection.causes.iter().find_map(|path| {
        let dir = package_dir(tree, dir_of(path))?;
        let name = crate::verify::cargo_package_name(&tree.path(&join(dir, "Cargo.toml")))?;
        (name == *package).then_some(dir)
    })?;
    target_arguments(tree, dir, filter, &selection.causes)
}

fn go(
    selection: &Selection,
    kind: VerifyKind,
    mut argv: Vec<String>,
) -> Result<Command, NoCommand> {
    if selection.whole {
        return Ok(one(argv, "module", vec![]));
    }
    if kind == VerifyKind::Format {
        let files = changed_files(selection)?;
        replace(&mut argv, ".", files.clone());
        return Ok(one(argv, "file", files));
    }
    if selection.units.is_empty() {
        return Err(nothing("no Go package was selected"));
    }
    let packages: Vec<String> = selection
        .units
        .iter()
        .map(|dir| {
            if dir.is_empty() {
                ".".into()
            } else {
                format!("./{dir}")
            }
        })
        .collect();
    replace(&mut argv, "./...", packages.clone());
    Ok(one(argv, "package", packages))
}

fn python(
    selection: &Selection,
    kind: VerifyKind,
    mut argv: Vec<String>,
    filter: Option<&str>,
) -> Result<Command, NoCommand> {
    if selection.whole {
        return Ok(one(argv, "project", vec![]));
    }
    match kind {
        VerifyKind::Test => {
            if selection.tests.is_empty() {
                return all_tests(selection, argv, filter);
            }
            let tests = vec(&selection.tests);
            argv.extend(tests.iter().cloned());
            Ok(Command {
                tests: tests.clone(),
                ..one(argv, "test file", tests)
            })
        }
        VerifyKind::Check => {
            let files: Vec<_> = selection.files.union(&selection.users).cloned().collect();
            if files.is_empty() {
                return Err(nothing("no changed source file is left to read"));
            }
            argv.extend(files.iter().cloned());
            Ok(one(argv, "file", files))
        }
        _ => {
            let files = changed_files(selection)?;
            replace(&mut argv, ".", files.clone());
            Ok(one(argv, "file", files))
        }
    }
}

fn typescript(
    tree: &Tree,
    selection: &Selection,
    kind: VerifyKind,
    tools: &ProjectTools,
    mut argv: Vec<String>,
    filter: Option<&str>,
) -> Result<Command, NoCommand> {
    match kind {
        VerifyKind::Check => {
            // Without a tsconfig.json tsc prints its help and fails.
            if !tree.has(&join(&selection.project, "tsconfig.json")) {
                return Err(unsupported(
                    "the project has no tsconfig.json to check against",
                ));
            }
            Ok(one(argv, "project", vec![]))
        }
        VerifyKind::Test if selection.whole => Ok(one(argv, "project", vec![])),
        VerifyKind::Test => {
            let sources: Vec<_> = selection.files.union(&selection.users).cloned().collect();
            match tools.js_tests {
                // Both follow the imports from a source to the tests that reach it.
                JsTestRunner::Vitest | JsTestRunner::Jest if !sources.is_empty() => {
                    if tools.js_tests == JsTestRunner::Vitest {
                        replace(&mut argv, "run", strs(&["related", "--run"]));
                    } else {
                        argv.push("--findRelatedTests".to_string());
                    }
                    argv.extend(sources.iter().cloned());
                    Ok(one(argv, "related tests", sources))
                }
                JsTestRunner::Script => all_tests(selection, argv, filter),
                _ if selection.tests.is_empty() => all_tests(selection, argv, filter),
                _ => {
                    let tests = vec(&selection.tests);
                    for test in &tests {
                        argv.extend(test_selection(&argv, test).unwrap_or_default());
                    }
                    Ok(Command {
                        tests: tests.clone(),
                        ..one(argv, "test file", tests)
                    })
                }
            }
        }
        _ if selection.whole => Ok(one(argv, "project", vec![])),
        _ => {
            let files = changed_files(selection)?;
            replace(&mut argv, ".", files.clone());
            Ok(one(argv, "file", files))
        }
    }
}

fn cpp(
    selection: &Selection,
    kind: VerifyKind,
    tools: &ProjectTools,
    mut argv: Vec<String>,
    filter: Option<&str>,
) -> Result<Command, NoCommand> {
    match kind {
        VerifyKind::Test => all_tests(selection, argv, filter),
        VerifyKind::Format if !selection.whole => {
            let files = changed_files(selection)?;
            argv.extend(files.iter().cloned());
            Ok(one(argv, "file", files))
        }
        VerifyKind::Lint if !selection.whole => {
            // clang-tidy reads a header through the sources that include it.
            let is_header = |file: &String| {
                name_of(file)
                    .rsplit_once('.')
                    .is_some_and(|(_, extension)| extension.starts_with('h'))
            };
            let mut files = changed_files(selection)?;
            files.retain(|file| !is_header(file));
            if files.is_empty() {
                return Err(nothing(
                    "clang-tidy reads a header only through a source file",
                ));
            }
            let script = clang_tidy_script(tools.cpp, false).map_err(unsupported)?;
            let configure = script.split(" && find ").next().unwrap_or_default();
            let mut argv = strs(&["sh", "-c"]);
            argv.push(format!(
                "{configure} && exec clang-tidy -p build --quiet \"$@\""
            ));
            argv.push("sh".to_string());
            argv.extend(files.iter().cloned());
            Ok(one(argv, "file", files))
        }
        _ => Ok(one(argv, "project", vec![])),
    }
}

fn swift(
    tree: &Tree,
    selection: &Selection,
    kind: VerifyKind,
    mut argv: Vec<String>,
    filter: Option<&str>,
) -> Result<Command, NoCommand> {
    let package = tree.has(&join(&selection.project, "Package.swift"));
    match kind {
        VerifyKind::Test if !package => match filter {
            Some(_) => Err(unsupported(
                "an Xcode scheme's tests take no name filter here",
            )),
            None => all_tests(selection, argv, None),
        },
        VerifyKind::Test if filter.is_none() && !selection.whole && !selection.tests.is_empty() => {
            let targets = vec(&selection.tests);
            argv.extend(
                targets
                    .iter()
                    .flat_map(|target| strs(&["--filter", target])),
            );
            Ok(Command {
                tests: targets.clone(),
                ..one(argv, "test target", targets)
            })
        }
        VerifyKind::Test => all_tests(selection, argv, filter),
        VerifyKind::Lint | VerifyKind::Format if !selection.whole => {
            let files = changed_files(selection)?;
            if kind == VerifyKind::Format {
                replace(&mut argv, ".", files.clone());
            } else {
                argv.extend(files.iter().cloned());
            }
            Ok(one(argv, "file", files))
        }
        _ => Ok(one(argv, "project", vec![])),
    }
}
