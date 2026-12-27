/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::path::Path;

use anyhow::Result;

use crate::parameter_object::Language;

use super::go_imports::{
    add_go_import, get_go_package, go_package_is_used, rewrite_go_cross_pkg_in_source,
};
use super::specifiers::{display_relative_or_name, is_symbol_used};

/// `content` of `file` with `import { <sym> } from "<rel_path>";`, and whether it was missing.
pub fn insert_or_merge_ts_import(
    content: &str,
    file: &Path,
    sym: &str,
    rel_path: &str,
) -> (String, bool) {
    let wanted = super::js::Wanted {
        kind: super::js::Kind::Named,
        entry: sym,
        module: rel_path,
        is_type: false,
        attributes: "",
        above: "",
    };
    let text = super::js::with_import(content, file, &wanted);
    let is_new = text != content;
    (text, is_new)
}

/// `content` with `from <module> import <sym>`, and whether it was missing.
pub fn insert_or_merge_py_import(content: &str, sym: &str, module: &str) -> (String, bool) {
    let text = super::py::with_import(content, module, sym);
    let is_new = text != content;
    (text, is_new)
}

pub fn carry_imports_polyglot(
    source_text: &str,
    item_text: &str,
    target_text: &str,
    lang: Language,
) -> (String, Vec<String>) {
    let mut out = target_text.to_string();
    let mut notes = Vec::new();

    match lang {
        Language::Go => {
            let go_packages = [
                "fmt", "strings", "os", "io", "time", "errors", "sync", "bytes", "math", "path",
                "sort",
            ];
            for pkg in go_packages {
                if go_package_is_used(item_text, pkg) && !out.contains(&format!("\"{pkg}\"")) {
                    out = add_go_import(&out, pkg);
                    notes.push(format!("carried import \"{pkg}\""));
                }
            }
        }
        Language::Swift => {
            for line in source_text.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("import ") {
                    let mod_name = trimmed.strip_prefix("import ").unwrap_or("").trim();
                    if !mod_name.is_empty() && !out.contains(trimmed) {
                        out = format!("{trimmed}\n{out}");
                        notes.push(format!("carried `{trimmed}`"));
                    }
                }
            }
        }
        Language::Cpp | Language::C => {
            for line in source_text.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("#include") && !out.contains(trimmed) {
                    out = format!("{trimmed}\n{out}");
                    notes.push(format!("carried `{trimmed}`"));
                }
            }
        }
        // These go by their syntax trees.
        Language::Rust | Language::TypeScript | Language::JavaScript | Language::Python => {}
        Language::Java => {
            for line in source_text.lines() {
                let trimmed = line.trim();
                if trimmed.starts_with("import ") && !out.contains(trimmed) {
                    out = format!("{trimmed}\n{out}");
                    notes.push(format!("carried `{trimmed}`"));
                }
            }
        }
    }

    (out, notes)
}

pub fn update_source_imports(
    source_text: &str,
    decl_name: &str,
    source_file: &Path,
    target_file: &Path,
    root: &Path,
    lang: Language,
) -> Result<(String, Option<String>)> {
    if !is_symbol_used(source_text, decl_name) {
        return Ok((source_text.to_string(), None));
    }

    match lang {
        Language::Go => {
            let src_pkg = get_go_package(source_file);
            let tgt_pkg = get_go_package(target_file);
            if source_file.parent() == target_file.parent() {
                Ok((
                    source_text.to_string(),
                    Some(format!("same package `{src_pkg}`: direct access")),
                ))
            } else {
                let (new_text, note) = rewrite_go_cross_pkg_in_source(
                    source_text,
                    decl_name,
                    &tgt_pkg,
                    source_file,
                    target_file,
                    root,
                )?;
                Ok((new_text, (!note.is_empty()).then_some(note)))
            }
        }
        Language::Cpp | Language::C => {
            let rel = display_relative_or_name(source_file, target_file);
            let include_line = format!("#include \"{rel}\"");
            if source_text.contains(&include_line) {
                Ok((source_text.to_string(), None))
            } else {
                let new_text = format!("{include_line}\n{source_text}");
                Ok((new_text, Some(format!("included \"{rel}\""))))
            }
        }
        Language::Swift => Ok((
            source_text.to_string(),
            Some("same module: direct access".to_string()),
        )),
        Language::Rust
        | Language::Java
        | Language::TypeScript
        | Language::JavaScript
        | Language::Python => Ok((source_text.to_string(), None)),
    }
}
