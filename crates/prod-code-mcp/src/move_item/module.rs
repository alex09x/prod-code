/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use anyhow::{Context, Result};
use std::path::{Path, PathBuf};

use super::types::ModulePath;
use ra_ap_syntax::AstNode;
use ra_ap_syntax::ast::{self, HasName};

/// The file that must declare the module `target` would be: `src/lib.rs` or `src/main.rs` for
/// `src/util.rs`, and `src/a.rs` or `src/a/mod.rs` for `src/a/util.rs`. The first that exists.
pub fn parent_module_file(target: &Path) -> Option<PathBuf> {
    let dir = target.parent()?;
    let candidates = if dir.file_name().is_some_and(|n| n == "src") {
        vec![dir.join("lib.rs"), dir.join("main.rs")]
    } else {
        vec![dir.with_extension("rs"), dir.join("mod.rs")]
    };
    candidates
        .into_iter()
        .find(|p| p.is_file())
        .or_else(|| super::test_crate::parent_module_file(target))
}

/// `text` with `mod name;` (or `pub mod name;`) declared after its last top-level `mod` line, or
/// after its leading inner doc comments and attributes when it has none. That of the tests is often
/// the end of the file, and does not count.
pub fn declare_module(text: &str, name: &str, public: bool) -> String {
    let visibility = if public { "pub " } else { "" };
    declare_module_in(text, name, visibility, ra_ap_syntax::Edition::CURRENT)
}

/// The same with the `lines` of a declaration, behind the `macros` of the file, for a module that has them
/// by their places.
pub(super) fn declare_lines_behind(
    text: &str,
    lines: &str,
    macros: &[String],
    edition: ra_ap_syntax::Edition,
) -> String {
    use super::rust_syntax::{behind_remark, line_end, range, unwrapped};
    let plain = declare_lines_in(text, lines, edition);
    let line = with_ends(text, lines);
    let tree = unwrapped(text, edition).tree;
    let own = tree.syntax().children().filter_map(ast::MacroRules::cast);
    let own = own.filter(|it| {
        let name = it.name().map(|it| it.text().to_string());
        name.is_some_and(|it| macros.contains(&it))
    });
    let ends = own.map(|it| line_end(text, behind_remark(text, range(it.syntax()).end)));
    let Some(end) = ends.max() else { return plain };
    if plain.find(&line).is_some_and(|it| it >= end) {
        return plain;
    }
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let before = if text[..end].ends_with('\n') {
        ""
    } else {
        ending
    };
    let mut out = text.to_string();
    out.insert_str(end, &format!("{before}{ending}{line}{ending}"));
    out
}

pub(crate) fn declare_module_in(
    text: &str,
    name: &str,
    visibility: &str,
    edition: ra_ap_syntax::Edition,
) -> String {
    declare_lines_in(text, &format!("{visibility}mod {name};"), edition)
}

/// The `lines` with the line ends of the `text`, and without one behind them.
fn with_ends(text: &str, lines: &str) -> String {
    let lines = lines.trim_end().replace("\r\n", "\n");
    match text.contains("\r\n") {
        true => lines.replace('\n', "\r\n"),
        false => lines,
    }
}

/// The same with the `lines` of a declaration: its documentation, its attributes and `mod x;`.
pub(crate) fn declare_lines_in(text: &str, lines: &str, edition: ra_ap_syntax::Edition) -> String {
    let declarations = super::rust_syntax::declarations(text, 0..text.len(), edition);
    let tests = super::rust_syntax::Condition::Atom("test".to_string());
    let last = declarations
        .iter()
        .filter(|d| d.inline.is_none() && !d.condition.implies(&tests))
        .next_back();
    use super::rust_syntax::{behind_remark, line_end};
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let at = last.map_or_else(
        || super::preamble::preamble_end(text),
        |d| line_end(text, behind_remark(text, d.span.end)),
    );
    let mark = text.len() - super::rust_syntax::without_mark(text).len();
    let has_none = text[mark..at.max(mark)].trim().is_empty();
    let leading = if has_none { at.max(mark) } else { mark };
    let mut out = text[leading..].to_string();
    let at = at.max(mark) - leading;
    let before = if at > 0 && !out[..at].ends_with('\n') {
        ending
    } else {
        ""
    };
    let blank = if last.is_none() && !out[at..].is_empty() && !out[at..].starts_with(['\n', '\r']) {
        ending
    } else {
        ""
    };
    // A file with nothing but its documentation: `//! All of it.`
    let is_apart = last.is_none() && at > 0 && out[at..].trim().is_empty();
    let is_apart = is_apart && !out[..at].ends_with("\n\n") && !out[..at].ends_with("\n\r\n");
    let before = match is_apart {
        true => format!("{before}{ending}"),
        false => before.to_string(),
    };
    let lines = with_ends(text, lines);
    out.insert_str(at, &format!("{before}{lines}{ending}{blank}"));
    format!("{}{out}", &text[..mark])
}

/// `text` with the `lines` of a declaration at the end of the module in braces whose body is `scope`.
pub(crate) fn declare_in_braces(text: &str, scope: std::ops::Range<usize>, lines: &str) -> String {
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let close = scope.end - 1;
    let line = super::rust_syntax::line_start(text, close);
    let is_apart = text[line..close].trim().is_empty();
    let first = text[line..].trim_start_matches([' ', '\t']);
    let indent = &text[line..text.len() - first.len()];
    let own = lines.lines().map(|it| match it.is_empty() {
        true => ending.to_string(),
        false => format!("{indent}    {it}{ending}"),
    });
    let own: String = own.collect();
    let is_empty = text[scope.start + 1..close].trim().is_empty();
    let above = text[..line].lines().next_back().unwrap_or_default();
    let is_blank_above = is_apart && above.trim().is_empty();
    let blank = if is_empty || is_blank_above {
        ""
    } else {
        ending
    };
    let mut out = text.to_string();
    match is_apart {
        true => out.insert_str(line, &format!("{blank}{own}")),
        // `mod c {}`
        false => out.insert_str(close, &format!("{ending}{blank}{own}{indent}")),
    }
    out
}

/// The crate directory above `file`, and the module `file` is inside it.
///
/// In the ordinary layout `src/lib.rs` and `src/main.rs` are the crate root,
/// `src/a.rs` and `src/a/mod.rs` are both the module `a`. A file reached through `#[path]` is
/// not generally understood. Integration-test targets and their declared path submodules
/// are resolved separately as independent crate roots.
pub fn module_of(file: &Path) -> Result<(PathBuf, ModulePath)> {
    let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let crate_dir = file
        .ancestors()
        .skip(1)
        .find(|dir| dir.join("Cargo.toml").is_file())
        .with_context(|| format!("no Cargo.toml above {}", file.display()))?
        .to_path_buf();
    let manifest = std::fs::read_to_string(crate_dir.join("Cargo.toml"))
        .with_context(|| format!("cannot read {}", crate_dir.join("Cargo.toml").display()))?;
    if let Some(module) = super::test_crate::module_of(&file, &crate_dir)? {
        return Ok((crate_dir, module));
    }
    let krate = crate_name(&manifest).with_context(|| {
        format!(
            "{} names no package",
            crate_dir.join("Cargo.toml").display()
        )
    })?;

    if !file.starts_with(crate_dir.join("src")) {
        let graph = super::ownership::Graph::load(&crate_dir, &file)?;
        let owners = graph.owners(&file, None)?;
        anyhow::ensure!(
            owners.len() == 1,
            "caller {} belongs to multiple Cargo targets; cannot safely spell a trait import",
            file.display()
        );
        let owner = owners.into_iter().next().expect("one Cargo target owner");
        return Ok((crate_dir, owner.module));
    }

    let rel = file.strip_prefix(crate_dir.join("src")).map_err(|_| {
        anyhow::anyhow!(
            "{} is not under {}/src; only the ordinary crate layout is understood",
            file.display(),
            crate_dir.display()
        )
    })?;
    let mut segments: Vec<String> = rel
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect();
    let last = segments.pop().unwrap_or_default();
    match last.strip_suffix(".rs") {
        Some("lib") | Some("main") | Some("mod") => {}
        Some(stem) => segments.push(stem.to_string()),
        None => anyhow::bail!("{} is not a Rust source file", file.display()),
    }
    Ok((crate_dir, ModulePath { krate, segments }))
}

#[derive(Clone)]
pub(crate) struct CargoTargetModule {
    pub module: ModulePath,
    pub identity: String,
}

/// The module and identity of the unique Cargo target that owns `file`.
pub(crate) fn cargo_target_module(file: &Path) -> Result<CargoTargetModule> {
    let file = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    let root = file
        .ancestors()
        .skip(1)
        .find(|dir| dir.join("Cargo.toml").is_file())
        .with_context(|| format!("no Cargo.toml above {}", file.display()))?
        .to_path_buf();
    let graph = super::ownership::Graph::load(&root, &file)?;
    let mut owners = graph.owners(&file, None)?;
    anyhow::ensure!(
        owners.len() == 1,
        "caller {} belongs to multiple Cargo targets; its module identity is ambiguous",
        file.display()
    );
    let owner = owners.pop().expect("one Cargo target owner");
    Ok(CargoTargetModule {
        module: owner.module,
        identity: owner.identity,
    })
}

/// The crate's Rust-spelled name: `[lib] name` when it has one, else `[package] name`.
pub(crate) fn crate_name(manifest: &str) -> Option<String> {
    let mut package = None;
    let mut lib = None;
    let mut section = "";
    for line in manifest.lines() {
        let line = line.trim();
        if line.starts_with('[') {
            section = line.trim_matches(['[', ']'].as_slice());
            continue;
        }
        let Some(rest) = line.strip_prefix("name") else {
            continue;
        };
        let Some(value) = rest.trim_start().strip_prefix('=') else {
            continue;
        };
        let value = value.trim().trim_matches('"').to_string();
        match section {
            "package" => package = Some(value),
            "lib" => lib = Some(value),
            _ => {}
        }
    }
    lib.or(package).map(|n| n.replace('-', "_"))
}
