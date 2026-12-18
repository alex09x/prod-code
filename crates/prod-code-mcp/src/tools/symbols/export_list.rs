/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! An `export { name }` list names what a module exports and declares nothing. A server answers
//! each specifier as a Variable of that name (TypeScript's alias kind), so the specifier is an
//! export site, never a second definition of the function it names (#2265).
//!
//! A script's export lists are found in one pass over its code, and then answer any number of
//! positions, so a long outline does not mask its file once per variable. Only a plain local
//! specifier that repeats a declaration of its file is a duplicate; an alias or a re-export
//! (`export { a as b } from './c'`) names something else and stays.

use super::sources::{RemoteSources, source_text};
use super::types::SymbolHit;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The `export { ... }` lists of one script: its code with comments and literals blanked, where
/// each line starts, the byte span of every list (from its `{` to its `}`), and its names.
#[derive(Default)]
pub(crate) struct ExportLists {
    code: String,
    line_starts: Vec<usize>,
    spans: Vec<(usize, usize)>,
    specifiers: Vec<Specifier>,
}

/// One name of an export list: `name` or `local as exported`. In a list with a `from` clause the
/// `local` name belongs to another module, so it declares nothing in this file.
pub(crate) struct Specifier {
    start: usize,
    end: usize,
    pub(crate) local: String,
    pub(crate) exported: String,
    pub(crate) aliased: bool,
    pub(crate) from: bool,
}

impl Specifier {
    /// A plain local specifier (`export { name }`), the only kind that can repeat a declaration.
    pub(crate) fn is_local_plain(&self) -> bool {
        !self.from && !self.aliased
    }
}

/// Whether `path` is a JavaScript or TypeScript module. Only those are read for export lists, and
/// the check is made before any source is read.
pub(crate) fn is_script(path: &Path) -> bool {
    matches!(
        path.extension().and_then(|e| e.to_str()),
        Some("ts" | "tsx" | "js" | "jsx" | "mts" | "cts" | "mjs" | "cjs")
    )
}

impl ExportLists {
    /// Masks `text` (the script at `path`) once and records its export lists. A text without the
    /// word `export` has none, and is not masked at all.
    pub(crate) fn scan(text: &str, path: &Path) -> Self {
        if !text.contains("export") {
            return Self::default();
        }
        use crate::tools::references::across::{mask_executable_code, masked_code_string};
        let code = masked_code_string(text, &mask_executable_code(text, path));
        let mut open: Vec<(usize, bool)> = Vec::new();
        let mut spans = Vec::new();
        let mut specifiers = Vec::new();
        for (at, byte) in code.bytes().enumerate() {
            match byte {
                b'{' => open.push((at, opens_export_list(&code[..at]))),
                b'}' => {
                    if let Some((start, true)) = open.pop() {
                        let from = follows_from(&code[at + 1..]);
                        parse_specifiers(&code, start, at, from, &mut specifiers);
                        spans.push((start, at));
                    }
                }
                _ => {}
            }
        }
        let line_starts = std::iter::once(0)
            .chain(code.match_indices('\n').map(|(at, _)| at + 1))
            .collect();
        Self {
            code,
            line_starts,
            spans,
            specifiers,
        }
    }

    /// Whether the position `line`, `character` (0-based, as LSP counts them) is inside a list.
    pub(crate) fn contains(&self, line: u64, character: u64) -> bool {
        let Some(at) = self.offset(line, character) else {
            return false;
        };
        self.spans
            .iter()
            .any(|&(open, close)| open < at && at < close)
    }

    /// The specifier at the position `line`, `character`, if the position names one.
    pub(crate) fn specifier_at(&self, line: u64, character: u64) -> Option<&Specifier> {
        let at = self.offset(line, character)?;
        self.specifiers.iter().find(|s| s.start <= at && at < s.end)
    }

    /// Whether a local list (one without `from`) exports `name`, under its own name or another.
    pub(crate) fn exports_local(&self, name: &str) -> bool {
        self.specifiers.iter().any(|s| !s.from && s.local == name)
    }

    /// Whether the position `line`, `character` (0-based) lies outside every `{ }` block, so a
    /// declaration there is top-level; a method, object member or inner function is not.
    pub(crate) fn is_top_level(&self, line: u64, character: u64) -> bool {
        let Some(at) = self.offset(line, character) else {
            return false;
        };
        let mut depth = 0i64;
        for byte in self.code.as_bytes()[..at].iter() {
            match byte {
                b'{' => depth += 1,
                b'}' => depth -= 1,
                _ => {}
            }
        }
        depth <= 0
    }

    /// The byte offset of the position `line`, `character` in the masked code.
    fn offset(&self, line: u64, character: u64) -> Option<usize> {
        let line = line as usize;
        let start = *self.line_starts.get(line)?;
        let end = self
            .line_starts
            .get(line + 1)
            .copied()
            .unwrap_or(self.code.len());
        let row = &self.code[start..end];
        Some(
            start
                + row
                    .char_indices()
                    .nth(character as usize)
                    .map_or(row.len(), |(byte, _)| byte),
        )
    }
}

/// Whether the brace that follows `before` opens an export list: `export {` or `export type {`.
fn opens_export_list(before: &str) -> bool {
    let head = before.trim_end();
    let head = head
        .strip_suffix("type")
        .filter(|rest| rest.ends_with(char::is_whitespace))
        .map_or(head, str::trim_end);
    head.strip_suffix("export")
        .is_some_and(|rest| !rest.ends_with(|c: char| c.is_alphanumeric() || c == '_' || c == '$'))
}

/// Whether the text after a list's `}` starts a `from` clause.
fn follows_from(after: &str) -> bool {
    after.trim_start().strip_prefix("from").is_some_and(|rest| {
        !rest.starts_with(|c: char| c.is_alphanumeric() || c == '_' || c == '$')
    })
}

/// Records each `name` or `local as exported` between the braces at `open` and `close`.
fn parse_specifiers(code: &str, open: usize, close: usize, from: bool, out: &mut Vec<Specifier>) {
    let mut offset = open + 1;
    for piece in code[open + 1..close].split(',') {
        let text = piece.trim();
        let start = offset + (piece.len() - piece.trim_start().len());
        offset += piece.len() + 1;
        let mut words: Vec<&str> = text.split_whitespace().collect();
        if words.len() > 1 && words[0] == "type" {
            words.remove(0);
        }
        let (local, exported, aliased) = match words.as_slice() {
            [name] => (*name, *name, false),
            [local, "as", exported] => (*local, *exported, true),
            _ => continue,
        };
        out.push(Specifier {
            start,
            end: start + text.len(),
            local: local.to_string(),
            exported: exported.to_string(),
            aliased,
            from,
        });
    }
}

/// The specifier an outline symbol names, when the symbol is a Variable inside an export list.
pub(crate) fn specifier_of<'a>(
    lists: &'a ExportLists,
    sym: &serde_json::Value,
) -> Option<&'a Specifier> {
    let start = sym
        .pointer("/selectionRange/start")
        .or_else(|| sym.pointer("/range/start"))?;
    let line = start.get("line")?.as_u64()?;
    let character = start.get("character")?.as_u64()?;
    lists.specifier_at(line, character)
}

/// The top-level names a script declares, for judging duplicate specifiers (#2265). A function,
/// class or type is a declaration; a Variable is one only when its line binds it (`const`, `let`
/// or `var`), so an import is not counted. Specifiers are never declarations.
pub(crate) fn declared_names(
    entries: &[(usize, &serde_json::Value, bool)],
    lists: &ExportLists,
    source_lines: &[&str],
) -> HashSet<String> {
    entries
        .iter()
        .filter(|(depth, _, _)| *depth == 1)
        .filter(|(_, sym, _)| specifier_of(lists, sym).is_none())
        .filter_map(|(_, sym, _)| {
            let name = sym.get("name").and_then(|n| n.as_str())?;
            let kind = sym.get("kind").and_then(|k| k.as_u64()).unwrap_or(0);
            let line = sym.pointer("/range/start/line").and_then(|l| l.as_u64())?;
            let decl = source_lines.get(line as usize).copied().unwrap_or("");
            (kind != 13 || is_binding_line(decl)).then(|| name.to_string())
        })
        .collect()
}

/// Whether a line binds a name with `const`, `let` or `var`, optionally exported.
fn is_binding_line(line: &str) -> bool {
    let line = line.trim_start();
    let line = line.strip_prefix("export ").unwrap_or(line).trim_start();
    ["const ", "let ", "var "]
        .iter()
        .any(|keyword| line.starts_with(keyword))
}

/// What one script tells about its candidates: its export lists, and the 1-based lines that bind
/// a name with `const`, `let` or `var`.
#[derive(Default)]
struct FileExports {
    lists: ExportLists,
    bindings: HashSet<u32>,
}

fn file_exports(path: &Path, remote: &RemoteSources) -> FileExports {
    source_text(path, remote).map_or_else(FileExports::default, |text| FileExports {
        lists: ExportLists::scan(&text, path),
        bindings: text
            .lines()
            .enumerate()
            .filter(|(_, row)| is_binding_line(row))
            .map(|(at, _)| at as u32 + 1)
            .collect(),
    })
}

/// Drops a plain local export specifier (`export { name }`) from the scored candidates when the
/// same file declares that name (#2265): the specifier is the declaration's export site, not a
/// second definition. The declaration must be a candidate above the no-match floor, not another
/// specifier, and a binding when it is a Variable. An alias, a re-export (`from`) and a specifier
/// with no declaration beside it are kept. Each script is read and scanned once.
pub(crate) fn drop_export_specifiers(scored: &mut Vec<(i32, SymbolHit)>, remote: &RemoteSources) {
    let mut files: HashMap<PathBuf, FileExports> = HashMap::new();
    // Per candidate: whether it is an export-list specifier, and whether it is a plain local one.
    let roles: Vec<(bool, bool)> = scored
        .iter()
        .map(|(_, hit)| {
            if !is_script(&hit.path) {
                return (false, false);
            }
            let file = files
                .entry(hit.path.clone())
                .or_insert_with(|| file_exports(&hit.path, remote));
            let spec = file.lists.specifier_at(
                u64::from(hit.line.saturating_sub(1)),
                u64::from(hit.col.saturating_sub(1)),
            );
            (spec.is_some(), spec.is_some_and(Specifier::is_local_plain))
        })
        .collect();
    // Whether candidate `j` can back a drop: a declaration above the floor, in a script.
    let backs = |j: usize| {
        let (score, hit) = &scored[j];
        let is_specifier = roles[j].0;
        let binding = hit.kind != "Variable"
            || files
                .get(&hit.path)
                .is_some_and(|file| file.bindings.contains(&hit.line));
        let top_level = files.get(&hit.path).is_some_and(|file| {
            file.lists.is_top_level(
                u64::from(hit.line.saturating_sub(1)),
                u64::from(hit.col.saturating_sub(1)),
            )
        });
        !is_specifier && *score > -500 && binding && top_level
    };
    let drop: Vec<bool> = (0..scored.len())
        .map(|i| {
            let hit = &scored[i].1;
            roles[i].1
                && (0..scored.len()).any(|j| {
                    j != i
                        && scored[j].1.path == hit.path
                        && scored[j].1.name == hit.name
                        && backs(j)
                })
        })
        .collect();
    if drop.iter().any(|dropped| *dropped) {
        let mut drop = drop.into_iter();
        scored.retain(|_| !drop.next().unwrap_or(false));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 1-based line and column of the first `needle` in `text`.
    fn at(text: &str, needle: &str) -> (u32, u32) {
        for (index, row) in text.lines().enumerate() {
            if let Some(col) = row.find(needle) {
                return (index as u32 + 1, col as u32 + 1);
            }
        }
        panic!("{needle} not in {text}");
    }

    fn specifier(path: &Path, text: &str, needle: &str) -> bool {
        let (line, col) = at(text, needle);
        ExportLists::scan(text, path).contains(u64::from(line - 1), u64::from(col - 1))
    }

    #[test]
    fn issue_2265_an_export_list_specifier_is_not_a_declaration() {
        let path = Path::new("lib/example.js");
        for (text, needle) in [
            ("export { handleThing };\n", "handleThing"),
            ("export type { Shape };\n", "Shape"),
            ("export {\n  alpha,\n  handleThing,\n};\n", "handleThing"),
            (
                "export { a as handleThing } from './b.js';\n",
                "handleThing",
            ),
        ] {
            assert!(specifier(path, text, needle), "{text}");
        }
        for (text, needle) in [
            ("async function handleThing(params) {}\n", "handleThing"),
            ("export function handleThing() {}\n", "handleThing"),
            ("export const { handleThing } = api;\n", "handleThing"),
            ("const api = { handleThing };\n", "handleThing"),
            ("export default { handleThing };\n", "handleThing"),
            ("export class Box {\n  handleThing() {}\n}\n", "handleThing"),
            ("// export { handleThing };\n", "handleThing"),
            ("const s = \"export { handleThing }\";\n", "handleThing"),
        ] {
            assert!(!specifier(path, text, needle), "{text}");
        }
    }

    #[test]
    fn issue_2265_one_scan_answers_every_position_and_only_scripts_are_read() {
        let text = "export { a, b };\nfunction a() {}\nfunction b() {}\n";
        let lists = ExportLists::scan(text, Path::new("lib/example.js"));
        assert!(lists.contains(0, 9) && lists.contains(0, 12));
        assert!(!lists.contains(1, 9) && !lists.contains(2, 9));
        assert!(is_script(Path::new("lib/example.js")));
        assert!(is_script(Path::new("app/view.tsx")));
        assert!(!is_script(Path::new("src/lib.rs")));
        assert!(!is_script(Path::new("notes.md")));
    }
}
