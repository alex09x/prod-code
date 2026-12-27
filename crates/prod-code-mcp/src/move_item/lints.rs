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

use super::check::Finding;
use super::execute::{Job, Written};
use super::rust_syntax::{range, unwrapped};
use super::visibility::with_conditions;
use super::world::{World, scopes};
use ra_ap_syntax::{AstNode, ast};
use std::collections::{BTreeMap, BTreeSet};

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

/// What the modules around the item allowed in its old place.
fn known(job: &Job) -> BTreeSet<String> {
    let world = World::new(&job.plan.graph, BTreeMap::new(), &[]);
    let owner = &job.plan.from[0];
    let path = &owner.module.segments;
    let mut all = BTreeSet::new();
    for end in 0..=path.len() {
        for place in world.places(&owner.identity, &path[..end]) {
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
            all.extend(outer.chain(inner).flat_map(|it| allowed(&it)));
        }
    }
    all
}

/// Lets the item and its imports go on doing what was allowed in the old file. True when the compiler
/// has told of something such.
pub(super) fn kept(job: &Job, written: &mut Written, found: &[Finding]) -> bool {
    let imports = of_imports(job, written, found);
    of_item(job, written, found) || imports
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
    let is_lint = |it: &&str| !it.is_empty() && it.chars().all(|it| it.is_lowercase() || it == '_');
    let told: BTreeSet<&str> = own.map(|it| it.code.as_str()).filter(is_lint).collect();
    if told.is_empty() {
        return false;
    }
    let known = known(job);
    let wanted = told
        .into_iter()
        .filter(|lint| known.iter().any(|it| covers(it, lint)));
    let wanted: Vec<&str> = wanted.collect();
    if wanted.is_empty() {
        return false;
    }
    let line = format!("#[allow({})]", wanted.join(", "));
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
    use super::{allowed, covers};

    #[test]
    fn an_attribute_tells_which_lints_it_allows() {
        assert_eq!(
            allowed("#![allow(dead_code, clippy::all)]"),
            ["dead_code", "clippy::all"]
        );
        assert_eq!(allowed("#[expect(unused, reason = \"later\")]"), ["unused"]);
        assert!(allowed("#![deny(unused)]").is_empty());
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
