/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A member written through its owner type's re-export (#2148): `crate::outer::Kind::of`, with
//! `Kind` declared in `outer/inner.rs` and `pub use inner::Kind;` in `outer.rs`. The declared
//! owner is `Kind` (plus the module path of its file, `outer::inner`), so the requested module
//! prefix `outer` does not agree with it unless the re-export is followed.

use std::path::Path;

use super::code_mask::mask_comments_and_strings;
use super::matching::{decorated_owner, owner_path_matches, owner_segments, qualifier_matches};
use super::reexport::{enclosing_module_files, pub_use_statements};
use super::types::SymbolHit;
use super::use_paths::use_paths;

/// [`owner_path_matches`], or the requested owner type is re-exported by a module of the path.
pub(crate) fn owner_path_matches_or_reexported(
    root: &Path,
    path: &Path,
    requested: &[&str],
    declared: &[String],
) -> bool {
    owner_path_matches(root, path, requested, declared)
        || owner_reexported(root, path, requested, declared)
}

/// [`qualifier_matches`], or `hit` is a member of an owner type that a module of the path
/// re-exports.
pub(crate) fn qualifier_matches_or_reexported(
    root: &Path,
    hit: &SymbolHit,
    qualifiers: &[&str],
) -> bool {
    if qualifier_matches(root, hit, qualifiers) {
        return true;
    }
    if hit.path.extension().is_some_and(|ext| ext != "rs")
        || matches!(hit.kind, "Variable" | "Property")
    {
        return false;
    }
    let mut owner = hit
        .container
        .as_deref()
        .map(owner_segments)
        .unwrap_or_default();
    if owner.is_empty() {
        owner = decorated_owner(&hit.name);
    }
    owner_reexported(root, &hit.path, qualifiers, &owner)
}

/// Whether the owner type named last in `requested` is declared in the file `path` (as
/// `declared`) and exported by a named `pub use` of an enclosing module whose path ends with the
/// qualifiers before it. A renamed or glob re-export is not followed, and the `pub use` must
/// name the child module that leads to `path`, so a same-named type of another module stays out.
pub(crate) fn owner_reexported(
    root: &Path,
    path: &Path,
    requested: &[&str],
    declared: &[String],
) -> bool {
    let (Some(owner_type), Some(declared_type)) = (requested.last(), declared.last()) else {
        return false;
    };
    if requested.len() < 2
        || path.extension().is_none_or(|ext| ext != "rs")
        || !declared_type.eq_ignore_ascii_case(owner_type)
    {
        return false;
    }
    let modules = &requested[..requested.len() - 1];
    enclosing_module_files(root, path)
        .into_iter()
        .filter(|file| super::matching::module_path_ends_with(root, file, modules))
        .any(|file| {
            let chain = child_chain(&file, path);
            !chain.is_empty()
                && std::fs::read_to_string(&file).is_ok_and(|text| {
                    let code = module_level_code(&mask_comments_and_strings(&text));
                    pub_use_statements(&code).into_iter().any(|statement| {
                        use_paths(statement).iter().any(|used| {
                            !used.renamed
                                && !used.glob
                                && used.segments.last().is_some_and(|last| last == owner_type)
                                && leads_to(root, path, &used.segments, &chain)
                        })
                    })
                })
        })
}

/// `code` without the bodies of inline modules, functions and impls, so a `pub use` of
/// `mod nested { … }` is not taken for an export of the file's own module. Braces of a `use`
/// group (`pub use inner::{Kind, Other};`) are kept.
fn module_level_code(code: &str) -> String {
    let mut out = String::with_capacity(code.len());
    // One entry per open brace: whether it is a `use` group.
    let mut stack: Vec<bool> = Vec::new();
    let mut hidden = 0usize;
    let mut prev = ' ';
    for c in code.chars() {
        match c {
            '{' => {
                let group =
                    prev == ':' || (stack.last() == Some(&true) && matches!(prev, '{' | ','));
                stack.push(group);
                if !group {
                    hidden += 1;
                }
            }
            '}' => {
                if stack.pop() == Some(false) {
                    hidden -= 1;
                }
            }
            _ => {}
        }
        if hidden == 0 || c == '\n' {
            out.push(c);
        }
        if !c.is_whitespace() {
            prev = c;
        }
    }
    out
}

/// The modules from the directory of `module_file` down to `path`: `[inner]` for
/// `outer/inner.rs` or `outer/inner/mod.rs` under `outer.rs`, `[inner, deep]` for
/// `outer/inner/deep.rs`.
fn child_chain(module_file: &Path, path: &Path) -> Vec<String> {
    let Some(stem) = module_file.file_stem().and_then(|s| s.to_str()) else {
        return Vec::new();
    };
    let dir = if matches!(stem, "mod" | "lib" | "main") {
        module_file.parent().map(Path::to_path_buf)
    } else {
        Some(module_file.with_extension(""))
    };
    let Some(rel) = dir.and_then(|dir| path.strip_prefix(dir).ok().map(Path::to_path_buf)) else {
        return Vec::new();
    };
    let mut chain: Vec<String> = rel
        .with_extension("")
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    if chain.last().is_some_and(|last| last == "mod") {
        chain.pop();
    }
    chain
}

/// Whether the imported path `used` (owner type last) names the module of `path`: the modules
/// below the re-exporting one (`inner::Kind`, `self::inner::Kind`), or the whole path from the
/// crate root (`crate::outer::inner::Kind`).
fn leads_to(root: &Path, path: &Path, used: &[String], chain: &[String]) -> bool {
    let Some((_, modules)) = used.split_last() else {
        return false;
    };
    match modules.split_first() {
        Some((first, rest)) if first == "crate" => {
            let names: Vec<&str> = rest.iter().map(String::as_str).collect();
            rest.len() >= chain.len()
                && rest[rest.len() - chain.len()..] == *chain
                && super::matching::module_path_ends_with(root, path, &names)
        }
        Some((first, rest)) if first == "self" => rest == chain,
        _ => modules == chain,
    }
}

#[cfg(test)]
mod resolve_tests;
#[cfg(test)]
mod tests;
