/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A list of names in an import, separated by commas.

use std::ops::Range;

use super::edits::{line_end, line_start, newline, next_line};

/// What to cut out of `text` for the `gone` ones of `entries`, which are in their order: a whole line
/// when an entry has one, else the entry with the comma and the blanks to its neighbour. A comment
/// between two of them stays.
pub(crate) fn cuts(text: &str, entries: &[Range<usize>], gone: &[usize]) -> Vec<Range<usize>> {
    let is_near = |one: usize, other: usize| {
        let between = &text[entries[one].end..entries[other].start];
        !["#", "//", "/*"].iter().any(|it| between.contains(it))
    };
    let mut cuts: Vec<Range<usize>> = Vec::new();
    // Those that no comment stands between go together when all of them are gone.
    let mut first = 0;
    while first < entries.len() {
        let mut last = first;
        while last + 1 < entries.len() && is_near(last, last + 1) {
            last += 1;
        }
        let own: Vec<usize> = (first..=last).filter(|it| gone.contains(it)).collect();
        if own.len() == last + 1 - first && entries.len() > own.len() {
            let whole = entries[first].start..entries[last].end;
            cuts.push(own_line(text, &whole).unwrap_or_else(|| alone(text, &whole)));
        } else {
            for index in &own {
                let entry = &entries[*index];
                let has_next = (*index..=last).any(|it| !gone.contains(&it));
                let cut = own_line(text, entry).unwrap_or_else(|| match index {
                    _ if has_next => entry.start..entries[index + 1].start,
                    index if *index > first => entries[index - 1].end..entry.end,
                    _ => entry.clone(),
                });
                // Two that are gone can share a comma.
                match cuts.last_mut().filter(|last| last.end > cut.start) {
                    Some(last) => last.end = last.end.max(cut.end),
                    None => cuts.push(cut),
                }
            }
        }
        first = last + 1;
    }
    cuts
}

/// `entries` with their comma, and with their lines when nothing else is on these.
fn alone(text: &str, entries: &Range<usize>) -> Range<usize> {
    let behind = &text[entries.end..];
    let comma = behind.trim_start_matches(' ').starts_with(',');
    let end = match comma {
        true => entries.end + behind.find(',').unwrap_or(0) + 1,
        false => entries.end,
    };
    let start = line_start(text, entries.start);
    let is_first = text[start..entries.start].trim().is_empty() && start > 0;
    let rest = &text[end..line_end(text, end)];
    match rest.trim() {
        "" if is_first && text[end..].contains('\n') => start..next_line(text, end),
        _ if is_first => start..end,
        _ => entries.start..end,
    }
}

/// What to put where for an `entry` behind the others in a list that ends at `end`. It gets a line
/// of its own when the last one has that, and a comment stays with the one that it stands behind.
pub(super) fn beside(
    text: &str,
    entries: &[Range<usize>],
    end: usize,
    entry: &str,
) -> Vec<(usize, String)> {
    let Some(last) = entries.last() else {
        return Vec::new();
    };
    let start = line_start(text, last.start);
    let indent = &text[start..last.start];
    if !indent.trim().is_empty() {
        return vec![(last.end, format!(", {entry}"))];
    }
    let newline = newline(text);
    let comma = comma_in(&text[last.end..end]).map(|it| last.end + it);
    // It can stand on a line below the comment of the last one.
    let line = line_end(text, comma.unwrap_or(last.end));
    match comma {
        None if end <= line => vec![(last.end, format!(",{newline}{indent}{entry}"))],
        None => vec![
            (last.end, ",".to_string()),
            (line, format!("{newline}{indent}{entry}")),
        ],
        Some(comma) if end <= line => vec![(comma + 1, format!("{newline}{indent}{entry},"))],
        Some(_) => vec![(line, format!("{newline}{indent}{entry},"))],
    }
}

/// Where the comma is that is the first sign of `text` outside of comments.
fn comma_in(text: &str) -> Option<usize> {
    let mut rest = text.trim_start();
    loop {
        let end = match rest {
            _ if rest.starts_with("//") || rest.starts_with('#') => rest.find('\n'),
            _ if rest.starts_with("/*") => rest.find("*/").map(|it| it + 2),
            _ => return rest.starts_with(',').then(|| text.len() - rest.len()),
        };
        rest = rest[end?..].trim_start();
    }
}

/// What stands behind `entry` on a line that it has for itself, with the blanks: `  # why`.
pub(crate) fn remark<'t>(text: &'t str, entry: &Range<usize>) -> &'t str {
    let behind = own_line(text, entry).map_or("", |it| &text[entry.end..it.end]);
    let comma = behind.trim_start().strip_prefix(',');
    let remark = comma.unwrap_or(behind).trim_end();
    match remark.trim_start().starts_with("/*") {
        // `take /* why */,`
        true => remark.strip_suffix(',').unwrap_or(remark),
        false => remark,
    }
}

/// What `beside` puts at `at`, with the `remark` of the entry when that gets a line for itself.
pub(super) fn with_remark(text: &str, at: usize, added: String, remark: &str) -> String {
    let is_alone = added.contains('\n') && text[at..].starts_with(['\r', '\n']);
    if is_alone { added + remark } else { added }
}

/// The lines that `entry` has for itself, with a comment behind it.
fn own_line(text: &str, entry: &Range<usize>) -> Option<Range<usize>> {
    let start = text[..entry.start].rfind('\n')? + 1;
    let end = entry.end + text[entry.end..].find('\n')? + 1;
    let behind = text[entry.end..end]
        .trim_start()
        .trim_start_matches(',')
        .trim();
    let is_comment = ["//", "/*", "#"]
        .iter()
        .any(|sign| behind.starts_with(sign));
    // Without parentheses the line break needs its sign, and the comma in front of it a name.
    let goes_on = text[..start].trim_end().ends_with('\\') || behind.ends_with('\\');
    let is_alone = text[start..entry.start].trim().is_empty() && !goes_on;
    (is_alone && (behind.is_empty() || is_comment)).then_some(start..end)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `text` without the `gone` ones of `entries`.
    fn without_entries(text: &str, entries: &[Range<usize>], gone: &[usize]) -> String {
        let mut out = text.to_string();
        for cut in cuts(text, entries, gone).into_iter().rev() {
            out.replace_range(cut, "");
        }
        out
    }

    fn without(text: &str, gone: &[&str]) -> String {
        let entries = ["one", "two as b", "three"].map(|entry| {
            let at = text.find(entry).unwrap();
            at..at + entry.len()
        });
        let gone = |range: &Range<usize>| gone.contains(&&text[range.clone()]);
        let gone = (0..entries.len()).filter(|index| gone(&entries[*index]));
        without_entries(text, &entries, &gone.collect::<Vec<_>>())
    }

    #[test]
    fn an_entry_goes_with_the_comma_to_its_neighbour() {
        let line = "{ one, two as b, three }";
        assert_eq!(without(line, &["one"]), "{ two as b, three }");
        assert_eq!(without(line, &["two as b"]), "{ one, three }");
        assert_eq!(without(line, &["two as b", "three"]), "{ one }");
        assert_eq!(without(line, &["one", "three"]), "{ two as b }");
        assert_eq!(without(line, &["one", "two as b"]), "{ three }");
        // A line that goes on by its sign has no comma at the end.
        let goes_on = "import one, \\\n    two as b, \\\n    three\n";
        assert_eq!(
            without(goes_on, &["three"]),
            "import one, \\\n    two as b\n"
        );
        assert_eq!(
            without(goes_on, &["two as b"]),
            "import one, \\\n    three\n"
        );
    }

    /// The heading `# texts` was gone, or a comment stood behind another name.
    #[test]
    fn a_comment_between_two_entries_stays() {
        let lines = "[\n    one, two as b,\n    # texts\n    three, four\n]";
        assert_eq!(
            without(lines, &["two as b"]),
            "[\n    one,\n    # texts\n    three, four\n]"
        );
        assert_eq!(
            without(lines, &["one", "two as b"]),
            "[\n    # texts\n    three, four\n]"
        );
        let line = "(one,  # first\n    two as b, three)  # last";
        assert_eq!(
            without(line, &["two as b"]),
            "(one,  # first\n    three)  # last"
        );
        assert_eq!(
            without(line, &["two as b", "three"]),
            "(one,  # first\n)  # last"
        );
        assert_eq!(
            without(line, &["one"]),
            "(  # first\n    two as b, three)  # last"
        );
        let close = "(one,\n    two as b,\n    three)";
        assert_eq!(without(close, &["three"]), "(one,\n    two as b)");
    }

    #[test]
    fn an_entry_goes_behind_the_others() {
        let with = |text: &str| {
            let at = text.find("two").unwrap();
            let end = text.rfind(')').unwrap_or(text.len());
            let mut out = text.to_string();
            let two = at..at + 3;
            for (at, added) in beside(text, &[two], end, "new").into_iter().rev() {
                out.insert_str(at, &added);
            }
            out
        };
        for (before, after) in [
            ("(one, two)", "(one, two, new)"),
            ("(two,)", "(two, new,)"),
            ("(\n    two,\n)", "(\n    two,\n    new,\n)"),
            ("(\n    two\n)", "(\n    two,\n    new\n)"),
            ("(\n    two,  # why\n)", "(\n    two,  # why\n    new,\n)"),
            ("(\r\n    two)", "(\r\n    two,\r\n    new)"),
            // The new one stood between the comment and the comma.
            (
                "(\n    two  # why\n    ,\n)",
                "(\n    two  # why\n    ,\n    new,\n)",
            ),
            ("(\n    two, )", "(\n    two,\n    new, )"),
            (
                "(\n    two /* the second */,\n)",
                "(\n    two /* the second */,\n    new,\n)",
            ),
        ] {
            assert_eq!(with(before), after);
        }
    }

    #[test]
    fn an_entry_with_a_line_of_its_own_takes_its_comment_along() {
        let lines = "(\n    one,  # first\n    # the second\n    two as b,\n    three\n)";
        assert_eq!(
            without(lines, &["one"]),
            "(\n    # the second\n    two as b,\n    three\n)"
        );
        assert_eq!(
            without(lines, &["three"]),
            "(\n    one,  # first\n    # the second\n    two as b,\n)"
        );
        assert_eq!(
            without(lines, &["one", "two as b"]),
            "(\n    # the second\n    three\n)"
        );
    }
}
