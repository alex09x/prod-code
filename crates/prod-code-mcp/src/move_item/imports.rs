/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

/// A `use` statement's full text, from `use` to the `;`, and where it ends.
pub(crate) fn use_statements(text: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut at = 0;
    for (offset, _) in text.match_indices("use ") {
        if offset < at {
            continue;
        }
        // Only a statement in column zero, so `pub use` counts while an indented `use` — one
        // inside a function body or a test module — is somebody else's import, not the file's.
        let line_start = text[..offset].rfind('\n').map(|i| i + 1).unwrap_or(0);
        let before = &text[line_start..offset];
        if !before.is_empty()
            && before != "pub "
            && !(before.starts_with("pub(") && before.ends_with(") "))
        {
            continue;
        }
        let Some(semi) = text[offset..].find(';') else {
            continue;
        };
        out.push((line_start, offset + semi + 1));
        at = offset + semi + 1;
    }
    out
}

/// Takes `name` out of every `use` statement in `text` that brings it in.
///
/// Returns the new text and what it did, so the report can say it. A grouped import keeps its
/// other names; a statement that imported nothing else goes away with its line.
pub fn drop_import(text: &str, name: &str) -> (String, Vec<String>) {
    let brings_in = |stmt: &str| leaf_names(stmt).iter().any(|leaf| leaf == name);
    let mut out = text.to_string();
    let mut notes = Vec::new();
    for _ in 0..64 {
        // Only a statement whose every leaf is accounted for is rewritten: a leaf the scans
        // miss (`sub:: *`, one behind a block comment) went with the statement.
        let Some((start, end)) = use_statements(&out).into_iter().find(|(s, e)| {
            let stmt = &out[*s..*e];
            brings_in(stmt) && every_leaf_accounted(stmt)
        }) else {
            break;
        };
        let stmt = out[start..end].to_string();
        let leaves = leaf_names(&stmt);
        // A group that also holds a glob or a `Trait as _` keeps them: counting only the named
        // leaves dropped the whole statement with them.
        let replacement = if leaves.len() + unnamed_entries(&stmt).len() <= 1 {
            notes.push(format!("dropped `{}`", stmt.trim()));
            String::new()
        } else {
            let shrunk = remove_from_group(&stmt, name);
            notes.push(format!("narrowed `{}` to `{}`", stmt.trim(), shrunk.trim()));
            shrunk
        };
        let mut tail_end = end;
        if replacement.is_empty() {
            // Take the newline with the line, or an empty line is left behind.
            if out[tail_end..].starts_with("\r\n") {
                tail_end += 2;
            } else if out[tail_end..].starts_with('\n') {
                tail_end += 1;
            }
        }
        out.replace_range(start..tail_end, &replacement);
    }
    for (start, end) in use_statements(&out) {
        let stmt = &out[start..end];
        if brings_in(stmt) && !every_leaf_accounted(stmt) {
            notes.push(format!(
                "left `{}` as it is: not every entry in it could be read; take `{name}` out by \
                 hand",
                stmt.trim()
            ));
        }
    }
    (out, notes)
}

/// Whether the named and the unnamed leaves found in `stmt` are all the leaves it has, and it
/// holds no block comment the scans cannot read.
fn every_leaf_accounted(stmt: &str) -> bool {
    if stmt.contains("/*") {
        return false;
    }
    let clean = without_line_comments(stmt);
    let total = match clean.split_once('{') {
        Some((_, rest)) => count_leaves(rest.rsplit_once('}').map_or(rest, |(group, _)| group)),
        None => 1,
    };
    leaf_names(stmt).len() + unnamed_entries(stmt).len() == total
}

fn count_leaves(group: &str) -> usize {
    split_top_level_commas(group)
        .into_iter()
        .map(str::trim)
        .filter(|seg| !seg.is_empty())
        .map(|seg| match (seg.find('{'), seg.rfind('}')) {
            (Some(open), Some(close)) if close > open => count_leaves(&seg[open + 1..close]),
            _ => 1,
        })
        .sum()
}

/// `seg` with no whitespace around `::` and single spaces elsewhere: `sub:: *` is `sub::*`.
fn compact_path(seg: &str) -> String {
    seg.split("::")
        .map(|part| part.split_whitespace().collect::<Vec<_>>().join(" "))
        .collect::<Vec<_>>()
        .join("::")
}

fn is_valid_rust_ident(s: &str) -> bool {
    let s = s.strip_prefix("r#").unwrap_or(s);
    !s.is_empty()
        && s != "_"
        && s != "self"
        && s != "super"
        && s != "crate"
        && s.chars()
            .next()
            .is_some_and(|c| c.is_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_alphanumeric() || c == '_')
}

fn split_top_level_commas(s: &str) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut start = 0usize;
    for (idx, ch) in s.char_indices() {
        match ch {
            '{' => depth += 1,
            '}' => depth = depth.saturating_sub(1),
            ',' if depth == 0 => {
                parts.push(&s[start..idx]);
                start = idx + 1;
            }
            _ => {}
        }
    }
    parts.push(&s[start..]);
    parts
}

fn collect_use_group_entries(prefix: &str, group: &str, out: &mut Vec<(String, String)>) {
    for raw in split_top_level_commas(group) {
        let seg = raw.trim();
        if seg.is_empty() {
            continue;
        }
        if let Some(open) = seg.find('{')
            && let Some(close) = seg.rfind('}')
            && close > open
        {
            let sub = seg[..open].trim().trim_end_matches("::").trim();
            let combined = match (prefix.is_empty(), sub.is_empty()) {
                (true, _) => sub.to_string(),
                (false, true) => prefix.to_string(),
                (false, false) => format!("{prefix}::{sub}"),
            };
            collect_use_group_entries(&combined, &seg[open + 1..close], out);
            continue;
        }
        if seg == "self" {
            let leaf = prefix.rsplit("::").next().unwrap_or(prefix).trim();
            if is_valid_rust_ident(leaf) && !prefix.is_empty() {
                out.push((prefix.to_string(), leaf.to_string()));
            }
            continue;
        }
        let rel_path = if prefix.is_empty() {
            seg.to_string()
        } else {
            format!("{prefix}::{seg}")
        };
        let leaf = if let Some((_, alias)) = seg.split_once(" as ") {
            alias.trim()
        } else {
            seg.rsplit("::").next().unwrap_or(seg).trim()
        };
        if is_valid_rust_ident(leaf) {
            out.push((rel_path, leaf.to_string()));
        }
    }
}

/// Returns `(rel_path_from_first_brace_or_full, leaf_ident)` for every named item imported by `stmt`.
/// Glob imports (`*`) and stray punctuation are excluded (#1117).
pub(crate) fn use_tree_entries(stmt: &str) -> Vec<(String, String)> {
    let Some(at) = stmt.find("use ") else {
        return Vec::new();
    };
    let clean = without_line_comments(&stmt[at + 4..]);
    let body = clean.trim().trim_end_matches(';').trim();
    let mut out = Vec::new();
    if let Some(open) = body.find('{')
        && let Some(close) = body.rfind('}')
        && close > open
    {
        collect_use_group_entries("", &body[open + 1..close], &mut out);
    } else {
        let leaf = if let Some((_, alias)) = body.split_once(" as ") {
            alias.trim()
        } else {
            body.rsplit("::").next().unwrap_or(body).trim()
        };
        if is_valid_rust_ident(leaf) {
            out.push((body.to_string(), leaf.to_string()));
        }
    }
    out
}

fn without_line_comments(text: &str) -> String {
    text.lines()
        .map(|line| line.split("//").next().unwrap_or(line))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The names a `use` statement actually brings into scope.
pub(crate) fn leaf_names(stmt: &str) -> Vec<String> {
    use_tree_entries(stmt)
        .into_iter()
        .map(|(_, leaf)| leaf)
        .collect()
}

/// The same statement without `name` in its group.
pub(crate) fn remove_from_group(stmt: &str, name: &str) -> String {
    let Some((head, rest)) = stmt.split_once('{') else {
        return stmt.to_string();
    };
    let (_, tail) = rest.rsplit_once('}').unwrap_or((rest, ""));
    let entries = use_tree_entries(stmt);
    let mut kept: Vec<String> = entries
        .into_iter()
        .filter(|(_, leaf)| leaf != name)
        .map(|(rel, _)| rel)
        .collect();
    // Entries that bring in no name (`*`, `Trait as _`, `self`) are kept too: rebuilt from the
    // named leaves alone, the group lost them.
    kept.extend(unnamed_entries(stmt));
    format!("{head}{{{}}}{tail}", kept.join(", "))
}

/// The entries of a `use` group that name nothing, a glob or an anonymous trait import, at any
/// depth: `sub::{*, Trait as _}` gives `sub::*` and `sub::Trait as _`, paths from the first brace
/// as the named entries are.
fn unnamed_entries(stmt: &str) -> Vec<String> {
    // Without line comments, as the named entries are read: `* // note` is still a glob.
    let stmt = without_line_comments(stmt);
    let Some((_, rest)) = stmt.split_once('{') else {
        return Vec::new();
    };
    let group = rest.rsplit_once('}').map_or(rest, |(group, _)| group);
    let mut out = Vec::new();
    collect_unnamed("", group, &mut out);
    out
}

fn collect_unnamed(prefix: &str, group: &str, out: &mut Vec<String>) {
    let join = |seg: &str| {
        if prefix.is_empty() {
            seg.to_string()
        } else {
            format!("{prefix}::{seg}")
        }
    };
    for raw in split_top_level_commas(group) {
        let seg = raw.trim();
        if let Some(open) = seg.find('{')
            && let Some(close) = seg.rfind('}')
            && close > open
        {
            let sub = seg[..open].trim().trim_end_matches("::").trim();
            let nested = if sub.is_empty() {
                prefix.to_string()
            } else {
                join(sub)
            };
            collect_unnamed(&nested, &seg[open + 1..close], out);
        } else {
            // Tokens may be spaced (`sub:: *`, `Trait  as  _`).
            let seg = compact_path(seg);
            if seg == "*" || seg.ends_with("::*") || seg.ends_with(" as _") {
                out.push(join(&seg));
            }
        }
    }
}

/// `text` with `use_line` added, after the imports it already has.
pub fn add_import(text: &str, use_line: &str) -> String {
    if text.contains(use_line) {
        return text.to_string();
    }
    let after = use_statements(text)
        .last()
        .map(|(_, end)| super::rust_syntax::behind_remark(text, *end))
        .unwrap_or_else(|| super::preamble::preamble_end(text));
    let mut out = text.to_string();
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let is_behind = after == out.len() && after > 0 && !out.ends_with('\n');
    let insert = if is_behind || out[after..].starts_with(['\n', '\r']) {
        format!("{ending}{use_line}")
    } else {
        format!("{use_line}{ending}")
    };
    out.insert_str(after, &insert);
    out
}
