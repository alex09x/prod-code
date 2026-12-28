/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! `unsafe` code that goes below a module with `#![forbid(unsafe_code)]`. The compiler tells of it where
//! the node compiles the code. A build for another feature or platform would fail later.

use super::{around, conditional};
use crate::move_item::execute::{Job, Written};
use crate::move_item::rust_syntax::unwrapped;
use crate::move_item::world::World;
use ra_ap_syntax::{AstNode, Edition, SyntaxNode, ast};
use std::path::{Path, PathBuf};

/// `forbid` of `#![forbid(unsafe_code)]`, or of the same in a `cfg_attr`.
fn level(attribute: &str) -> Option<String> {
    let text = conditional(attribute).map_or(attribute.to_string(), |(_, rest)| rest);
    let text: String = text.split_whitespace().collect();
    let text = text.trim_start_matches(['#', '!', '[']);
    let (word, list) = text.split_once('(')?;
    let mut lints = list.split(')').next()?.split(',');
    let is_level = matches!(word, "allow" | "expect" | "warn" | "deny" | "forbid");
    (is_level && lints.any(|it| it == "unsafe_code")).then(|| word.to_string())
}

/// The attribute that keeps a module from having `unsafe` code, with its file. The nearest one counts,
/// and nothing below `forbid` can allow it again.
fn denied(world: &World, identity: &str, module: &[String]) -> Option<(PathBuf, String)> {
    let mut found: Option<(PathBuf, String, String)> = None;
    for (file, attribute) in around(world, identity, module) {
        let is_last = found.as_ref().is_some_and(|(.., it)| it == "forbid");
        if let Some(level) = level(&attribute).filter(|_| !is_last) {
            found = Some((file, attribute, level));
        }
    }
    let found = found.filter(|(.., it)| matches!(it.as_str(), "deny" | "forbid"));
    found.map(|(file, attribute, _)| (file, attribute))
}

/// Whether the code has something that the lint tells of.
fn has_unsafe(tree: &SyntaxNode) -> bool {
    tree.descendants().any(|it| {
        let token = if let Some(it) = ast::BlockExpr::cast(it.clone()) {
            it.unsafe_token()
        } else if let Some(it) = ast::Impl::cast(it.clone()) {
            it.unsafe_token()
        } else if let Some(it) = ast::Trait::cast(it.clone()) {
            it.unsafe_token()
        } else {
            let of_others = it
                .ancestors()
                .any(|it| ast::ExternBlock::can_cast(it.kind()));
            let own = ast::Fn::cast(it).filter(|_| !of_others);
            own.and_then(|it| it.unsafe_token())
        };
        token.is_some()
    })
}

/// Why what moves cannot stand in its new place, when that denies `unsafe` code and the old one did not.
pub(in crate::move_item) fn unsafe_code(job: &Job, written: &Written) -> Vec<String> {
    let (before, after) = (job.plan.before(), job.plan.after(&written.texts));
    let (from, to) = (&job.plan.from[0], &job.plan.to[0]);
    let told = |file: &Path, by: (PathBuf, String)| {
        let (called, of) = (job.called(file), job.called(&by.0));
        format!("{of} has `{}`, and {called} has `unsafe` code", by.1)
    };
    let tree = |text: &str, edition: Edition| unwrapped(text, edition).tree.syntax().clone();
    if job.plan.later.is_none() {
        let was = denied(&before, &from.identity, &from.module.segments);
        let is = denied(&after, &to.identity, &to.module.segments).filter(|_| was.is_none());
        let is = is.filter(|_| has_unsafe(&tree(&written.item, job.edition)));
        let is = is.map(|(file, it)| {
            let of = job.called(&file);
            format!("{of} has `{it}`, and `{}` has `unsafe` code", job.name)
        });
        return is.into_iter().collect();
    }
    let mut found = Vec::new();
    for (new, old) in job.plan.moved() {
        let module = |world: &World, file: &Path| {
            let mut own = world.nodes_of(file).filter(|it| it.scope.start == 0);
            own.next().map(|it| it.module.segments.clone())
        };
        let Some((was, is)) = module(&before, &old).zip(module(&after, &new)) else {
            continue;
        };
        let is = denied(&after, &to.identity, &is);
        let is = is.filter(|_| denied(&before, &from.identity, &was).is_none());
        let text = after.text(&new).unwrap_or_default();
        let is = is.filter(|_| has_unsafe(&tree(&text, job.edition)));
        found.extend(is.map(|it| told(&new, it)));
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_attribute_tells_its_level_of_unsafe_code() {
        for (attribute, wanted) in [
            ("#![forbid(unsafe_code)]", Some("forbid")),
            ("#![deny(missing_docs, unsafe_code)]", Some("deny")),
            ("#[allow( unsafe_code )]", Some("allow")),
            (
                "#![cfg_attr(not(test), forbid(unsafe_code))]",
                Some("forbid"),
            ),
            ("#![deny(unsafe_op_in_unsafe_fn)]", None),
            ("#[cfg(unix)]", None),
        ] {
            assert_eq!(level(attribute).as_deref(), wanted, "{attribute}");
        }
    }

    #[test]
    fn a_type_of_an_unsafe_function_is_no_unsafe_code() {
        let has = |text: &str| has_unsafe(unwrapped(text, Edition::CURRENT).tree.syntax());
        assert!(!has(
            "type Take = unsafe extern \"C\" fn(u8);\nfn f(it: Take) {}\n"
        ));
        assert!(!has(
            "extern \"C\" {\n    pub unsafe fn close(it: i32) -> i32;\n}\n"
        ));
        for text in [
            "fn f() {\n    unsafe { g() }\n}\n",
            "pub unsafe fn f() {}\n",
            "unsafe impl Send for Shelf {}\n",
            "unsafe trait Take {}\n",
        ] {
            assert!(has(text), "{text}");
        }
    }
}
