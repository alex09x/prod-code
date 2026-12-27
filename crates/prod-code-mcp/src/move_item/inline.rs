/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! An inline module, `mod tests { .. }`, that gets a file of its own.

use super::execute::{Job, Written};
use super::rust_syntax::{item_at, line_start, range};
use super::types::ModulePath;
use ra_ap_syntax::ast::HasName;
use ra_ap_syntax::{AstNode, AstToken, Edition, ast};
use std::collections::BTreeMap;
use std::ops::Range;
use std::path::Path;

/// Writes the body of the module that `job` moves to its new file, and `mod tests;` in its place.
/// `None` when the item is no such module.
pub(super) fn extracted(job: &Job) -> Option<Written> {
    let files = (job.file, job.target);
    let place = (job.line, job.name.as_str());
    let (source, target) = split(job.source, place, files, job.edition)?;
    let notice = job.plan.target_text.as_str();
    let ending = if notice.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let target = match notice.is_empty() {
        true => target,
        false => format!("{notice}{ending}{target}"),
    };
    let from = &job.plan.from[0].module;
    let segments = from.segments.iter().chain([&job.name]).cloned();
    let both = (job.called(job.target), job.called(job.file));
    let texts = [(job.file, source), (job.target, target)];
    let item = super::item::cut(job.source, job.start, job.end).1;
    Some(Written {
        texts: BTreeMap::from(texts.map(|(file, text)| (file.to_path_buf(), text))),
        item,
        module: Some(ModulePath {
            krate: from.krate.clone(),
            segments: segments.collect(),
        }),
        created: Some(both),
        ..Written::default()
    })
}

/// The two files when the inline module that is declared at `line` of `source` goes to `target`.
pub(super) fn split(
    source: &str,
    (line, name): (u32, &str),
    (file, target): (&Path, &Path),
    edition: Edition,
) -> Option<(String, String)> {
    let module = ast::Module::cast(item_at(source, line, Some(name), edition)?)?;
    let list = module.item_list()?;
    let whole = range(module.syntax());
    let body = range(list.syntax());
    let inside = body.start + 1..body.end - 1;
    let indent = &source[line_start(source, whole.start)..whole.start];
    let ending = if source.contains("\r\n") {
        "\r\n"
    } else {
        "\n"
    };
    let step = step_of(&source[inside.clone()], indent);
    let mut text = source[inside.clone()].to_string();
    let mut paths = super::needs::included(list.syntax(), (file, target));
    paths.sort_by_key(|(it, _)| std::cmp::Reverse(it.start));
    for (span, path) in paths {
        text.replace_range(span.start - inside.start..span.end - inside.start, &path);
    }
    let text = outdented(&text, &step, edition);
    let text = text.trim_start_matches(['\r', '\n']).trim_end();
    let visibility = module.syntax().children().find_map(ast::Visibility::cast);
    let word = usize::from(module.mod_token()?.text_range().start());
    let start = visibility.map_or(word, |it| range(it.syntax()).start);
    let path = path_attribute((file, target), &module);
    let path = path.map(|it| format!("#[path = \"{it}\"]{ending}{indent}"));
    let declaration = source[start..body.start].trim_end();
    let declaration = format!("{}{declaration};", path.unwrap_or_default());
    let mut rest = source.to_string();
    rest.replace_range(start..body.end, &declaration);
    Some((rest, format!("{text}{ending}")))
}

/// `text` without the blanks `step` in front of its lines. What stands in a text stays as it is.
pub(super) fn outdented(text: &str, step: &str, edition: Edition) -> String {
    let tree = super::rust_syntax::parse(text, edition);
    let texts = tree.syntax().descendants_with_tokens();
    let texts = texts.filter_map(|it| it.into_token()).filter(|it| {
        ast::String::can_cast(it.kind())
            || ast::ByteString::can_cast(it.kind())
            || ast::CString::can_cast(it.kind())
    });
    let texts: Vec<Range<usize>> = texts.map(|it| it.text_range().into()).collect();
    let (mut lines, mut at) = (Vec::new(), 0);
    for line in text.split_inclusive('\n') {
        let is_in_text = texts.iter().any(|it| it.start < at && at < it.end);
        lines.push(match line.strip_prefix(step) {
            _ if is_in_text => line,
            Some(rest) => rest,
            None if line.trim().is_empty() => line.trim_start_matches([' ', '\t']),
            None => line,
        });
        at += line.len();
    }
    lines.concat()
}

/// The blanks that every line of the body has in front: those of the module and one step more.
fn step_of(body: &str, indent: &str) -> String {
    let lines = body.lines().skip(1).filter(|it| !it.trim().is_empty());
    let blanks = lines.map(|it| &it[..it.len() - it.trim_start().len()]);
    let first = blanks.filter(|it| it.len() > indent.len());
    let first = first.min_by_key(|it| it.len());
    first.unwrap_or("    ").to_string()
}

/// `#[path = ".."]`, when the module would not be found in the new file without it.
fn path_attribute((file, target): (&Path, &Path), module: &ast::Module) -> Option<String> {
    let folder = file.parent()?;
    let stem = file.file_stem()?.to_str()?;
    let name = format!("{}.rs", module.name()?.text());
    let usual = match stem {
        "lib" | "main" | "mod" => folder.join(name),
        _ => folder.join(stem).join(name),
    };
    let mut attributes = module.syntax().children().filter_map(ast::Attr::cast);
    let has_path = attributes.any(|it| it.syntax().text().to_string().starts_with("#[path"));
    if target == usual || has_path {
        return None;
    }
    let below = target.strip_prefix(folder).ok();
    let below = below.and_then(|it| it.to_str());
    let below = below.map(|it| it.replace('\\', "/"));
    below.or_else(|| Some(target.file_name()?.to_str()?.to_string()))
}
