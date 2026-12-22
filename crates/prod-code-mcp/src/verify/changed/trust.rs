/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Which settings may choose a command. An edit made through this tool can change a project's
//! settings, and those then name commands nobody has looked at. A command that such an edit
//! configures is taken from the committed settings, or is not run.

use super::Request;
use super::plan::settings_files;
use super::select::Selection;
use super::tree::{Tree, join};
use crate::verify::run_config::RunConfig;
use crate::verify::types::{JsTestRunner, ProjectTools, PythonRuntime, VerifyKind};

pub(super) struct Trusted {
    pub tools: ProjectTools,
    /// The settings file that applies, and whether its committed text is used instead.
    settings: Option<(String, bool)>,
    /// The test script of `package.json` is one an edit wrote.
    script_changed: bool,
    package_json: String,
}

pub(super) fn tools(tree: &Tree, request: &Request, selection: &Selection) -> Trusted {
    let project = &selection.project;
    let mut tools = crate::verify::detect_tools_under(&tree.path(project), tree.root);
    let mut settings = None;
    tools.run = RunConfig::default();
    for file in settings_files(project) {
        let edited = request.edited.contains(&file);
        let text = if edited {
            tree.committed(&file)
        } else {
            tree.text(&file)
        };
        if let Some(text) = text {
            tools.run = RunConfig::parse(&text);
            settings = Some((file, edited));
            break;
        }
    }
    let package_json = join(project, "package.json");
    let script_changed = selection.language == "typescript"
        && request.edited.contains(&package_json)
        && test_script(tree.text(&package_json)) != test_script(tree.committed(&package_json));
    Trusted {
        tools,
        settings,
        script_changed,
        package_json,
    }
}

fn test_script(package: Option<String>) -> Option<String> {
    let package: serde_json::Value = serde_json::from_str(&package?).ok()?;
    Some(package.pointer("/scripts/test")?.as_str()?.to_string())
}

impl Trusted {
    /// Why a check of `kind` must not run.
    pub fn refusal(&self, kind: VerifyKind) -> Option<String> {
        let runs_script = kind == VerifyKind::Test
            && self.tools.js_tests == JsTestRunner::Script
            && !self.tools.run.has_command("typescript", kind);
        (self.script_changed && runs_script).then(|| {
            format!(
                "an edit made through this tool changed the test script in {}; run it once with code_test after looking at it, or commit it",
                self.package_json
            )
        })
    }

    /// What decided the command of a check.
    pub fn source(&self, language: &str, kind: VerifyKind) -> String {
        let run = &self.tools.run;
        if let Some((file, committed)) = &self.settings {
            let committed = if *committed {
                " as committed, since an edit made through this tool changed it"
            } else {
                ""
            };
            if run.has_command(language, kind) {
                return format!("{file} [commands.{language}]{committed}");
            }
            if language == "rust" && kind != VerifyKind::Format && run.sets_rust() {
                return format!("{file} [rust]{committed}");
            }
        }
        match (language, kind) {
            ("rust", VerifyKind::Format) => "the default, rustfmt".to_string(),
            ("rust", _) => "the default runner, Mitts".to_string(),
            ("python", _) => match &self.tools.python {
                PythonRuntime::Uv => "uv.lock".to_string(),
                PythonRuntime::Venv(path) => format!("the project's {path}"),
                PythonRuntime::System => "the node's python3".to_string(),
            },
            ("typescript", _) => format!("tools found through {}", self.package_json),
            ("cpp", _) => format!("the build files in {:?}", self.tools.cpp),
            _ => format!("the default for {language}"),
        }
    }
}
