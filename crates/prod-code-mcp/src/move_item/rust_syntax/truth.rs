/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What two conditions say together, by a look at all of the builds that there can be.

use super::Condition;
use std::collections::BTreeSet;

/// The most parts whose builds are all looked at: 1024.
const MOST_PARTS: usize = 10;

/// Systems that are a `unix`.
const UNIXES: [&str; 9] = [
    "linux",
    "macos",
    "ios",
    "android",
    "freebsd",
    "netbsd",
    "openbsd",
    "dragonfly",
    "illumos",
];

/// What a build has of the parts.
struct Build<'p> {
    parts: &'p [String],
    has: usize,
}

impl Build<'_> {
    fn has(&self, part: &str) -> Option<bool> {
        let at = self.parts.iter().position(|it| it == part)?;
        Some(self.has >> at & 1 == 1)
    }

    /// Whether there can be such a build. None is for two systems.
    fn can_be(&self) -> bool {
        let is_on = |(at, _): &(usize, &String)| self.has >> at & 1 == 1;
        let on: Vec<&str> = self
            .parts
            .iter()
            .enumerate()
            .filter(is_on)
            .map(|it| it.1.as_str())
            .collect();
        let value = |key: &str| {
            let mut own = on
                .iter()
                .filter_map(|it| it.strip_prefix(key)?.strip_prefix('='));
            (
                own.next().map(|it| it.trim_matches('"')),
                own.next().is_some(),
            )
        };
        let keys = [
            "target_os",
            "target_arch",
            "target_env",
            "target_family",
            "target_vendor",
        ];
        if keys.iter().any(|it| value(it).1) {
            return false;
        }
        let (system, family) = (value("target_os").0, value("target_family").0);
        let is_unix = system
            .map(|it| UNIXES.contains(&it))
            .filter(|it| *it || system == Some("windows"));
        let is_unix = is_unix.or(family.map(|it| it == "unix"));
        let is_it = |name: &str, is: Option<bool>| match (self.has(name), is) {
            (Some(own), Some(is)) => own == is,
            _ => true,
        };
        let is_windows = system.or(family).map(|it| it == "windows");
        let is_both = on.contains(&"unix") && on.contains(&"windows");
        !is_both && is_it("unix", is_unix) && is_it("windows", is_windows)
    }
}

/// Whether each build that meets `one` meets the other one too. `None` when they have too many parts.
pub(super) fn follows(one: &Condition, other: &Condition) -> Option<bool> {
    let mut parts = BTreeSet::new();
    one.atoms(&mut parts);
    other.atoms(&mut parts);
    let parts: Vec<String> = parts.into_iter().collect();
    if parts.len() > MOST_PARTS {
        return None;
    }
    let mut builds = (0..1usize << parts.len()).map(|has| Build { parts: &parts, has });
    let meets = |build: &Build, it: &Condition| it.is_met(&|it| build.has(it)) == Some(true);
    Some(builds.all(|it| !meets(&it, one) || meets(&it, other) || !it.can_be()))
}

#[cfg(test)]
mod tests {
    use super::follows;
    use crate::move_item::rust_syntax::condition_of;

    #[test]
    fn a_condition_follows_when_no_build_is_against_it() {
        let of = |it: &str| condition_of(&[format!("#[cfg({it})]")]);
        let is_so = |one: &str, other: &str| follows(&of(one), &of(other)) == Some(true);
        for (one, other) in [
            ("any(a, b)", "any(all(b, any(a, b)), a)"),
            ("unix", "not(windows)"),
            ("target_os = \"linux\"", "unix"),
            ("target_os = \"linux\"", "not(target_os = \"macos\")"),
            ("target_os = \"windows\"", "windows"),
            ("target_family = \"unix\"", "unix"),
            ("all(a, not(a))", "b"),
            ("all()", "any(a, not(a))"),
        ] {
            assert!(is_so(one, other), "{one} says {other}");
        }
        for (one, other) in [
            ("any(a, b)", "a"),
            ("a", "all(a, b)"),
            ("not(windows)", "unix"),
            ("feature = \"a\"", "not(feature = \"b\")"),
            ("unix", "target_os = \"linux\""),
        ] {
            assert!(!is_so(one, other), "{one} does not say {other}");
        }
    }
}
