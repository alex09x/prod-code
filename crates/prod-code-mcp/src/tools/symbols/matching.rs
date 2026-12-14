/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::types::{SymbolHit, edit_distance};
use std::path::Path;

/// Whether a qualified request can name `hit`. A member belongs to the requested type when its
/// container names that type (including generic and impl labels); a free function belongs when
/// its file's module path has every qualifier. This deliberately never uses substring matching:
/// `Consumer::recv` must not resolve to `AsyncConsumer::recv`.
pub(crate) fn qualifier_matches(root: &Path, hit: &SymbolHit, qualifiers: &[&str]) -> bool {
    if hit.path.extension().is_some_and(|ext| ext == "rs")
        && matches!(hit.kind, "Variable" | "Property")
    {
        return false;
    }
    let decorated = decorated_owner(&hit.name);
    let mut owner = hit
        .container
        .as_deref()
        .map(owner_segments)
        .filter(|owner| !owner.is_empty())
        .unwrap_or_default();
    if !decorated.is_empty() {
        let already_ends_with = owner.len() >= decorated.len()
            && owner[owner.len() - decorated.len()..]
                .iter()
                .zip(&decorated)
                .all(|(a, b)| a.eq_ignore_ascii_case(b));
        if !already_ends_with {
            owner.extend(decorated);
        }
    }
    // rust-analyzer also labels methods as Function. A known owner constrains every kind;
    // the containing file cannot turn an explicitly owned member into a free function.
    if !owner.is_empty() {
        return owner_path_matches(root, &hit.path, qualifiers, &owner);
    }
    !symbol_is_type_member(hit.kind) && module_path_ends_with(root, &hit.path, qualifiers)
}

/// Kinds whose container is a type, never merely the module named by the hit's file.
pub(crate) fn symbol_is_type_member(kind: &str) -> bool {
    matches!(
        kind,
        "Method" | "Field" | "Property" | "EnumMember" | "Constructor" | "Event" | "Operator"
    )
}

/// The explicit owner decorating a server name (`pkg.Type.member`, `Type::member`).
pub(crate) fn decorated_owner(name: &str) -> Vec<String> {
    let bare = bare_symbol_name(name);
    name.rfind(bare)
        .map(|at| owner_segments(name[..at].trim_end_matches([':', '.', '/', '#'])))
        .unwrap_or_default()
}

/// Comparable owner segments from a container or outline label. Generic arguments and Rust
/// `impl` syntax describe the same owner and do not become path segments.
pub(crate) fn owner_segments(label: &str) -> Vec<String> {
    let label = label.trim();
    let target = match label.strip_prefix("impl") {
        Some(rest) if rest.starts_with([' ', '<']) => {
            let mut rest = rest.trim_start();
            if rest.starts_with('<') {
                let mut depth = 0usize;
                for (i, c) in rest.char_indices() {
                    match c {
                        '<' => depth += 1,
                        '>' => {
                            depth = depth.saturating_sub(1);
                            if depth == 0 {
                                rest = &rest[i + 1..];
                                break;
                            }
                        }
                        _ => {}
                    }
                }
            }
            let rest = rest.split(" where ").next().unwrap_or(rest);
            rest.rsplit_once(" for ").map_or(rest, |(_, ty)| ty)
        }
        _ => label,
    };
    let target = target
        .trim()
        .trim_start_matches('&')
        .trim()
        .strip_prefix("mut ")
        .unwrap_or(target.trim().trim_start_matches('&').trim())
        .trim();
    let target = [
        "pub struct ",
        "struct ",
        "class ",
        "enum ",
        "trait ",
        "interface ",
        "extension ",
    ]
    .into_iter()
    .find_map(|prefix| target.strip_prefix(prefix))
    .unwrap_or(target);
    let mut without_generics = String::with_capacity(target.len());
    let mut depth = 0usize;
    for c in target.chars() {
        match c {
            '<' => depth += 1,
            '>' if depth > 0 => depth -= 1,
            _ if depth == 0 => without_generics.push(c),
            _ => {}
        }
    }
    without_generics
        .replace(" > ", "::")
        .split(['.', ':', '/', '#'])
        .map(|part| {
            let part = part.trim();
            let part = part.strip_prefix("impl ").unwrap_or(part);
            let part = part.rsplit_once(" for ").map_or(part, |(_, ty)| ty);
            part.trim_matches(['(', ')', '*', '&']).replace('-', "_")
        })
        .filter(|part| !part.is_empty())
        .collect()
}

/// A requested owner may omit leading segments supplied by a server, but every segment the
/// caller did provide must agree. When the server only names the terminal type, its file must
/// establish the remaining module prefix.
pub(crate) fn owner_path_matches(
    root: &Path,
    path: &Path,
    requested: &[&str],
    declared: &[String],
) -> bool {
    let clean = |s: &str| s.trim_matches(['(', ')', '*', '&']).replace('-', "_");
    let equals = |a: &str, b: &str| clean(a).eq_ignore_ascii_case(&clean(b));
    let ends_with = |longer: &[String], shorter: &[&str]| {
        longer.len() >= shorter.len()
            && longer[longer.len() - shorter.len()..]
                .iter()
                .zip(shorter)
                .all(|(a, b)| equals(a, b))
    };
    let requested = if requested.first().is_some_and(|q| *q == "crate")
        && declared
            .first()
            .is_some_and(|q| module_root_alias(root, path, q))
    {
        &requested[1..]
    } else {
        requested
    };
    if requested.is_empty() || declared.is_empty() {
        return false;
    }
    if ends_with(declared, requested) {
        return true;
    }
    if requested.len() < declared.len()
        || !declared
            .iter()
            .rev()
            .zip(requested.iter().rev())
            .all(|(a, b)| equals(a, b))
    {
        return false;
    }
    let module_prefix = &requested[..requested.len() - declared.len()];
    // The owner a server names can be the file's own module (`bounded` in `mpsc.rs`, owner
    // `mpsc`): then the file's module path is the whole requested path (#2094).
    !module_prefix.is_empty()
        && (module_path_ends_with(root, path, module_prefix)
            || module_path_ends_with(root, path, requested))
}

/// Whether the module path `path`'s file gives it ends with `qualifiers`:
/// `crates/prod-code-mcp/src/report.rs` is `crates::prod_code_mcp::report`, which ends with
/// `prod_code_mcp::report` and with `report`, and `-` is `_`. A file named `lib`, `main`, `mod`,
/// `__init__` or `index` names no module of its own, and neither does a source-root directory:
/// `src`, or `lib` where it is not a module inside `src`. Any other directory is a module, so
/// `src/main/foo.rs` is `main::foo` (#1417).
pub(crate) fn module_path_ends_with(root: &Path, path: &Path, qualifiers: &[&str]) -> bool {
    if qualifiers.is_empty() {
        return false;
    }
    let rel = path.strip_prefix(root).unwrap_or(path).with_extension("");
    let names: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().replace('-', "_"))
        .collect();
    let last = names.len().saturating_sub(1);
    let segments: Vec<String> = names
        .iter()
        .enumerate()
        .filter(|(i, s)| {
            let source_root =
                s.as_str() == "src" || (s.as_str() == "lib" && (*i == 0 || names[i - 1] != "src"));
            let module_file =
                *i == last && matches!(s.as_str(), "lib" | "main" | "mod" | "__init__" | "index");
            !(source_root || module_file)
        })
        .map(|(_, s)| s.clone())
        .collect();
    let ends_with = |qualifiers: &[&str]| {
        (qualifiers.is_empty() && segments.is_empty())
            || (!qualifiers.is_empty()
                && segments.len() >= qualifiers.len()
                && segments[segments.len() - qualifiers.len()..]
                    .iter()
                    .zip(qualifiers)
                    .all(|(segment, q)| segment.eq_ignore_ascii_case(&q.replace('-', "_"))))
    };
    ends_with(qualifiers)
        || (module_root_alias(root, path, qualifiers[0]) && ends_with(&qualifiers[1..]))
}

/// Whether a directory of `path` is the one Cargo unpacks the crate `wanted` (`-` as `_`) into:
/// its name and then a version (`tokio-1.53.1`, `zed_xim-0.4.0-zed`) or a git checkout hash
/// (`rapidfire-80d5a94b1426bea5`). `futures-core-0.3.31` is not `futures`.
fn names_dependency_crate(path: &Path, wanted: &str) -> bool {
    path.components().any(|component| {
        let dir = component.as_os_str().to_string_lossy().replace('-', "_");
        let Some(rest) = dir
            .strip_prefix(wanted)
            .and_then(|rest| rest.strip_prefix('_'))
        else {
            return false;
        };
        let version = rest.starts_with(|c: char| c.is_ascii_digit());
        let git_hash = rest.len() >= 8 && rest.chars().all(|c| c.is_ascii_hexdigit());
        version || git_hash
    })
}

/// Whether `candidate` is a root segment the source itself establishes: Rust's `crate`, the
/// containing Cargo package/lib name, or the checkout directory name.
pub(crate) fn module_root_alias(root: &Path, path: &Path, candidate: &str) -> bool {
    let wanted = candidate.replace('-', "_");
    if root.file_name().is_some_and(|name| {
        name.to_string_lossy()
            .replace('-', "_")
            .eq_ignore_ascii_case(&wanted)
    }) {
        return true;
    }
    if cargo_manifest_names(root.join("Cargo.toml"), candidate) {
        return true;
    }
    // A dependency's file, outside the checkout, is under the directory Cargo named after its
    // crate: `tokio-1.53.1/src/...` from the registry, `rapidfire-80d5a94b1426bea5/<rev>/src/...`
    // from git. That name is its root, so `rapidfire::mpsc::bounded` names it (#2094).
    if !path.starts_with(root) && names_dependency_crate(path, &wanted) {
        return true;
    }
    // Test fixtures and macOS callers can spell a file through `/var` while their canonical
    // workspace root is below `/private/var`; compare canonical paths before walking upward.
    let canonical_path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let mut dir = canonical_path.parent();
    while let Some(current) = dir.filter(|current| current.starts_with(root)) {
        let manifest = current.join("Cargo.toml");
        if cargo_manifest_names(manifest, candidate) {
            return true;
        }
        if current == root {
            break;
        }
        dir = current.parent();
    }
    false
}

/// Whether a Cargo manifest establishes `candidate` as its crate keyword, library, or package.
pub(crate) fn cargo_manifest_names(manifest: std::path::PathBuf, candidate: &str) -> bool {
    let Ok(text) = std::fs::read_to_string(manifest) else {
        return false;
    };
    let Ok(manifest) = toml::from_str::<toml::Value>(&text) else {
        return false;
    };
    if candidate.eq_ignore_ascii_case("crate") {
        return manifest.get("package").is_some() || manifest.get("lib").is_some();
    }
    let wanted = candidate.replace('-', "_");
    ["package", "lib"].into_iter().any(|section| {
        manifest
            .get(section)
            .and_then(|table| table.get("name"))
            .and_then(toml::Value::as_str)
            .is_some_and(|name| name.replace('-', "_").eq_ignore_ascii_case(&wanted))
    })
}

/// How closely a symbol's name matches a query (#326): 0 the name itself, 1 a name that starts
/// with it, 2 one that holds it at a word boundary (`start_watcher` for `watcher`), 3 one that
/// holds it elsewhere, 4 one that only has its letters in order.
pub(crate) fn match_rank(name: &str, query: &str) -> u8 {
    let bare = bare_symbol_name(name);
    let lower = bare.to_ascii_lowercase();
    let query = bare_symbol_name(query).to_ascii_lowercase();
    if lower == query {
        return 0;
    }
    if lower.starts_with(&query) {
        return 1;
    }
    let Some(at) = lower.find(&query) else {
        return 4;
    };
    let before = bare[..at].chars().next_back();
    let first = bare[at..].chars().next();
    let boundary = matches!(before, Some('_' | ':' | '.'))
        || (before.is_some_and(|c| c.is_lowercase()) && first.is_some_and(|c| c.is_uppercase()));
    if boundary { 2 } else { 3 }
}

/// Default maximum number of ambiguous candidates returned inline by read-only navigation tools (#1120).
pub const DEFAULT_AMBIGUOUS_CANDIDATE_LIMIT: usize = 3;

/// Rust permits several same-named items in separate inline modules on one line.
/// Keep the column for Rust and the existing line-based grouping for other languages.
pub(crate) fn dedup_ties(ties: &[&SymbolHit]) -> Vec<SymbolHit> {
    let mut out: Vec<SymbolHit> = Vec::with_capacity(ties.len());
    for &hit in ties {
        if !out.iter().any(|existing| same_declaration(existing, hit)) {
            out.push(hit.clone());
        }
    }
    out
}

pub(super) fn same_declaration(a: &SymbolHit, b: &SymbolHit) -> bool {
    a.path == b.path
        && a.line == b.line
        && (a.col == b.col || a.path.extension().is_none_or(|ext| ext != "rs"))
}

pub(crate) use super::ambiguity::ambiguous_candidates_error;

/// A symbol name without the decoration some servers put around it: a trailing parameter list
/// (`bar()`, `bar(x: u32)`) and a leading qualifier (`Type.bar`, `Type::bar`, `(*T).Bar`).
/// What is left is the name a caller types.
pub(crate) fn bare_symbol_name(name: &str) -> &str {
    let mut name = name.trim();
    if name.ends_with(')') {
        // The `(` that opens the final parameter list, found by balancing from the end so
        // that a nested `fn(u8)` parameter does not cut the name short.
        let mut depth = 0usize;
        let mut open = None;
        for (i, c) in name.char_indices().rev() {
            match c {
                ')' => depth += 1,
                '(' => {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        open = Some(i);
                        break;
                    }
                }
                _ => {}
            }
        }
        if let Some(i) = open.filter(|&i| i > 0) {
            name = name[..i].trim_end();
        }
    }
    let after_path = name.rfind("::").map(|i| i + 2);
    let after_dot = name.rfind('.').map(|i| i + 1);
    match after_path.max(after_dot) {
        Some(i) if i < name.len() => &name[i..],
        _ => name,
    }
}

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
pub(crate) fn no_symbol_message(symbol: &str, name: &str, others: &[SymbolHit]) -> String {
    let wanted = name.to_ascii_lowercase();
    let mut close: Vec<(usize, String)> = Vec::new();
    for hit in others {
        let bare = bare_symbol_name(&hit.name);
        let declared = hit
            .container
            .as_ref()
            .map_or_else(|| bare.to_string(), |owner| format!("{owner}::{bare}"));
        if !close.iter().any(|(_, n)| *n == declared) {
            close.push((edit_distance(&wanted, &bare.to_ascii_lowercase()), declared));
        }
    }
    close.sort();
    let close: Vec<String> = close.into_iter().take(5).map(|(_, n)| n).collect();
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

/// Whether an outline label names the type `type_name`: the type itself, or an `impl` block
/// for it (`impl Type`, `impl<T> Type<T>`, `impl Trait for Type`), whose members are the
/// type's too.
pub(crate) fn names_type(label: &str, type_name: &str) -> bool {
    owner_segments(label).last().is_some_and(|target| {
        target
            .replace('-', "_")
            .eq_ignore_ascii_case(&type_name.replace('-', "_"))
    })
}

pub(crate) fn is_test_source_path(path: &Path) -> bool {
    let n = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    n.ends_with("_test.go")
        || n.ends_with("_test.rs")
        || n.contains(".test.")
        || n.contains(".spec.")
}

#[cfg(test)]
mod selector_tests {
    use super::{selector_matches, split_selector};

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
}

#[cfg(test)]
mod generics_tests {
    use super::without_generics;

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
}
