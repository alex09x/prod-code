/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The end of a move: the check of what it would write, and the writing.

use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use anyhow::Result;

use crate::diagnostics::DocDiagnostic;
use crate::move_item::Move;
use crate::parameter_object::Language;

use super::new_folder::NewFolder;
use super::specifiers::{display, module_display_name};
use super::uses::MAX_CHECKED;

/// What a move would write.
#[derive(Default)]
pub(super) struct Plan {
    pub name: String,
    /// The type that it is in, `Shop.Basket` for a member in Swift.
    pub member_of: Option<String>,
    pub moved_lines: usize,
    pub texts: BTreeMap<PathBuf, String>,
    pub notes: Vec<String>,
    /// What does not work after it, as far as the files tell.
    pub problems: Vec<String>,
    /// The files that use the item and stay as they are.
    pub untouched: Vec<PathBuf>,
    /// The modules that an import finds although the type checker can say that it does not.
    pub known: BTreeSet<String>,
}

/// `src/a.ts:2` of "it is gone (src/a.ts:2:10)".
fn line_of(problem: &str) -> Option<&str> {
    let place = problem.rsplit_once('(')?.1.strip_suffix(')')?;
    Some(place.rsplit_once(':')?.0)
}

pub(super) async fn finish(
    remote: SocketAddr,
    root: &Path,
    (file, target): (&Path, &Path),
    plan: Plan,
    apply: bool,
    force: bool,
) -> Result<Move> {
    let Plan {
        name,
        member_of,
        moved_lines,
        texts,
        mut notes,
        problems,
        mut untouched,
        known,
    } = plan;
    if untouched.len() > MAX_CHECKED {
        notes.push(format!(
            "{} files use `{name}` and were not changed; the first {MAX_CHECKED} of them were checked",
            untouched.len()
        ));
        untouched.truncate(MAX_CHECKED);
    }
    // No server here reads a component of Vue, a page or a program without an ending.
    let is_code = |path: &PathBuf| Language::of(path).is_some();
    untouched.retain(is_code);
    let edits = texts
        .iter()
        .filter(|(path, _)| is_code(path))
        .map(|(path, text)| (path.clone(), text.clone()));
    let edits: Vec<(PathBuf, String)> = edits.collect();
    let folder = NewFolder::make(remote, root, target).await;
    let reports = crate::diagnostics::validate_texts(remote, root, &edits, &untouched).await;
    if let Some(folder) = folder {
        folder.remove().await;
    }
    let reports = reports?;
    let lang = Language::of(file).unwrap_or(Language::TypeScript);
    // The planner knows itself which imports work. These are rules of taste, and on by default.
    let is_taste =
        |code: &str| ["reportImportCycles", "reportImplicitRelativeImport"].contains(&code);
    let has_taste = lang != Language::Python || super::py::has_settings(file, root);
    let is_error = |d: &DocDiagnostic| {
        // `Import "shop.a" could not be resolved` and `Cannot find module './a'`.
        let quote = match d.code.as_deref() {
            Some("reportMissingImports") => Some('"'),
            Some("2307" | "2792") => Some('\''),
            _ => None,
        };
        let module = quote.and_then(|it| d.message.split(it).nth(1));
        let is_found = module.is_some_and(|it| known.contains(it));
        let is_taste = !has_taste && d.code.as_deref().is_some_and(is_taste);
        d.severity == "error" && !is_found && !is_taste
    };
    let items = reports
        .iter()
        .flat_map(|it| it.items.iter().map(move |d| (&it.file, d)));
    let mut items: Vec<_> = items.filter(|(_, d)| is_error(d)).collect();
    // What was wrong before is none of the move, also in a line that it changes. The new file has
    // the item of the old one too.
    let (new, mut had) = (display(root, target), BTreeMap::new());
    let files: BTreeSet<String> = items.iter().map(|(file, _)| (*file).clone()).collect();
    for shown in files {
        let own = root.join(&shown);
        let both = [own.as_path(), file];
        let both = if shown == new { &both[..] } else { &both[..1] };
        let mut before: Vec<DocDiagnostic> = Vec::new();
        for file in both.iter().filter(|it| it.exists()) {
            let report = crate::diagnostics::diagnostics(remote, root, file).await;
            let items = report.map(|it| it.items).unwrap_or_default().into_iter();
            before.extend(items.filter(|it| it.severity == "error"));
        }
        had.insert(shown, before);
    }
    items.retain(|(file, d)| {
        let Some(had) = had.get_mut(*file) else {
            return true;
        };
        let same = |it: &DocDiagnostic| it.message == d.message && it.code == d.code;
        // One before accounts for one after.
        let same = had.iter().position(same);
        same.map(|at| had.swap_remove(at)).is_none()
    });
    let errors = items.into_iter().map(|(file, d)| {
        let code = d
            .code
            .as_deref()
            .map(|it| format!(" [{it}]"))
            .unwrap_or_default();
        let message = d.message.lines().next().unwrap_or("");
        format!("{message}{code} ({file}:{}:{})", d.line, d.col)
    });
    let mut errors: Vec<String> = errors.collect();
    // The server says it with more words.
    let is_told = |problem: &String| {
        let line = line_of(problem);
        line.is_some() && errors.iter().any(|it| line_of(it) == line)
    };
    // They say why, and what the server says is what comes of it.
    let mut told: Vec<String> = problems.into_iter().filter(|it| !is_told(it)).collect();
    told.append(&mut errors);
    let diagnostics = told;

    let target_existed = target.exists();
    if apply {
        anyhow::ensure!(
            diagnostics.is_empty() || force,
            "the move does not compile ({} error(s)); nothing was written. Fix the request, or \
             pass `force: true` to write it anyway:\n  {}",
            diagnostics.len(),
            diagnostics.join("\n  ")
        );
        let edit = crate::signature::whole_file_edit(&texts);
        crate::refactor::apply_workspace_edit(root, &edit)?;
    }

    let to_module = module_display_name(target, root, lang);
    let new_path = match (lang, &member_of) {
        (Language::Python | Language::Go, _) => format!("{to_module}.{name}"),
        (Language::Swift, Some(path)) => format!("{path}.{name}"),
        (Language::Swift, None) => name.clone(),
        _ => format!("{to_module}::{name}"),
    };
    let created = (!target_existed).then(|| (display(root, target), String::new()));
    let texts = texts
        .into_iter()
        .map(|(path, text)| (path.to_string_lossy().into_owned(), text));
    Ok(Move {
        symbol: name,
        root: root.to_path_buf(),
        from: display(root, file),
        from_module: module_display_name(file, root, lang),
        to: display(root, target),
        to_module,
        new_path,
        moved_lines,
        rewritten: texts.collect(),
        imports: notes,
        left_alone: Vec::new(),
        unmatched: Vec::new(),
        diagnostics,
        unchecked: None,
        applied: apply,
        created,
        others: None,
        had_by: None,
    })
}
