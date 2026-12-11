/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The text of a refused symbol lookup and the spelling of a request it is built from.

use super::matching::{bare_symbol_name, names_type};
use super::types::{SymbolHit, edit_distance};

/// A name and the argument selector written after it: `Widget::update(value:options:)` is
/// `("Widget::update", Some("value:options:"))`. The colons inside the parentheses are not path
/// separators, and the selector is how one overload is told from another (#1993). A name with
/// no parameter list, or an empty one, has no selector.
pub(crate) fn split_selector(symbol: &str) -> (&str, Option<&str>) {
    let symbol = symbol.trim();
    if !symbol.ends_with(')') {
        return (symbol, None);
    }
    let mut depth = 0usize;
    for (i, c) in symbol.char_indices().rev() {
        match c {
            ')' => depth += 1,
            '(' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    let head = symbol[..i].trim_end();
                    let inner = symbol[i + 1..symbol.len() - 1].trim();
                    if head.is_empty() {
                        return (symbol, None);
                    }
                    return (head, Some(inner).filter(|inner| !inner.is_empty()));
                }
            }
            _ => {}
        }
    }
    (symbol, None)
}

/// A path without the generic arguments of its segments: the spelling a language server gives a
/// type (`JournalInner<ENTRY>`) is the name a lookup knows it by (`JournalInner`) (#2000). The
/// arguments are balanced, so a path inside them (`Wrapper<other::Item>::load`) is not split
/// into segments. A segment that opens with `<` (`<T as Trait>::f`) is left as it is.
pub(crate) fn without_generics(path: &str) -> String {
    let mut out = String::with_capacity(path.len());
    let (mut skip, mut keep) = (0usize, 0usize);
    let mut segment_start = true;
    for c in path.chars() {
        if skip > 0 {
            match c {
                '<' => skip += 1,
                '>' => skip -= 1,
                _ => {}
            }
            continue;
        }
        if keep > 0 {
            out.push(c);
            match c {
                '<' => keep += 1,
                '>' => keep -= 1,
                _ => {}
            }
            continue;
        }
        match c {
            '<' if segment_start => {
                keep = 1;
                out.push(c);
                segment_start = false;
            }
            '<' => skip = 1,
            ':' | '.' | '#' | '/' => {
                out.push(c);
                segment_start = true;
            }
            _ => {
                out.push(c);
                segment_start = false;
            }
        }
    }
    out
}

/// Whether a declaration's own parameter list is the selector asked for, spaces aside.
pub(crate) fn selector_matches(declared: &str, selector: &str) -> bool {
    let strip = |text: &str| {
        text.chars()
            .filter(|c| !c.is_whitespace())
            .collect::<String>()
    };
    let (_, inner) = split_selector(declared);
    inner.is_some_and(|inner| strip(inner) == strip(selector))
}

/// The error for a name nothing in the index is called. The first sentence stays the same
/// whatever follows it; the closest names the index returned are listed so that the caller can
/// pick the symbol it meant instead of the tool guessing one.
///
/// A qualified request (`qualifiers` is not empty) is ranked by the whole request: members of a
/// type called like the requested owner come first, then names that contain the member name,
/// and only then names that are merely a short edit distance from it. Names with neither the
/// owner nor the member name are left out while closer ones exist.
pub(crate) fn no_symbol_message(
    symbol: &str,
    name: &str,
    qualifiers: &[&str],
    others: &[SymbolHit],
) -> String {
    let wanted = name.to_ascii_lowercase();
    let owner = qualifiers.last().copied();
    let mut close: Vec<(usize, usize, String)> = Vec::new();
    for hit in others {
        let bare = bare_symbol_name(&hit.name);
        let declared = hit
            .container
            .as_ref()
            .map_or_else(|| bare.to_string(), |owner| format!("{owner}::{bare}"));
        if close.iter().any(|(_, _, n)| *n == declared) {
            continue;
        }
        let lowered = bare.to_ascii_lowercase();
        let tier = match owner {
            None => 0,
            Some(owner)
                if hit
                    .container
                    .as_deref()
                    .is_some_and(|c| names_type(c, owner)) =>
            {
                0
            }
            Some(_) if !wanted.is_empty() && lowered.contains(&wanted) => 1,
            Some(_) => 2,
        };
        close.push((tier, edit_distance(&wanted, &lowered), declared));
    }
    close.sort();
    if let Some(best) = close.first().map(|(tier, ..)| *tier) {
        if best < 2 {
            close.retain(|(tier, ..)| *tier < 2);
        }
    }
    let close: Vec<String> = close.into_iter().take(5).map(|(_, _, n)| n).collect();
    if close.is_empty() {
        format!(
            "no symbol named `{symbol}` in the workspace index (try code_symbols with a shorter name; for an item of a dependency the checkout does not import by name, pass path, line and character of a place that uses it)"
        )
    } else {
        format!(
            "no symbol named `{symbol}` in the workspace index; did you mean: {}",
            close.join(", ")
        )
    }
}

#[cfg(test)]
mod tests {
    use super::{no_symbol_message, selector_matches, split_selector, without_generics};
    use crate::tools::symbols::types::SymbolHit;
    use std::path::PathBuf;

    fn hit(name: &str, container: Option<&str>) -> SymbolHit {
        SymbolHit {
            path: PathBuf::from("src/outer/inner.rs"),
            name: name.to_string(),
            kind: "Function",
            container: container.map(str::to_string),
            line: 1,
            col: 1,
        }
    }

    /// The labels of a Swift overload are not path separators: the selector an ambiguity answer
    /// advertises must be a query that resolves (#1993).
    #[test]
    fn a_selector_is_split_off_the_name_and_matches_its_overload() {
        assert_eq!(
            split_selector("Widget::update(value:options:)"),
            ("Widget::update", Some("value:options:"))
        );
        assert_eq!(
            split_selector("Widget::update(value:)"),
            ("Widget::update", Some("value:"))
        );
        assert_eq!(split_selector("Widget::update()"), ("Widget::update", None));
        assert_eq!(split_selector("Widget::update"), ("Widget::update", None));
        assert_eq!(split_selector("(*T).Bar"), ("(*T).Bar", None));
        assert!(selector_matches("update(value:options:)", "value:options:"));
        assert!(selector_matches(
            "update( value: , options: )",
            "value:,options:"
        ));
        assert!(!selector_matches("update(value:)", "value:options:"));
        assert!(!selector_matches("update", "value:"));
    }

    /// The spelling an analyzer suggests for a member of a generic type must resolve (#2000).
    #[test]
    fn generic_arguments_are_dropped_from_a_path_segment() {
        assert_eq!(
            without_generics("revm_context::journal::inner::JournalInner<ENTRY>::load_code"),
            "revm_context::journal::inner::JournalInner::load_code"
        );
        assert_eq!(without_generics("Map<K, V>::get"), "Map::get");
        assert_eq!(without_generics("load_code"), "load_code");
        assert_eq!(
            without_generics("<T as Trait>::f"),
            "<T as Trait>::f",
            "a qualified-self segment is kept"
        );
        // A path inside the arguments is not split into segments of the lookup.
        assert_eq!(
            without_generics("Wrapper<other_mod::Item<u8>>::load"),
            "Wrapper::load"
        );
    }

    fn short_names() -> Vec<SymbolHit> {
        let mut hits: Vec<SymbolHit> = ["if_", "or_", "oh_", "on_", "ox_", "os_"]
            .iter()
            .map(|name| hit(name, None))
            .collect();
        hits.push(hit("offset", Some("Kind")));
        hits.push(hit("of_bytes", Some("Reader")));
        hits.push(hit("new", Some("Kind")));
        hits
    }

    /// A refused `crate::outer::Kind::of` listed short unrelated names (`if_`, `or_`) before
    /// the members of `Kind` and the names that contain `of`.
    #[test]
    fn a_refused_qualified_lookup_ranks_by_owner_and_member_name() {
        let message = no_symbol_message(
            "crate::outer::Kind::of",
            "of",
            &["crate", "outer", "Kind"],
            &short_names(),
        );
        assert_eq!(
            message,
            "no symbol named `crate::outer::Kind::of` in the workspace index; did you mean: \
             Kind::new, Kind::offset, Reader::of_bytes"
        );
    }

    /// Without the owner or the member name in any hit, the closest short names are what is left.
    #[test]
    fn a_refused_qualified_lookup_with_no_related_name_keeps_the_edit_distance_order() {
        let others = vec![hit("if_", None), hit("or_", None)];
        let message = no_symbol_message("crate::Kind::of", "of", &["crate", "Kind"], &others);
        assert!(message.ends_with("did you mean: if_, or_"), "{message}");
    }

    /// An unqualified name keeps ranking by the edit distance alone.
    #[test]
    fn an_unqualified_refusal_keeps_the_edit_distance_order() {
        let message = no_symbol_message("of", "of", &[], &short_names());
        assert!(
            message.ends_with("did you mean: if_, oh_, on_, or_, os_"),
            "{message}"
        );
    }
}
