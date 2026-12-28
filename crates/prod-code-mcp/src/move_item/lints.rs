/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The lints that the old module allows for all of its code. The item goes on having that.

mod denied;

use super::check::Finding;
use super::execute::{Job, Written};
use super::rust_syntax::{line_start, range, unwrapped};
use super::visibility::with_conditions;
use super::world::{World, scopes};
pub(super) use denied::unsafe_code;
use ra_ap_syntax::{AstNode, ast};
use std::collections::BTreeSet;
use std::path::PathBuf;

/// Those of `unused` that have other names.
const UNUSED: [&str; 6] = [
    "dead_code",
    "unreachable_code",
    "unreachable_patterns",
    "path_statements",
    "redundant_semicolons",
    "map_unit_fn",
];

/// Those that are called so and are not among them.
const NOT_UNUSED: [&str; 5] = [
    "unused_crate_dependencies",
    "unused_import_braces",
    "unused_lifetimes",
    "unused_qualifications",
    "unused_results",
];

const STYLE: [&str; 3] = [
    "non_camel_case_types",
    "non_snake_case",
    "non_upper_case_globals",
];

/// Whether `allow(known)` is one for the lint.
fn covers(known: &str, lint: &str) -> bool {
    match known {
        "warnings" => true,
        "unused" => {
            let is_so = lint.starts_with("unused_") && !NOT_UNUSED.contains(&lint);
            is_so || UNUSED.contains(&lint)
        }
        "nonstandard_style" | "bad_style" => STYLE.contains(&lint),
        _ => known == lint,
    }
}

/// The condition and the rest of `#![cfg_attr(not(unix), allow(dead_code))]`.
fn conditional(attribute: &str) -> Option<(String, String)> {
    let text = attribute.trim_start_matches(['#', '!', '[', ' ']);
    let inside = text
        .strip_prefix("cfg_attr")?
        .trim_start()
        .strip_prefix('(')?;
    let mut depth = 0;
    let comma = inside.char_indices().find(|(_, it)| {
        match it {
            '(' => depth += 1,
            ')' => depth -= 1,
            _ => {}
        }
        depth == 0 && *it == ','
    })?;
    let (condition, rest) = inside.split_at(comma.0);
    let rest = rest[1..].trim();
    Some((condition.trim().to_string(), rest.to_string()))
}

/// The lints that an attribute allows, each with the condition for that.
fn allowed_when(attribute: &str) -> Vec<(String, Option<String>)> {
    match conditional(attribute) {
        Some((condition, rest)) => {
            let all = allowed(&rest).into_iter();
            all.map(|it| (it, Some(condition.clone()))).collect()
        }
        None => allowed(attribute)
            .into_iter()
            .map(|it| (it, None))
            .collect(),
    }
}

/// `dead_code` and `unused` of `#![allow(dead_code, unused)]`.
fn allowed(attribute: &str) -> Vec<String> {
    let text: String = attribute.split_whitespace().collect();
    let text = text.trim_start_matches(['#', '!', '[']);
    let list = ["allow(", "expect("].iter();
    let list = list.filter_map(|it| text.strip_prefix(it)).next();
    let list = list.and_then(|it| it.split(')').next()).unwrap_or_default();
    let names = list
        .split(',')
        .filter(|it| !it.is_empty() && !it.contains('='));
    names.map(String::from).collect()
}

/// The attributes of a module and of those around it, from the crate on, each with its file.
fn around(world: &World, identity: &str, path: &[String]) -> Vec<(PathBuf, String)> {
    let mut all = Vec::new();
    for end in 0..=path.len() {
        for place in world.places(identity, &path[..end]) {
            let modules = place.scope().items.iter();
            let below = path.get(end);
            let modules = modules.filter(|it| it.is_module && Some(&it.name) == below);
            let outer = modules.flat_map(|it| it.attributes.iter().cloned());
            let tree = unwrapped(&place.file.text, place.file.edition).tree;
            let inner = tree.syntax().descendants().filter_map(ast::Attr::cast);
            let inner = inner.filter(|it| {
                let around = it.syntax().parent();
                let is_top = place.index() == 0;
                it.excl_token().is_some()
                    && around.is_some_and(|it| match it.parent() {
                        None => is_top,
                        Some(_) => !is_top && range(&it) == place.scope().span,
                    })
            });
            let inner = inner.map(|it| it.syntax().text().to_string());
            let own: Vec<String> = inner.chain(outer).collect();
            let file = &place.file.owner.file;
            all.extend(own.into_iter().map(|it| (file.clone(), it)));
        }
    }
    all
}

/// What the modules around the item allowed in its old place.
fn known(job: &Job) -> BTreeSet<(String, Option<String>)> {
    let owner = &job.plan.from[0];
    let all = around(&job.plan.before(), &owner.identity, &owner.module.segments);
    all.iter().flat_map(|(_, it)| allowed_when(it)).collect()
}

/// Lets the item and its imports go on doing what was allowed in the old file. True when the compiler
/// has told of something such.
pub(super) fn kept(job: &Job, written: &mut Written, found: &[Finding]) -> bool {
    if job.plan.later.is_some() {
        return of_module(job, written, found);
    }
    let imports = of_imports(job, written, found);
    of_item(job, written, found) || imports
}

fn is_lint(code: &str) -> bool {
    !code.is_empty() && code.chars().all(|it| it.is_lowercase() || it == '_')
}

/// `#[allow(dead_code)]` for those of the lints that the old place of the code allowed.
fn line_for(job: &Job, told: BTreeSet<&str>) -> Option<String> {
    if told.is_empty() {
        return None;
    }
    let known = known(job);
    // One without a condition comes first.
    let when = |lint: &str| {
        known
            .iter()
            .find(|(it, _)| covers(it, lint))
            .map(|it| &it.1)
    };
    let when = |lint: &str| {
        let mut always = known.iter().filter(|it| it.1.is_none());
        let is_always = always.any(|(it, _)| covers(it, lint));
        if is_always { Some(&None) } else { when(lint) }
    };
    let first = told.iter().find_map(|it| when(it))?;
    let wanted = told.iter().filter(|it| when(it) == Some(first));
    let wanted: Vec<&str> = wanted.copied().collect();
    let allow = format!("allow({})", wanted.join(", "));
    Some(match first {
        Some(condition) => format!("#[cfg_attr({condition}, {allow})]"),
        None => format!("#[{allow}]"),
    })
}

/// The same for a module that has its files along: the `mod x;` for it gets the line.
fn of_module(job: &Job, written: &mut Written, found: &[Finding]) -> bool {
    let files: BTreeSet<_> = job.plan.moved().into_iter().map(|(new, _)| new).collect();
    let told = found.iter().filter(|it| files.contains(&it.file));
    let told: BTreeSet<&str> = told
        .map(|it| it.code.as_str())
        .filter(|it| is_lint(it))
        .collect();
    let Some(line) = line_for(job, told) else {
        return false;
    };
    let above = &job.plan.to[0];
    let after = job.plan.after(&written.texts);
    let mut spans = BTreeSet::new();
    for place in after.places(&above.identity, &above.module.segments) {
        let items = place.scope().items.iter();
        let own = items.filter(|it| it.is_module && it.name == job.name);
        let own = own.map(|it| (it.span.start, it.span.end));
        spans.extend(own.filter(|_| place.file.owner.file == above.file));
    }
    let Some(mut text) = after.text(&above.file).map(|it| it.to_string()) else {
        return false;
    };
    for (start, end) in spans.into_iter().rev() {
        let start = line_start(&text, start);
        let own = with_conditions(&text[start..end], std::slice::from_ref(&line), job.edition);
        let own = match text.contains("\r\n") {
            true => own.replace("\r\n", "\n").replace('\n', "\r\n"),
            false => own,
        };
        text.replace_range(start..end, &own);
    }
    if after.text(&above.file).is_some_and(|it| *it == *text) {
        return false;
    }
    let called = job.called(&above.file);
    written.notes.push(format!(
        "{called}: `mod {}` has `{line}`, as its old parent allows that for all of its code",
        job.name
    ));
    written.texts.insert(above.file.clone(), text);
    true
}

/// `#[allow(deprecated)] use crate::old::Old;`
fn of_imports(job: &Job, written: &mut Written, found: &[Finding]) -> bool {
    let text = written
        .texts
        .get(job.target)
        .filter(|_| !written.levels.is_empty());
    let Some(text) = text else { return false };
    let scopes = scopes(text, &[], job.edition);
    let uses = scopes.iter().flat_map(|it| &it.uses);
    let mut edits: BTreeSet<(usize, &String)> = BTreeSet::new();
    for it in found.iter().filter(|it| it.file == job.target) {
        let Some(at) = crate::signature::offset_of(text, it.line, it.column) else {
            continue;
        };
        for one in uses.clone().filter(|it| it.span.contains(&at)) {
            let path = one.parts.join("::");
            let own = written.levels.iter().filter(|(of, _)| *of == path);
            let own = own.flat_map(|(_, levels)| levels);
            let own = own.filter(|level| {
                let known = allowed(level);
                !one.attributes.contains(level) && known.iter().any(|known| covers(known, &it.code))
            });
            edits.extend(own.map(|it| (one.visibility_at, it)));
        }
    }
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let mut out = text.clone();
    for (at, level) in edits.into_iter().rev() {
        out.insert_str(at, &format!("{level}{ending}"));
    }
    let is_any = out != *text;
    written.texts.insert(job.target.to_path_buf(), out);
    is_any
}

/// "function `take` is never used"
fn of_item(job: &Job, written: &mut Written, found: &[Finding]) -> bool {
    let lines = written.lines_of_item(job.target);
    let own = found
        .iter()
        .filter(|it| it.file == job.target && lines.contains(&it.line));
    let told = own.map(|it| it.code.as_str()).filter(|it| is_lint(it));
    let Some(line) = line_for(job, told.collect()) else {
        return false;
    };
    let item = with_conditions(&written.item, std::slice::from_ref(&line), job.edition);
    let is_done = written.change_item(job.target, item);
    if is_done {
        written.notes.push(format!(
            "{}: `{}` has `{line}`, as its old module allows that for all of its code",
            job.called(job.target),
            job.name
        ));
    }
    is_done
}

#[cfg(test)]
mod tests {
    use super::{allowed, allowed_when, covers};

    #[test]
    fn an_attribute_tells_which_lints_it_allows() {
        assert_eq!(
            allowed("#![allow(dead_code, clippy::all)]"),
            ["dead_code", "clippy::all"]
        );
        assert_eq!(allowed("#[expect(unused, reason = \"later\")]"), ["unused"]);
        assert!(allowed("#![deny(unused)]").is_empty());
        let when = allowed_when("#![cfg_attr(not(any(unix, wasm)), allow(dead_code))]");
        let condition = Some("not(any(unix, wasm))".to_string());
        assert_eq!(when, [("dead_code".to_string(), condition)]);
        assert!(allowed_when("#![cfg_attr(unix, deny(unused))]").is_empty());
        assert!(allowed("#[cfg(unix)]").is_empty());
        for (known, lint) in [
            ("unused", "dead_code"),
            ("unused", "unused_variables"),
            ("warnings", "deprecated"),
            ("nonstandard_style", "non_snake_case"),
            ("unsafe_code", "unsafe_code"),
        ] {
            assert!(covers(known, lint), "{known} has {lint}");
        }
        assert!(!covers("unused", "unused_results") && !covers("dead_code", "unused_mut"));
    }
}
