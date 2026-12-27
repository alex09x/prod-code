/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What several `#[cfg(..)]` say together.

use super::configuration::{Condition, module};
use ra_ap_syntax::{AstNode, ast};

/// What the attributes `#[cfg(..)]` ask for together.
pub(crate) fn of(conditions: &[String]) -> Condition {
    if conditions.is_empty() {
        return Condition::True;
    }
    let text = format!("{}\nmod it;", conditions.concat());
    let tree = super::parse(&text, ra_ap_syntax::Edition::CURRENT);
    let mut modules = tree.syntax().children().filter_map(ast::Module::cast);
    modules
        .next()
        .map_or(Condition::True, |it| module(&it).condition)
}

/// Whether no build has both of what is there under these conditions.
pub(crate) fn exclude(one: &[String], other: &[String]) -> bool {
    are_apart(&of(one), &of(other))
}

/// The same for two conditions that have been read.
pub(crate) fn are_apart(one: &Condition, other: &Condition) -> bool {
    one.and(other).implies(&Condition::False)
}

/// `#[cfg(not(..))]` for the builds that lack one of these conditions. `None` when there are none such,
/// or when no line can say it.
pub(crate) fn opposite(conditions: &[String]) -> Option<String> {
    let all = of(conditions);
    let is_plain = all != Condition::True && all.is_plain();
    is_plain.then(|| format!("#[cfg({})]", all.not()))
}

/// Whether no build has what is there under all of these conditions.
pub(crate) fn is_never(conditions: &[String]) -> bool {
    of(conditions).implies(&Condition::False)
}

/// The `conditions` without those that the others say already, or what is `known` there:
/// `any(unix, windows)` beside `unix`.
pub(crate) fn without_implied(conditions: Vec<String>, known: &[String]) -> Vec<String> {
    let mut left = conditions;
    let mut at = 0;
    while at < left.len() {
        let one = left.remove(at);
        let others = [known, left.as_slice()].concat();
        if !of(&others).implies(&of(std::slice::from_ref(&one))) {
            left.insert(at, one);
            at += 1;
        }
    }
    left
}
