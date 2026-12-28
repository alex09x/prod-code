/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Lexical declaration-line matcher (`declared_at`) and bounded local declaration fallback when a
//! primary `workspace/symbol` call reaches its timeout budget (#1118).

use super::across_projects::read_name_scan_text;
use super::types::SymbolHit;
use super::unindexed::collect_candidate_files;
use std::path::Path;

const KEYWORDS: &[&str] = &[
    "fn",
    "struct",
    "enum",
    "trait",
    "type",
    "union",
    "mod",
    "const",
    "static",
    "macro_rules!",
    "func",
    "function",
    "class",
    "interface",
    "def",
    "protocol",
    "actor",
    "extension",
    "typealias",
    "var",
    "let",
    "val",
];

/// The declarations of `name` in `text`, the file at `path`, as (0-based line, 0-based char
/// column), read with comments and string literals blanked out: `// fn Ghost()` and
/// `"fn Ghost()"` declare nothing (#1421).
pub(crate) fn code_declarations(text: &str, path: &Path, name: &str) -> Vec<(usize, usize)> {
    use crate::tools::references::across::{mask_executable_code, masked_code_string};
    // Blanking keeps every byte and line break where it was.
    let code = masked_code_string(text, &mask_executable_code(text, path));
    code.lines()
        .zip(text.lines())
        .enumerate()
        .filter_map(|(index, (code_line, line))| {
            let col = declared_at(code_line, name)?;
            let byte = code_line
                .char_indices()
                .nth(col)
                .map_or(code_line.len(), |(at, _)| at);
            Some((index, line.get(..byte)?.chars().count()))
        })
        .collect()
}

/// The 0-based column where `line` declares `name`: the name right after a declaring keyword
/// (`fn`, `struct`, `func`, `class`, `def`, ...) or after a Go method's receiver
/// (`func (s *T) name`). `None` for a line that only uses it.
pub(crate) fn declared_at(line: &str, name: &str) -> Option<usize> {
    if name.is_empty() {
        return None;
    }
    line.match_indices(name).find_map(|(start, _)| {
        declares(&line[..start], &line[start + name.len()..]).then(|| line[..start].chars().count())
    })
}

/// Test the identifier at the known byte boundaries without rescanning the line.
fn declares(before: &str, after: &str) -> bool {
    if after.starts_with(|c: char| c.is_alphanumeric() || c == '_') {
        return false;
    }
    let trimmed = before.trim_end();
    if trimmed.len() == before.len() {
        return false;
    }
    let last = trimmed
        .rsplit(|c: char| c.is_whitespace() || c == '(')
        .next()
        .unwrap_or("");
    // In `let Kind::Variant = value`, Kind is a use of the enum.
    // Counting it as a second declaration blocks the cold lookup (#2256).
    let after = after.trim_start();
    if last == "let" && after.starts_with("::") {
        return false;
    }
    if KEYWORDS.contains(&last)
        || (trimmed.ends_with(')') && trimmed.trim_start().starts_with("func"))
    {
        return true;
    }
    // Binding modes are part of a Rust pattern, not part of its identifier (#1148).
    let mut words = trimmed.split_whitespace().rev();
    let mut word = words.next();
    if word == Some("mut") {
        word = words.next();
    }
    if word == Some("ref") {
        word = words.next();
    }
    if word == Some("let") {
        return true;
    }
    if after.starts_with(':') && !after.starts_with("::") {
        let before_trimmed = trimmed.trim_start();
        if before_trimmed.is_empty()
            || before_trimmed == "pub"
            || before_trimmed.starts_with("pub(")
            || before_trimmed == "mut"
            || before_trimmed == "val"
            || before_trimmed == "var"
            || before_trimmed == "let"
            || before_trimmed == "public"
            || before_trimmed == "private"
            || before_trimmed == "protected"
            || before_trimmed == "readonly"
        {
            return true;
        }
    }
    false
}

/// Whether the name at the 0-based column `col` of `line` is that of an item (`fn`, `struct`,
/// `class`, `def`, a Go method) and not of a variable or a field.
pub(crate) fn names_item(line: &str, col: usize) -> bool {
    let before: String = line.chars().take(col).collect();
    let before = before.trim_end();
    let last = before
        .rsplit(|c: char| c.is_whitespace() || c == '(')
        .next();
    let item = |word: &str| KEYWORDS.contains(&word) && !matches!(word, "var" | "let" | "val");
    last.is_some_and(item) || (before.ends_with(')') && before.trim_start().starts_with("func"))
}

/// Scans local source files (including Rust) for exact or prefix declarations matching `name`
/// when `workspace/symbol` reaches its primary timeout budget while an analyzer is still loading
/// or contending on a lock (#1118).
///
/// Items come first, those of exactly this name before the others, and variables and fields fill
/// what is left of `limit`: in the order of the files thirty `let platform` hid `fn platform`.
/// `None` when the time was not enough to read every file.
pub(crate) fn scan_timeout_fallback_declarations(
    root: &Path,
    name: &str,
    hint: Option<&Path>,
    limit: usize,
) -> Option<Vec<SymbolHit>> {
    let limit = limit.clamp(1, 50);
    let found = scan_declarations(root, name, hint, limit, |[of_the_name, ..]| {
        of_the_name.len() >= limit
    });
    Some(found?.into_iter().flatten().take(limit).collect())
}

/// The items of the name, the other items, and the rest.
pub(super) type Ranked = [Vec<SymbolHit>; 3];

/// How long the sources are read for a name. prod-code's own 2,700 files take less than a second.
const SCAN_TIME: std::time::Duration = std::time::Duration::from_secs(5);

/// The declarations in the files up to the one with which `is_enough` holds, at most `max_hits`
/// of each rank. `None` when the time ends before: the one function found by then need not be the
/// only one.
pub(super) fn scan_declarations(
    root: &Path,
    name: &str,
    hint: Option<&Path>,
    max_hits: usize,
    is_enough: impl Fn(&Ranked) -> bool,
) -> Option<Ranked> {
    let mut hits = Ranked::default();
    if name.is_empty() || !name.chars().all(|c| c.is_alphanumeric() || c == '_') {
        return Some(hits);
    }
    let _stage = crate::sync::types::local_scan_stage();
    let deadline = std::time::Instant::now() + SCAN_TIME;
    for path in collect_candidate_files(root, hint, true) {
        if is_enough(&hits) {
            break;
        }
        if std::time::Instant::now() >= deadline {
            return None;
        }
        let Some(text) = read_name_scan_text(&path) else {
            continue;
        };
        if !text.contains(name) {
            continue;
        }
        use crate::tools::references::across::{mask_executable_code, masked_code_string};
        let code = masked_code_string(&text, &mask_executable_code(&text, &path));
        for (index, (line, original)) in code.lines().zip(text.lines()).enumerate() {
            if std::time::Instant::now() >= deadline {
                return None;
            }
            if !line.contains(name) {
                continue;
            }
            for (ident, col) in identifiers(line, Some(deadline))? {
                if std::time::Instant::now() >= deadline {
                    return None;
                }
                if ident.eq_ignore_ascii_case(name)
                    || (name.len() >= 3
                        && ident
                            .to_ascii_lowercase()
                            .starts_with(&name.to_ascii_lowercase()))
                {
                    let byte = line
                        .char_indices()
                        .nth(col)
                        .map_or(line.len(), |(at, _)| at);
                    let Some(prefix) = original.get(..byte) else {
                        continue;
                    };
                    let rank = match (names_item(line, col), ident == name) {
                        (true, true) => 0,
                        (true, false) => 1,
                        (false, _) => 2,
                    };
                    if hits[rank].len() < max_hits {
                        hits[rank].push(SymbolHit {
                            path: path.clone(),
                            name: ident,
                            kind: "Declaration",
                            container: None,
                            line: index as u32 + 1,
                            col: prefix.chars().count() as u32 + 1,
                        });
                    }
                }
            }
        }
    }
    Some(hits)
}

pub(crate) fn declared_identifiers_on_line(line: &str) -> Vec<(String, usize)> {
    identifiers(line, None).unwrap_or_default()
}

fn identifiers(line: &str, deadline: Option<std::time::Instant>) -> Option<Vec<(String, usize)>> {
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    let mut start = None;
    let end = std::iter::once((line.len(), ' '));
    for (col, (byte, ch)) in line.char_indices().chain(end).enumerate() {
        if col % 1024 == 0 && deadline.is_some_and(|end| std::time::Instant::now() >= end) {
            return None;
        }
        if ch.is_alphabetic() || ch == '_' {
            start.get_or_insert((byte, col));
        } else if !ch.is_alphanumeric()
            && let Some((at, column)) = start.take()
        {
            let ident = &line[at..byte];
            if !KEYWORDS.contains(&ident)
                && declares(&line[..at], &line[byte..])
                && seen.insert(ident)
            {
                out.push((ident.to_owned(), column));
            }
        }
    }
    Some(out)
}

/// Returns `true` when `path` is a standard Cargo target root (`src/lib.rs`, `src/main.rs`,
/// `build.rs`, or `{tests,examples,benches,src/bin}/<name>.rs` or `<name>/main.rs`) under a
/// package directory containing `Cargo.toml` (#1777).
pub(crate) fn is_cargo_target_root(path: &Path) -> bool {
    if path.extension().and_then(|e| e.to_str()) != Some("rs") {
        return false;
    }
    let Some(parent) = path.parent() else {
        return false;
    };
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if file_name == "build.rs" && parent.join("Cargo.toml").is_file() {
        return true;
    }
    let Some(grandparent) = parent.parent() else {
        return false;
    };
    let parent_name = parent
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default();
    if parent_name == "src"
        && matches!(file_name, "lib.rs" | "main.rs")
        && grandparent.join("Cargo.toml").is_file()
    {
        return true;
    }
    if matches!(parent_name, "tests" | "examples" | "benches")
        && grandparent.join("Cargo.toml").is_file()
    {
        return true;
    }
    if let Some(great_grandparent) = grandparent.parent() {
        let gp_name = grandparent
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or_default();
        if parent_name == "bin"
            && gp_name == "src"
            && great_grandparent.join("Cargo.toml").is_file()
        {
            return true;
        }
        if file_name == "main.rs"
            && matches!(gp_name, "tests" | "examples" | "benches")
            && great_grandparent.join("Cargo.toml").is_file()
        {
            return true;
        }
    }
    false
}

#[cfg(test)]
mod tests;
