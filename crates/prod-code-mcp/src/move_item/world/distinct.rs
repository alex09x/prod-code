/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a name leads to, each thing once.

use super::target::Found;

/// `found` without the same thing under more conditions, or twice.
pub(crate) fn distinct(found: Vec<Found>) -> Vec<Found> {
    let mut all: Vec<(String, Found)> = Vec::new();
    for mut one in found {
        let mut seen: Vec<String> = Vec::new();
        one.conditions.retain(|it| {
            let is_new = !seen.contains(it);
            seen.push(it.clone());
            is_new
        });
        let key = one.target.key();
        let is_within = |one: &Found, other: &Found| {
            one.by == other.by
                && one
                    .conditions
                    .iter()
                    .all(|it| other.conditions.contains(it))
        };
        if all
            .iter()
            .any(|(it, other)| *it == key && is_within(other, &one))
        {
            continue;
        }
        all.retain(|(it, other)| *it != key || !is_within(&one, other));
        all.push((key, one));
    }
    all.into_iter().map(|(_, one)| one).collect()
}

pub(crate) fn is_same(one: &[Found], other: &[Found]) -> bool {
    let is_one = |(one, other): (&Found, &Found)| {
        one.by == other.by
            && one.conditions == other.conditions
            && one.target.key() == other.target.key()
    };
    one.len() == other.len() && one.iter().zip(other).all(is_one)
}
