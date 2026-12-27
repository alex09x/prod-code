/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::path::{Path, PathBuf};

use crate::parameter_object::Language;

use super::go_imports::get_go_package;

pub(crate) fn display(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .into_owned()
}

/// What a move says of the `files` that load `other` only now, which does something at `place` then.
pub(super) fn loads_now(files: &[String], other: &str, place: &str) -> Option<String> {
    let (names, end) = named(files)?;
    Some(format!(
        "{names} load{end} {other} now, which does something while it loads ({place})"
    ))
}

/// The same for the `files` that do not load `other` any more.
pub(super) fn loads_no_longer(
    files: &[String],
    other: &str,
    what: &str,
    place: &str,
) -> Option<String> {
    let (names, end) = named(files)?;
    Some(format!(
        "{names} no longer load{end} {other}, which {what} ({place})"
    ))
}

/// The names of `files`, and the end of the verb behind them.
fn named(files: &[String]) -> Option<(String, &'static str)> {
    let (first, rest) = files.split_first()?;
    Some(match rest {
        [] => (first.clone(), "s"),
        [one] => (format!("{first} and {one}"), ""),
        rest => (format!("{first} and {} more", rest.len()), ""),
    })
}

pub(crate) fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

pub(crate) fn display_relative_or_name(from_file: &Path, to_file: &Path) -> String {
    let from_dir = from_file.parent().unwrap_or(Path::new(""));
    let rel = path_relative_from(to_file, from_dir);
    let s = rel.to_string_lossy().replace('\\', "/");
    if s.is_empty() {
        to_file
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default()
    } else {
        s
    }
}

pub(crate) fn module_display_name(file: &Path, root: &Path, lang: Language) -> String {
    match lang {
        Language::Python => python_module_specifier(file, file, root),
        Language::Go => get_go_package(file),
        _ => display(root, file),
    }
}

pub fn is_compatible_language_family(a: Language, b: Language) -> bool {
    if a == b {
        return true;
    }
    matches!(
        (a, b),
        (Language::TypeScript, Language::JavaScript)
            | (Language::JavaScript, Language::TypeScript)
            | (Language::Cpp, Language::C)
            | (Language::C, Language::Cpp)
    )
}

pub fn path_relative_from(path: &Path, base: &Path) -> PathBuf {
    let path_comps: Vec<_> = path.components().collect();
    let base_comps: Vec<_> = base.components().collect();

    let mut common = 0;
    while common < path_comps.len()
        && common < base_comps.len()
        && path_comps[common] == base_comps[common]
    {
        common += 1;
    }

    let mut result = PathBuf::new();
    for _ in common..base_comps.len() {
        result.push("..");
    }
    for comp in &path_comps[common..] {
        result.push(comp.as_os_str());
    }
    if result.as_os_str().is_empty() {
        PathBuf::from(".")
    } else {
        result
    }
}

const EXTENSIONS: [&str; 9] = [
    ".d.ts", ".tsx", ".ts", ".jsx", ".js", ".mjs", ".mts", ".cjs", ".cts",
];

/// The extension of a script that `path` ends with.
pub(super) fn extension(path: &str) -> &'static str {
    let of_a_script = EXTENSIONS.iter().find(|ext| path.ends_with(**ext));
    of_a_script.copied().unwrap_or_default()
}

pub(super) fn without_extension(path: &str) -> &str {
    &path[..path.len() - extension(path).len()]
}

pub fn relative_import_specifier(from_file: &Path, to_file: &Path) -> String {
    let from_dir = from_file.parent().unwrap_or(Path::new(""));
    let mut to_str = to_file.to_string_lossy().into_owned();
    for ext in &[".d.ts", ".tsx", ".ts", ".jsx", ".js"] {
        if let Some(stripped) = to_str.strip_suffix(ext) {
            to_str = stripped.to_string();
            break;
        }
    }
    let to_path = PathBuf::from(&to_str);
    let rel = path_relative_from(&to_path, from_dir);
    let mut s = rel.to_string_lossy().replace('\\', "/");
    if !s.starts_with("./") && !s.starts_with("../") {
        s = format!("./{s}");
    }
    s
}

/// The name by which Python imports the module in `to_file`: `shop.a` for `src/shop/a.py`.
pub fn python_module_specifier(_from_file: &Path, to_file: &Path, root: &Path) -> String {
    super::py::module_name(to_file, root)
}

pub fn is_symbol_used(content: &str, symbol: &str) -> bool {
    for (at, _) in content.match_indices(symbol) {
        if at > 0 {
            let prev = content[..at].chars().next_back().unwrap();
            if prev.is_alphanumeric() || prev == '_' {
                continue;
            }
        }
        let after = &content[at + symbol.len()..];
        if after.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
            continue;
        }
        let line_start = content[..at].rfind('\n').map_or(0, |p| p + 1);
        let before_on_line = content[line_start..at].trim_start();
        if before_on_line.starts_with("//")
            || before_on_line.starts_with('#')
            || before_on_line.starts_with('*')
        {
            continue;
        }
        return true;
    }
    false
}
