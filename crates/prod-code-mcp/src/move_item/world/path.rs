/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Paths as they are written, with what they can mean where they stand.

use ra_ap_syntax::{AstNode, Edition, ast};

/// A path as it is written, `a::b`, with the module that it stands in.
#[derive(Clone, Debug, PartialEq)]
pub(in crate::move_item) struct Path {
    /// `crate::m::a::b`, when it can be one of this crate.
    pub own: Option<String>,
    /// `::a::b`, when it can start with another crate.
    pub other: Option<String>,
}

impl Path {
    pub fn new(parts: &[String], is_global: bool, within: &[String], edition: Edition) -> Self {
        let first = parts.first().map(String::as_str);
        // `self::super::a` is `super::a`.
        let own = usize::from(first == Some("self"));
        let supers = parts.iter().skip(own).take_while(|it| *it == "super");
        let supers = supers.count();
        let is_old = edition == Edition::Edition2015;
        let (above, rest) = match first {
            Some("crate") => (0, 1),
            Some("self") => (within.len().saturating_sub(supers), 1 + supers),
            Some("super") => (within.len().saturating_sub(supers), supers),
            // It goes from the crate on, as all did in the first edition.
            _ if is_old => (0, 0),
            _ => (within.len(), 0),
        };
        let is_from_here = matches!(first, Some("crate" | "self" | "super"));
        let own = (is_from_here || is_old || !is_global).then(|| {
            let mut own = vec!["crate"];
            own.extend(within[..above].iter().map(String::as_str));
            own.extend(parts[rest..].iter().map(String::as_str));
            own.join("::")
        });
        Self {
            own,
            other: (!is_from_here).then(|| format!("::{}", parts.join("::"))),
        }
    }

    pub fn is(&self, path: &str) -> bool {
        let mut both = [&self.own, &self.other].into_iter();
        both.any(|it| it.as_deref() == Some(path))
    }
}

/// The parts of a path, without the types in it, and whether it starts with `::`.
pub(in crate::move_item) fn parts(path: &ast::Path) -> (Vec<String>, bool) {
    let segment = path.segment();
    let (mut found, is_global) = match path.qualifier() {
        Some(it) => parts(&it),
        None => {
            let sign = segment.as_ref().and_then(|it| it.coloncolon_token());
            (Vec::new(), sign.is_some())
        }
    };
    let name = segment.and_then(|it| it.name_ref());
    found.extend(name.map(|it| it.syntax().text().to_string()));
    (found, is_global)
}
