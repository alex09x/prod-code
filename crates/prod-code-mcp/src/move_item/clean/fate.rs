/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What becomes of an import when a part of the code that needed it has gone.

use super::super::rust_syntax::Condition;
use super::super::spare::Need;

/// What the compiler has said of an import.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Word {
    /// Nothing uses it in the build that the compiler has made.
    Unused,
    /// That build has it, and the compiler has nothing to say of it.
    Used,
    /// That build does not have it.
    Unknown,
}

/// What becomes of an import.
#[derive(Debug)]
pub(super) enum Fate {
    Stays,
    /// With `is_doubtful` a test can need it for a trait whose functions nobody here knows.
    Goes {
        is_doubtful: bool,
    },
    /// It is for these builds alone.
    Under(Condition),
    /// Only tests go on using it.
    ToTests,
}

/// What becomes of an import that this code goes on needing. It had these needs `was` before the move,
/// if it was there. The builds that have it are `known`, and `is_met` tells of a condition that the
/// build of the compiler has met it.
pub(super) fn fate(
    (needs, known): (&[Need], &Condition),
    was: Option<&[Need]>,
    word: Word,
    is_met: &dyn Fn(&Condition) -> bool,
) -> Fate {
    let is_told = word == Word::Unused;
    // The compiler knows better than the name of a function what the code of this build calls, and
    // what a macro does with the names that it gets.
    let is_open = |it: &&Need| {
        let is_seen = is_told && (it.is_plain() || is_met(&it.condition));
        !(is_seen && (it.is_call || it.is_handed))
    };
    let (guesses, left): (Vec<&Need>, Vec<&Need>) = needs
        .iter()
        .filter(is_open)
        .partition(|it| it.is_guess && it.is_for_tests());
    if left.is_empty() {
        // Something goes by it that nobody has seen here.
        if word == Word::Used {
            return Fate::Stays;
        }
        return Fate::Goes {
            is_doubtful: is_told && !guesses.is_empty(),
        };
    }
    let total = |all: &[Need]| {
        let all = all.iter().map(|it| &it.condition);
        all.fold(Condition::False, |all, it| all.or(it))
    };
    // Every build needed it before the move, or some did not and had the same warning.
    let was_whole = |it: &[Need]| !it.is_empty() && known.implies(&total(it));
    let was_told = was.is_some_and(|it| !it.is_empty() && !was_whole(it));
    let is_ours = is_told || was.is_some_and(was_whole);
    if !is_ours || was_told || left.iter().any(|it| it.is_plain()) {
        return Fate::Stays;
    }
    let mut left: Vec<Need> = left.into_iter().cloned().collect();
    // The code that uses it in the build of the compiler has to be there.
    if word == Word::Used && !is_met(&total(&left)) {
        return Fate::Stays;
    }
    if left.iter().all(|it| it.is_for_tests()) {
        let test = Condition::Atom("test".to_string());
        // `#[cfg(all(test, unix))]` is less than all tests.
        let is_all = left.iter().any(|it| it.condition == test);
        if is_all {
            return Fate::ToTests;
        }
    }
    // The tests can need it too, until the compiler tells of it once more.
    let own = total(&left);
    left.extend(guesses.into_iter().cloned());
    let all = total(&left);
    let all = if known.implies(&all) { own } else { all };
    match known.implies(&all) || !all.is_plain() {
        true => Fate::Stays,
        false => Fate::Under(all),
    }
}
