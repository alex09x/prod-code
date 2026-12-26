/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The errors of before in Rust text that does not parse.
//!
//! The structure around an error tells whether it is the one of before. Text with a syntax error
//! has none, so each of its errors counted as new. Rust Intelligence renames in such a file too
//! since 0.6.0, and the rename was refused for what a test had wrong before it.

use super::correspondence::{in_line_token_edit, same_lines};
use super::filter::{recount, unchecked};
use super::scope::RustContexts;
use super::types::{DiagnosticsReport, DocDiagnostic};

/// Moves the errors that the file had `before` out of the items of `report`, when neither text
/// parses and the edit stays inside lines, as a rename's does. Each line is still itself then, and
/// one with the same words on it is the same error. Whether that was so.
pub(super) fn set_aside(
    report: &mut DiagnosticsReport,
    text: &str,
    before: &DiagnosticsReport,
    before_text: &str,
) -> bool {
    let parses = |text: &str| RustContexts::new(text).is_some();
    if !report.file.ends_with(".rs")
        || !in_line_token_edit(before_text, text)
        || parses(before_text)
        || parses(text)
    {
        return false;
    }
    let same = same_lines(before_text, text);
    let mut left: Vec<&DocDiagnostic> = before.items.iter().collect();
    for error in std::mem::take(&mut report.items) {
        let line = (error.line as usize).checked_sub(1);
        // On a line with a new name the place moves along.
        let keeps_its_place = line.is_some_and(|at| same.get(at).copied().flatten().is_some());
        let is_it = |old: &&DocDiagnostic| {
            let of = |d: &DocDiagnostic| (d.line, d.severity.clone(), d.code.clone());
            of(old) == of(&error)
                && old.message == error.message
                && old.source == error.source
                && (!keeps_its_place || old.col == error.col)
        };
        let known = left.iter().position(is_it).filter(|_| !unchecked(&error));
        match known {
            Some(at) => {
                left.swap_remove(at);
                report.preexisting.push(error);
            }
            None => report.items.push(error),
        }
    }
    recount(report);
    true
}

#[cfg(test)]
mod tests {
    use super::super::filter::set_aside_preexisting;
    use super::*;

    const BROKEN: &str = "#[test]\nfn t() {\n    let wrong: u8 = \"a\";\n    old() + wrong;\n";

    fn error(line: u32, col: u32, message: &str) -> DocDiagnostic {
        DocDiagnostic {
            severity: "error".to_string(),
            code: None,
            message: message.to_string(),
            line,
            col,
            source: None,
            note: None,
            end: None,
        }
    }

    fn report(items: Vec<DocDiagnostic>) -> DiagnosticsReport {
        let mut report = crate::diagnostics::platform_excluded_report("tests/t.rs", "");
        report.items = items;
        report
    }

    fn new_errors(
        before: &str,
        after: &str,
        old: Vec<DocDiagnostic>,
        new: Vec<DocDiagnostic>,
    ) -> Vec<String> {
        let mut found = report(new);
        set_aside_preexisting(&mut found, after, &report(old), before);
        found.items.into_iter().map(|d| d.message).collect()
    }

    #[test]
    fn a_rename_in_a_file_with_a_syntax_error_has_only_its_own_errors() {
        let after = BROKEN.replace("old", "longer");
        let of = |col: u32| {
            vec![
                error(4, col, "unclosed"),
                error(2, 8, "opened here"),
                error(3, 21, "mismatched"),
            ]
        };
        assert_eq!(
            new_errors(BROKEN, &after, of(19), of(22)),
            Vec::<String>::new()
        );
        // One more of the same words is new, and so is one with other words or on another line.
        let mut new = of(22);
        new.extend([
            error(4, 5, "unclosed"),
            error(4, 5, "no function `longer`"),
            error(2, 9, "opened here"),
        ]);
        let left = new_errors(BROKEN, &after, of(19), new);
        assert_eq!(left, ["unclosed", "no function `longer`", "opened here"]);
        // The change made the syntax error, or it is more than another word on a line.
        let whole = format!("{BROKEN}}}\n");
        assert_eq!(new_errors(&whole, BROKEN, of(19), of(19)).len(), 3);
        let longer = format!("{after}    let x = 1;\n");
        assert_eq!(new_errors(BROKEN, &longer, of(19), of(22)).len(), 3);
    }
}
