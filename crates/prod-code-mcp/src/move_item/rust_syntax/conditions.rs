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
/// `any(unix, windows)` beside `unix`. Beside `not(unix)` it is `windows`.
pub(crate) fn without_implied(conditions: Vec<String>, known: &[String]) -> Vec<String> {
    let mut left = conditions;
    let mut at = 0;
    while at < left.len() {
        let one = left.remove(at);
        let others = of(&[known, left.as_slice()].concat());
        let own = of(std::slice::from_ref(&one));
        if !others.implies(&own) {
            let rest = match one.starts_with("#[cfg(") {
                true => given(own.clone(), &others),
                false => own.clone(),
            };
            let is_shorter = rest != own && rest.is_plain() && rest != Condition::False;
            left.insert(
                at,
                if is_shorter {
                    format!("#[cfg({rest})]")
                } else {
                    one
                },
            );
            at += 1;
        }
    }
    left
}

/// What is left to ask for where `known` is there: `any(all(not(unix), fast), wide)` is `wide` beside
/// `unix`.
fn given(one: Condition, known: &Condition) -> Condition {
    if known.implies(&one) {
        return Condition::True;
    }
    if are_apart(&one, known) {
        return Condition::False;
    }
    match one {
        Condition::Any(all) => {
            let all = all.into_iter().map(|it| given(it, known));
            all.fold(Condition::False, |any, it| any.or(&it))
        }
        Condition::All(all) => {
            let all = all.into_iter().map(|it| given(it, known));
            all.fold(Condition::True, |all, it| all.and(&it))
        }
        it => it,
    }
}

/// The conditions of what is there under those of the one or of the other.
pub(crate) fn either(one: &[String], other: &[String]) -> Vec<String> {
    let common = one.iter().filter(|it| other.contains(it));
    let common: Vec<String> = common.cloned().collect();
    let rest = |all: &[String]| {
        let own = all.iter().filter(|it| !common.contains(it));
        of(&own.cloned().collect::<Vec<_>>())
    };
    match rest(one).or(&rest(other)) {
        Condition::True => common,
        any => {
            let any = format!("#[cfg({any})]");
            [common.as_slice(), &[any]].concat()
        }
    }
}
