/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Imports of one path under several conditions.

use super::Wanted;
use crate::move_item::rust_syntax::{Condition, condition_of};

/// The imports without those that another one makes needless: the same path under fewer conditions,
/// or one for `unix` and one for `not(unix)`.
pub(super) fn merged(imports: Vec<Wanted>) -> Vec<Wanted> {
    let mut all: Vec<Wanted> = Vec::new();
    for mut one in imports {
        while let Some(at) = all
            .iter()
            .position(|it| it.path == one.path && it.name == one.name && both(it, &one).is_some())
        {
            let conditions = both(&all[at], &one).unwrap_or_default();
            let known = all.remove(at);
            one = Wanted {
                conditions,
                ..known
            };
        }
        all.push(one);
    }
    // A type for each branch of `cfg_if!` is there for all builds together.
    let mut at = 0;
    while at < all.len() {
        let is_same = |it: &Wanted| it.path == all[at].path && it.name == all[at].name;
        let same = (at..all.len()).filter(|it| is_same(&all[*it]));
        let same: Vec<usize> = same.collect();
        let each: Vec<&[String]> = same
            .iter()
            .map(|it| all[*it].conditions.as_slice())
            .collect();
        if let Some(conditions) = common(&each) {
            all[at].conditions = conditions;
            for index in same.into_iter().skip(1).rev() {
                all.remove(index);
            }
        }
        at += 1;
    }
    all
}

/// The conditions that all of them have, when each build with those meets one of them.
fn common(each: &[&[String]]) -> Option<Vec<String>> {
    let (first, others) = each.split_first()?;
    let common = first.iter();
    let common = common.filter(|it| others.iter().all(|own| own.contains(it)));
    let common: Vec<String> = common.cloned().collect();
    let any = each
        .iter()
        .fold(Condition::False, |any, it| any.or(&condition_of(it)));
    condition_of(&common).implies(&any).then_some(common)
}

/// The conditions under which one of the two is there, when a line can say that.
fn both(one: &Wanted, other: &Wanted) -> Option<Vec<String>> {
    let without = |one: &Wanted, other: &Wanted| -> Vec<String> {
        let own = one.conditions.iter();
        own.filter(|it| !other.conditions.contains(it))
            .cloned()
            .collect()
    };
    match (
        without(one, other).as_slice(),
        without(other, one).as_slice(),
    ) {
        ([], _) => Some(one.conditions.clone()),
        (_, []) => Some(other.conditions.clone()),
        ([a], [b]) if negated(a).as_ref() == Some(b) || negated(b).as_ref() == Some(a) => {
            let mut common = one.conditions.clone();
            common.retain(|it| it != a);
            Some(common)
        }
        _ => None,
    }
}

/// `#[cfg(not(unix))]` for `#[cfg(unix)]`.
pub(in crate::move_item) fn negated(condition: &str) -> Option<String> {
    let inside = condition.split_once('(')?.1.rsplit_once(')')?.0;
    Some(format!("#[cfg(not({}))]", inside.trim()))
}
