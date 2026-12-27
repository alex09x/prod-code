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
    add_go_import, get_go_package, go_module_import_path, go_package_is_used,
    rewrite_go_cross_pkg_in_source,
};
use super::specifiers::{display, display_relative_or_name, is_symbol_used};

pub fn rewrite_caller_imports(
    caller_text: &str,
    decl_name: &str,
    caller_file: &Path,
    source_file: &Path,
    target_file: &Path,
    root: &Path,
    lang: Language,
) -> Option<(String, String)> {
    rewrite_caller_imports_checked(
        caller_text,
        decl_name,
        caller_file,
        source_file,
        target_file,
        root,
        lang,
    )
    .ok()
    .flatten()
}

pub(crate) fn rewrite_caller_imports_checked(
    caller_text: &str,
    decl_name: &str,
    caller_file: &Path,
    source_file: &Path,
    target_file: &Path,
    root: &Path,
    lang: Language,
) -> Result<Option<(String, String)>> {
    match lang {
        Language::Go => {
            if source_file.parent() == target_file.parent() {
                return Ok(None);
            }
            let src_pkg = get_go_package(source_file);
            let tgt_pkg = get_go_package(target_file);
            let caller_pkg = get_go_package(caller_file);

            if caller_file.parent() == source_file.parent() && caller_pkg == src_pkg {
                if !is_symbol_used(caller_text, decl_name) {
                    return Ok(None);
                }
                let (rewritten, note) = rewrite_go_cross_pkg_in_source(
                    caller_text,
                    decl_name,
                    &tgt_pkg,
                    caller_file,
                    target_file,
                    root,
                )?;
                return Ok((!note.is_empty()).then_some((rewritten, note)));
            }

            if src_pkg == tgt_pkg {
                return Ok(None);
            }
            let old_call = format!("{src_pkg}.{decl_name}");
            let new_call = format!("{tgt_pkg}.{decl_name}");
            if caller_text.contains(&old_call) {
                let mut replaced = caller_text.replace(&old_call, &new_call);
                let src_pkg_path = display(root, source_file.parent().unwrap_or(root));
                let tgt_pkg_path = display(root, target_file.parent().unwrap_or(root));
                if !go_package_is_used(&replaced, &src_pkg) && replaced.contains(&src_pkg_path) {
                    replaced = replaced.replace(&src_pkg_path, &tgt_pkg_path);
                } else if let Ok(target_import_path) =
                    go_module_import_path(target_file.parent().unwrap_or(root))
                    && !replaced.contains(&format!("\"{target_import_path}\""))
                {
                    replaced = add_go_import(&replaced, &target_import_path);
                }
                return Ok(Some((
                    replaced,
                    format!("rewrote `{old_call}` to `{new_call}`"),
                )));
            }
            Ok(None)
        }
        Language::Cpp | Language::C => {
            let src_hdr = display_relative_or_name(caller_file, source_file);
            let tgt_hdr = display_relative_or_name(caller_file, target_file);
            let old_inc = format!("#include \"{src_hdr}\"");
            let new_inc = format!("#include \"{tgt_hdr}\"");
            if caller_text.contains(&old_inc) && !caller_text.contains(&new_inc) {
                let replaced = caller_text.replace(&old_inc, &format!("{old_inc}\n{new_inc}"));
                return Ok(Some((replaced, format!("included \"{tgt_hdr}\""))));
            }
            Ok(None)
        }
        _ => Ok(None),
    }
}
