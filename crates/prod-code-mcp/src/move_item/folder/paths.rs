/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the old and the new place of the module call the same things.

use crate::move_item::execute::Job;
use crate::move_item::world::{Found, Target};

/// The path of the module from the crate on, before the move and after it.
pub(super) struct Paths {
    pub was: Vec<String>,
    pub is: Vec<String>,
}

impl Paths {
    pub fn of(job: &Job) -> Self {
        let below = |above: &[String]| [above, std::slice::from_ref(&job.name)].concat();
        Self {
            was: below(&job.plan.from[0].module.segments),
            is: below(&job.plan.to[0].module.segments),
        }
    }

    /// The path that a module has after the move.
    pub fn after(&self, module: &[String]) -> Vec<String> {
        match module.strip_prefix(self.was.as_slice()) {
            Some(rest) => [self.is.as_slice(), rest].concat(),
            None => module.to_vec(),
        }
    }

    pub fn has(&self, module: &[String]) -> bool {
        module.starts_with(&self.was)
    }

    /// Whether something is the module, or in it.
    pub fn leads_in(&self, it: &Found) -> bool {
        match &it.target {
            Target::Item(home, _) | Target::Variant(home, ..) | Target::Module(home) => {
                self.has(home.module())
            }
            Target::Other(_) => false,
        }
    }

    /// What a world after the move calls the thing that one before it calls `key`: the crate, and the
    /// path from that on.
    pub fn key(&self, key: &str) -> String {
        let Some((krate, path)) = key.split_once(' ') else {
            return key.to_string();
        };
        let path: Vec<String> = path.split("::").skip(1).map(String::from).collect();
        let parts = ["crate".to_string()].into_iter().chain(self.after(&path));
        format!("{krate} {}", parts.collect::<Vec<_>>().join("::"))
    }

    /// The path in the code of a module, as the move writes it: one that leads out of the folder by
    /// `super` starts from the crate on. `own` is the module before the move.
    pub fn path(&self, parts: &[String], own: &[String]) -> Vec<String> {
        let parts = match parts {
            [first, rest @ ..]
                if first == "self" && rest.first().is_some_and(|it| it == "super") =>
            {
                rest
            }
            all => all,
        };
        let supers = parts.iter().take_while(|it| *it == "super").count();
        let depth = own.len().checked_sub(self.was.len());
        let depth = depth.filter(|_| self.has(own));
        match (parts.first().map(String::as_str), depth) {
            (Some("crate"), _) => self.in_crate(&parts[1..]),
            (Some("super"), Some(depth)) if supers > depth && supers <= own.len() => {
                let above = &own[..own.len() - supers];
                self.in_crate(&[above, &parts[supers..]].concat())
            }
            _ => parts.to_vec(),
        }
    }

    fn in_crate(&self, path: &[String]) -> Vec<String> {
        let path = self.after(path).into_iter();
        ["crate".to_string()].into_iter().chain(path).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::Paths;

    fn parts(text: &str) -> Vec<String> {
        let parts = text.split("::").filter(|it| !it.is_empty());
        parts.map(String::from).collect()
    }

    #[test]
    fn a_path_leads_to_the_same_thing_after_the_move() {
        let paths = Paths {
            was: parts("a::b"),
            is: parts("c::d::b"),
        };
        for (own, path, wanted) in [
            ("a::b", "super::x", "crate::a::x"),
            ("a::b", "super::super::x", "crate::x"),
            ("a::b::e", "super::x", "super::x"),
            ("a::b::e", "super::super::x", "crate::a::x"),
            ("a::b", "crate::a::b::x", "crate::c::d::b::x"),
            ("a::b", "crate::a::x", "crate::a::x"),
            ("a", "super::x", "super::x"),
            ("a::b", "self::super::x", "crate::a::x"),
        ] {
            let there = paths.path(&parts(path), &parts(own));
            assert_eq!(there, parts(wanted), "{path} in {own}");
        }
        assert_eq!(paths.key("shop crate::a::b::x"), "shop crate::c::d::b::x");
        assert_eq!(paths.key("shop crate::a::b::"), "shop crate::c::d::b::");
        assert_eq!(paths.key("shop crate::a::bee"), "shop crate::a::bee");
        assert_eq!(paths.key("::std::io"), "::std::io");
    }
}
