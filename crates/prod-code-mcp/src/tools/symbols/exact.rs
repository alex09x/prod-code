/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Names that differ only in capital letters: the function `port::parse` beside the method
//! `Port::parse`.

use super::SymbolHit;
use super::bare_symbol_name;
use super::matching::{decorated_owner, owner_segments};
use std::path::Path;

/// Whether the last qualifier is written as the owner of the hit is, or as the module of its file.
pub(super) fn qualifier_is_exact(hit: &SymbolHit, qualifiers: &[&str]) -> bool {
    let Some(last) = qualifiers.last() else {
        return true;
    };
    let owner = decorated_owner(&hit.name).pop();
    let owner = owner.or_else(|| owner_segments(hit.container.as_deref()?).pop());
    if let Some(owner) = owner {
        return owner == *last;
    }
    module_of(&hit.path).is_some_and(|it| it == *last)
}

/// How the module of a Rust file is called.
fn module_of(path: &Path) -> Option<String> {
    let name = |it: Option<&std::ffi::OsStr>| it.map(|it| it.to_string_lossy().into_owned());
    let stem = name(path.file_stem());
    match stem.as_deref() {
        Some("mod" | "lib" | "main") => name(path.parent().and_then(|it| it.file_name())),
        _ => stem,
    }
}

/// Whether `name` is a Rust module among the `hits` or that of the file `hint`, and no type that
/// is written so.
pub(super) fn names_module(hits: &[SymbolHit], name: &str, hint: Option<&Path>) -> bool {
    let is_type = |it: &&SymbolHit| matches!(it.kind, "Struct" | "Class" | "Enum" | "Interface");
    let is_module = |it: &&SymbolHit| {
        it.path.extension().is_some_and(|it| it == "rs")
            && matches!(it.kind, "Module" | "Namespace")
    };
    let alike = |it: &&SymbolHit| bare_symbol_name(&it.name).eq_ignore_ascii_case(name);
    let same = |it: &&SymbolHit| bare_symbol_name(&it.name) == name;
    let has_exact_type = hits.iter().filter(is_type).any(|it| same(&it));
    let has_type = hits.iter().filter(is_type).any(|it| alike(&it));
    let hinted = hint.filter(|it| it.extension().is_some_and(|it| it == "rs"));
    let has_exact_module = hits.iter().filter(is_module).any(|it| same(&it))
        || hinted.is_some_and(|it| module_of(it).as_deref() == Some(name));
    let has_module = hits.iter().filter(is_module).any(|it| alike(&it));
    (has_module && !has_type) || (has_exact_module && !has_exact_type)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hit(name: &str, kind: &'static str, container: Option<&str>, path: &str) -> SymbolHit {
        SymbolHit {
            path: path.into(),
            name: name.to_string(),
            kind,
            container: container.map(String::from),
            line: 1,
            col: 1,
        }
    }

    /// `port::parse` was the method `Port::parse`, and the move took that.
    #[test]
    fn a_module_and_a_type_of_one_name_differ_by_their_letters() {
        let method = hit("parse", "Function", Some("shop::port::Port"), "src/port.rs");
        let labelled = hit("parse", "Method", Some("impl Port"), "src/port.rs");
        let function = hit("parse", "Function", Some("shop::port"), "src/port.rs");
        let bare = hit("parse", "Function", None, "src/port/mod.rs");
        for (it, is_of_module) in [
            (&method, false),
            (&labelled, false),
            (&function, true),
            (&bare, true),
        ] {
            assert_eq!(qualifier_is_exact(it, &["port"]), is_of_module, "{it:?}");
            assert_eq!(qualifier_is_exact(it, &["Port"]), !is_of_module, "{it:?}");
        }
        let module = hit("port", "Module", Some("shop"), "src/lib.rs");
        let class = hit("Port", "Struct", Some("shop::port"), "src/port.rs");
        let both = [module, class];
        let named = |hits: &[SymbolHit], name: &str| names_module(hits, name, None);
        assert!(named(&both, "port") && !named(&both, "Port"));
        assert!(named(&both[..1], "Port") && !named(&both[1..], "port"));
        // A search in `src/port.rs` alone does not see `mod port;`.
        let hinted = |name: &str| names_module(&both[1..], name, Some(Path::new("src/port.rs")));
        assert!(hinted("port") && !hinted("Port"));
    }
}
