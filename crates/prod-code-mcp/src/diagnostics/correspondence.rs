/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Conservative occurrence correspondence: a line must have the same partner in every
//! longest common subsequence. Picking just one diff alignment can hide a new occurrence.

use std::ops::Range;
use std::path::Path;

use crate::lang::language_id_for_path;

/// Return the earliest and latest embeddings of a complete subsequence, if it is one.
fn embeddings(needle: &[&str], haystack: &[&str]) -> Option<(Vec<usize>, Vec<usize>)> {
    let mut earliest = Vec::with_capacity(needle.len());
    let mut cursor = 0;
    for line in needle {
        cursor += haystack[cursor..]
            .iter()
            .position(|candidate| candidate == line)?;
        earliest.push(cursor);
        cursor += 1;
    }
    let mut latest = Vec::with_capacity(needle.len());
    cursor = haystack.len();
    for line in needle.iter().rev() {
        cursor = haystack[..cursor]
            .iter()
            .rposition(|candidate| candidate == line)?;
        latest.push(cursor);
    }
    latest.reverse();
    Some((earliest, latest))
}

/// Without a language's structural context, retain all code lines in order. Arbitrary
/// inserted/deleted code can change ownership even when one snapshot embeds in the other.
/// Permit blank lines and inert whole-line comments for known slash-comment languages
/// and Python. Hash comments use the same restricted alphabet as slash comments.
/// The comment alphabet excludes literal/interpolation/comment delimiters: even inside
/// a multiline literal these lines cannot open or close a different lexical context.
pub(super) fn whole_snapshot_embedding(before: &str, after: &str, file: &str) -> bool {
    // A new blank/comment line can terminate an existing escaped-newline directive.
    // Without a language lexer, do not certify edits across line continuations.
    if before != after
        && [before, after]
            .iter()
            .any(|text| text.contains("\\\n") || text.contains("\\\r\n"))
    {
        return false;
    }
    let comment_prefix = match language_id_for_path(Path::new(file)) {
        "typescript" | "typescriptreact" | "javascript" | "javascriptreact" | "go" | "c"
        | "cpp" | "java" | "kotlin" | "csharp" | "swift" => Some("//"),
        "python" => Some("#"),
        _ => None,
    };
    let significant = |line: &&str| {
        let line = line.trim();
        !line.is_empty()
            && !comment_prefix.is_some_and(|prefix| {
                line.strip_prefix(prefix).is_some_and(|comment| {
                    comment
                        .bytes()
                        .all(|byte| byte.is_ascii_alphanumeric() || b" \t.,!?_-".contains(&byte))
                })
            })
    };
    before
        .lines()
        .filter(significant)
        .eq(after.lines().filter(significant))
}

/// Whether `after` differs from `before` only inside lines, without touching their lexical
/// shape, as a rename's edits do (#1491). There are as many lines, no line continuation, and
/// each changed line keeps its sequence of brackets, quotes and comment markers. No scope can
/// open, close or move then, so a line left byte-for-byte as it was is the same line.
pub(super) fn in_line_token_edit(before: &str, after: &str) -> bool {
    if [before, after]
        .iter()
        .any(|text| text.contains("\\\n") || text.contains("\\\r\n"))
    {
        return false;
    }
    let shape = |line: &str| -> String {
        line.chars()
            .filter(|c| {
                matches!(
                    c,
                    '{' | '}' | '(' | ')' | '[' | ']' | '"' | '\'' | '`' | '/' | '*' | '#'
                )
            })
            .collect()
    };
    let (old, new): (Vec<_>, Vec<_>) = (before.lines().collect(), after.lines().collect());
    old.len() == new.len()
        && old
            .iter()
            .zip(&new)
            .all(|(a, b)| a == b || shape(a) == shape(b))
}

/// For an [`in_line_token_edit`]: each new line's old line, where the line did not change.
pub(super) fn same_lines(before: &str, after: &str) -> Vec<Option<u32>> {
    before
        .lines()
        .zip(after.lines())
        .enumerate()
        .map(|(i, (a, b))| (a == b).then_some(i as u32 + 1))
        .collect()
}

/// How far from a change a line can still have another partner, in a text that is too long to look
/// at as a whole: only a repeated part that is longer would allow that.
const MARGIN: usize = 100;

/// A one-based old line for each new line, only when its correspondence is unambiguous.
/// Full-line equality is necessary but is never by itself the occurrence identity.
pub(super) fn unchanged_lines(before: &str, after: &str) -> Vec<Option<u32>> {
    let old: Vec<_> = before.lines().collect();
    let new: Vec<_> = after.lines().collect();
    partners(&old, &new).unwrap_or_else(|| partners_by_parts(&old, &new, MARGIN))
}

/// The same for texts that are too long: each change is looked at with the lines around it, and what
/// is further away keeps its place between the changes. Many changes near each other make a part that is
/// too long again, and get fewer lines around them.
fn partners_by_parts(old: &[&str], new: &[&str], margin: usize) -> Vec<Option<u32>> {
    let mut mapped = vec![None; new.len()];
    let mut parts: Vec<(Range<usize>, Range<usize>)> = Vec::new();
    for change in similar::capture_diff_slices(similar::Algorithm::Myers, old, new) {
        let (from, to) = (change.old_range(), change.new_range());
        if change.tag() == similar::DiffTag::Equal {
            for (one, other) in from.zip(to) {
                mapped[other] = Some(one as u32 + 1);
            }
            continue;
        }
        let above = margin.min(from.start).min(to.start);
        let below = margin.min(old.len() - from.end).min(new.len() - to.end);
        let from = from.start - above..from.end + below;
        let to = to.start - above..to.end + below;
        match parts.last_mut() {
            Some(last) if last.0.end >= from.start || last.1.end >= to.start => {
                last.0.end = last.0.end.max(from.end);
                last.1.end = last.1.end.max(to.end);
            }
            _ => parts.push((from, to)),
        }
    }
    for (from, to) in parts {
        let (one, other) = (&old[from.clone()], &new[to.clone()]);
        let own = partners(one, other).unwrap_or_else(|| match margin / 4 {
            0 => vec![None; to.len()],
            less => partners_by_parts(one, other, less),
        });
        for (at, line) in to.zip(own) {
            mapped[at] = line.map(|it| it + from.start as u32);
        }
    }
    mapped
}

/// `None` when the two are too long to compare all of their pairs.
fn partners(old: &[&str], new: &[&str]) -> Option<Vec<Option<u32>>> {
    let mut mapped = vec![None; new.len()];
    // Insertions/deletions (including no-op snapshots) admit linear-time proof. Earliest
    // and latest embeddings agree exactly on the forced pairs, even with repeated lines.
    if let Some((first, last)) = embeddings(old, new) {
        for (i, (first, last)) in first.into_iter().zip(last).enumerate() {
            if first == last {
                mapped[first] = Some(i as u32 + 1);
            }
        }
        return Some(mapped);
    }
    if let Some((first, last)) = embeddings(new, old) {
        for (j, (first, last)) in first.into_iter().zip(last).enumerate() {
            if first == last {
                mapped[j] = Some(first as u32 + 1);
            }
        }
        return Some(mapped);
    }

    let width = new.len() + 1;
    // Bound interactive memory/work for mixed edits.
    let cells = (old.len() + 1)
        .checked_mul(width)
        .filter(|n| *n <= 2_000_000)?;
    let mut prefix = vec![0u32; cells];
    let mut suffix = vec![0u32; cells];
    for i in 0..old.len() {
        for j in 0..new.len() {
            prefix[(i + 1) * width + j + 1] = if old[i] == new[j] {
                prefix[i * width + j] + 1
            } else {
                prefix[i * width + j + 1].max(prefix[(i + 1) * width + j])
            };
        }
    }
    for i in (0..old.len()).rev() {
        for j in (0..new.len()).rev() {
            suffix[i * width + j] = if old[i] == new[j] {
                suffix[(i + 1) * width + j + 1] + 1
            } else {
                suffix[(i + 1) * width + j].max(suffix[i * width + j + 1])
            };
        }
    }
    let longest = suffix[0];
    for j in 0..new.len() {
        let mut partner = None;
        let mut ambiguous = false;
        for i in 0..=old.len() {
            // An optimal path can skip this new line entirely.
            if prefix[i * width + j] + suffix[i * width + j + 1] == longest {
                ambiguous = true;
                break;
            }
            if i < old.len()
                && old[i] == new[j]
                && prefix[i * width + j] + 1 + suffix[(i + 1) * width + j + 1] == longest
            {
                if partner.is_some() {
                    ambiguous = true;
                    break;
                }
                partner = Some(i as u32 + 1);
            }
        }
        if !ambiguous {
            mapped[j] = partner;
        }
    }
    Some(mapped)
}

/// Map an entire diagnostic range, refusing changed interiors and unknown coordinates.
pub(super) fn old_range(
    lines: &[Option<u32>],
    line: u32,
    end: Option<(u32, u32)>,
) -> Option<(u32, Option<(u32, u32)>)> {
    let old = *lines.get(line.checked_sub(1)? as usize)?.as_ref()?;
    let mapped_end = if let Some((end_line, col)) = end {
        if end_line < line {
            return None;
        }
        for current in line..=end_line {
            if lines.get(current as usize - 1).copied().flatten() != Some(old + current - line) {
                return None;
            }
        }
        Some((old + end_line - line, col))
    } else {
        None
    };
    Some((old, mapped_end))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A text of functions, each with its own name and with the lines that all of them have.
    fn functions(count: usize) -> Vec<String> {
        let lines = |at: usize| {
            [
                format!("fn f{at}() {{"),
                "    let x = 1;".to_string(),
                format!("    call({});", at % 7),
                "}".to_string(),
                String::new(),
            ]
        };
        (0..count).flat_map(lines).collect()
    }

    /// The errors of a file with more than some 1,400 lines were all new after a change.
    #[test]
    fn a_long_text_keeps_the_lines_that_did_not_change() {
        let old = functions(800);
        let mut new = old.clone();
        new.splice(500..505, []);
        new.insert(1500, "use other::Name;".to_string());
        new[3000] = "fn renamed() {".to_string();
        let (before, after) = (old.join("\n"), new.join("\n"));
        let found = unchanged_lines(&before, &after);
        for (at, line) in after.lines().enumerate() {
            let is_function = line.starts_with("fn f");
            if let Some(from) = found[at] {
                assert_eq!(&old[from as usize - 1], line);
            } else {
                assert!(!is_function, "{at}: {line}");
            }
        }
        // The two new ones, and those that all functions have beside the one that is gone.
        assert!(found.iter().filter(|it| it.is_none()).count() <= 4);
    }

    /// The path of a module in forty examples of a file with 2,000 lines made all of its errors new ones.
    #[test]
    fn many_changes_in_a_long_text_leave_the_lines_between_them() {
        let old = functions(500);
        let mut new = old.clone();
        for at in (0..old.len()).step_by(50).rev() {
            new.splice(
                at + 1..at + 2,
                ["    let x = 2;", "    let y = 3;"].map(String::from),
            );
        }
        let (before, after) = (old.join("\n"), new.join("\n"));
        let found = unchanged_lines(&before, &after);
        for (at, line) in after.lines().enumerate() {
            if let Some(from) = found[at] {
                assert_eq!(&old[from as usize - 1], line);
            } else {
                assert!(!line.starts_with("fn f"), "{at}: {line}");
            }
        }
    }

    #[test]
    fn parts_tell_the_same_as_the_whole() {
        let old = functions(60);
        for seed in 0..40usize {
            let mut new = old.clone();
            for step in 0..3 {
                let at = (seed * 37 + step * 101) % new.len();
                match (seed + step) % 3 {
                    0 => drop(new.remove(at)),
                    1 => new.insert(at, format!("// {seed} {step}")),
                    _ => new[at] = format!("    other({seed});"),
                }
            }
            let slices = |lines: &[String]| -> Vec<String> { lines.to_vec() };
            let (old, new) = (slices(&old), slices(&new));
            let old: Vec<&str> = old.iter().map(String::as_str).collect();
            let new: Vec<&str> = new.iter().map(String::as_str).collect();
            let whole = partners(&old, &new).unwrap();
            assert_eq!(partners_by_parts(&old, &new, 25), whole, "{seed}");
        }
    }
}
