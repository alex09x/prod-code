/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Imports of Python modules that the proposal itself creates (#2381).
//!
//! basedpyright looks an imported module up on disk. One that only an open document holds is
//! reported as missing, and everything typed by it is unknown. When a proposal creates such a
//! module, its command line runs over the proposed files in a shadow of the workspace copy, and
//! that answer takes the place of the language server's.

use anyhow::{Context, Result, ensure};
use serde_json::{Value, json};
use std::collections::BTreeMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::budget::ValidationBudget;
use crate::diagnostics::filter::refresh_hallucinations;
use crate::diagnostics::parse::parse_items;
use crate::diagnostics::types::{DiagnosticsReport, DocDiagnostic};
use crate::shadow::{HypothesisEdit, HypothesisSpec, relative_edit_path, run_shadow};

#[cfg(test)]
#[path = "created_modules_tests.rs"]
mod tests;

const TIMEOUT_SECS: u64 = 60;

/// Runs with the interpreter the language server uses: that of the nearest virtual environment.
const SCRIPT: &str = r#"d=$PWD
while :; do
  for v in .venv venv; do
    if [ -f "$d/$v/bin/python" ]; then set -- --pythonpath "$d/$v/bin/python" "$@"; break 2; fi
  done
  [ "$d" = / ] && break
  d=$(dirname "$d")
done
if command -v basedpyright >/dev/null 2>&1; then exec basedpyright --outputjson "$@"; fi
exec pyright --outputjson "$@""#;

/// Checks the Python files again when one of them imports a module the proposal creates. When
/// that is not possible, those imports are reported as not checked.
pub(super) async fn recheck(
    remote: SocketAddr,
    root: &Path,
    edits: &[(PathBuf, String)],
    reports: &mut [DiagnosticsReport],
    budget: &ValidationBudget,
) {
    let created = created_modules(root, edits);
    if created.is_empty() {
        return;
    }
    let mut projects: BTreeMap<Option<String>, Vec<usize>> = BTreeMap::new();
    for (i, report) in reports.iter().enumerate() {
        if is_python(Path::new(&report.file)) {
            let (project, _) = crate::sync::engine_project(root, &root.join(&report.file));
            projects.entry(project).or_default().push(i);
        }
    }
    for (project, files) in projects {
        let awaits = |i: &usize| reports[*i].items.iter().any(|d| names_created(d, &created));
        if !files.iter().any(awaits) {
            continue;
        }
        let names: Vec<String> = files.iter().map(|&i| reports[i].file.clone()).collect();
        let answers = budget
            .run(
                Duration::from_secs(TIMEOUT_SECS + 10),
                "checking imports of new modules",
                check(remote, root, project.as_deref(), &names, edits),
            )
            .await;
        match answers {
            Ok(answers) => {
                for (&i, answer) in files.iter().zip(answers) {
                    reports[i] = answer;
                }
            }
            Err(error) => {
                for i in files {
                    leave_unchecked(&mut reports[i], &created, &error);
                }
            }
        }
    }
}

fn is_python(path: &Path) -> bool {
    path.extension()
        .is_some_and(|ext| ext == "py" || ext == "pyi")
}

/// The last names the new modules can be imported by: the file's own, and those of its folders,
/// which can be new as well.
fn created_modules(root: &Path, edits: &[(PathBuf, String)]) -> Vec<String> {
    let mut names = Vec::new();
    for (file, _) in edits {
        let path = root.join(file);
        if !is_python(&path) || path.exists() {
            continue;
        }
        let relative = path.strip_prefix(root).unwrap_or(&path).with_extension("");
        names.extend(
            relative
                .components()
                .map(|part| part.as_os_str().to_string_lossy().into_owned())
                .filter(|name| name != "__init__"),
        );
    }
    names
}

/// Whether `d` says that an import did not find one of `created`: `Import "pkg.prices" could not
/// be resolved`, or `"prices" is unknown import symbol` for `from pkg import prices`.
fn names_created(d: &DocDiagnostic, created: &[String]) -> bool {
    let missing = d.code.as_deref() == Some("reportMissingImports")
        || d.message.contains("is unknown import symbol");
    let name = d.message.split('"').nth(1).unwrap_or("");
    let last = name.rsplit('.').next().unwrap_or("");
    missing && created.iter().any(|module| module == last)
}

/// The longest report that is read. Every warning of the files is in it, and the strictest rules are
/// on by default.
const REPORT_BYTES: usize = 16 << 20;

/// What the command line says of `files`, in their order.
async fn check(
    remote: SocketAddr,
    root: &Path,
    project: Option<&str>,
    files: &[String],
    edits: &[(PathBuf, String)],
) -> Result<Vec<DiagnosticsReport>> {
    let spec = HypothesisSpec {
        name: "proposed".to_string(),
        edits: edits
            .iter()
            .map(|(file, text)| {
                Ok(HypothesisEdit {
                    relative_path: relative_edit_path(root, file)?,
                    text: Some(text.clone()),
                })
            })
            .collect::<Result<_>>()?,
    };
    let mut command: Vec<String> = ["sh", "-c", SCRIPT, "sh"].map(str::to_string).into();
    for file in files {
        let inside = match project {
            Some(project) => Path::new(file).strip_prefix(project)?,
            None => Path::new(file),
        };
        command.push(format!("./{}", inside.display()));
    }
    let outcome = run_shadow(
        remote,
        root,
        project,
        std::slice::from_ref(&spec),
        command,
        Vec::new(),
        TIMEOUT_SECS,
        1,
        REPORT_BYTES,
        false,
    )
    .await?;
    let result = outcome.results.first().context("no result came back")?;
    if let Some(error) = &result.error {
        anyhow::bail!("{error}");
    }
    ensure!(!result.timed_out, "it took more than {TIMEOUT_SECS} s");
    ensure!(
        result.output_len <= REPORT_BYTES as u64,
        "its report has {} MB, too much to be read",
        result.output_len >> 20
    );
    answers(&result.output, files)
}

/// The reports in the JSON that `basedpyright --outputjson` prints. Its ranges are those of the
/// language server protocol.
fn answers(output: &str, files: &[String]) -> Result<Vec<DiagnosticsReport>> {
    let start = output.find('{').context("basedpyright gave no report")?;
    let answer: Value = serde_json::Deserializer::from_str(&output[start..])
        .into_iter()
        .next()
        .context("basedpyright gave no report")?
        .context("the report of basedpyright could not be read")?;
    let found = answer["generalDiagnostics"]
        .as_array()
        .context("the report of basedpyright has no diagnostics")?;
    let analyzed = answer["summary"]["filesAnalyzed"].as_u64().unwrap_or(0);
    ensure!(analyzed > 0, "basedpyright analyzed no file");
    let report = |file: &String| {
        let suffix = format!("/{file}");
        let items: Vec<Value> = found
            .iter()
            .filter(|d| d["file"].as_str().is_some_and(|f| f.ends_with(&suffix)))
            .map(|d| {
                let severity = match d["severity"].as_str() {
                    Some("error") => 1,
                    Some("warning") => 2,
                    _ => 3,
                };
                // What is said about a file as a whole has no place.
                let start = json!({"line": 0, "character": 0});
                let range = match d["range"].is_null() {
                    true => json!({"start": start, "end": start}),
                    false => d["range"].clone(),
                };
                json!({
                    "severity": severity, "code": d["rule"], "message": d["message"],
                    "range": range, "source": "basedpyright",
                })
            })
            .collect();
        parse_items(file, &json!({"kind": "full", "items": items}))
    };
    Ok(files.iter().map(report).collect())
}

/// Says of each import of a new module in `report` that nobody checked it.
fn leave_unchecked(report: &mut DiagnosticsReport, created: &[String], error: &anyhow::Error) {
    for item in &mut report.items {
        if names_created(item, created) {
            item.severity = "error".to_string();
            item.code = Some("prod-code-validation-incomplete".to_string());
            item.message = format!(
                "not checked: the proposal creates the imported module, and basedpyright could \
                 not be run over the proposed files: {error:#}"
            );
        }
    }
    let count = |severity: &str| {
        let of = |d: &&DocDiagnostic| d.severity == severity;
        report.items.iter().filter(of).count()
    };
    (report.errors, report.warnings) = (count("error"), count("warning"));
    refresh_hallucinations(report);
}
