/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a format check prints about the files it would change, one diagnostic for each file.

use super::common::parse_colon_diagnostics;
use super::go::parse_go_text;
use crate::verify::types::Diagnostic;

pub(super) fn parse_format_text(language: &str, stdout: &str, stderr: &str) -> Vec<Diagnostic> {
    let lines = || stdout.lines().chain(stderr.lines());
    let mut found: Vec<Diagnostic> = match language {
        "rust" => lines().filter_map(rustfmt).collect(),
        "go" => {
            let names = stdout.lines().filter(|line| line.ends_with(".go"));
            let mut found: Vec<_> = names.map(|name| unformatted(name, None)).collect();
            found.extend(parse_go_text(stderr));
            found
        }
        "python" => lines().filter_map(python).collect(),
        "typescript" => lines().filter_map(js).collect(),
        _ => {
            let mut found = parse_colon_diagnostics(stderr);
            found.extend(parse_colon_diagnostics(stdout));
            found
        }
    };
    let mut seen = std::collections::HashSet::new();
    found.retain(|diagnostic| seen.insert(diagnostic.file.clone()));
    found
}

fn unformatted(file: &str, line: Option<u64>) -> Diagnostic {
    Diagnostic {
        level: "error".to_string(),
        code: None,
        message: "not formatted".to_string(),
        file: Some(file.trim_start_matches("./").to_string()),
        line,
        column: None,
    }
}

/// `Diff in /path/lib.rs:12:`, or `Diff in /path/lib.rs at line 12:` from older versions.
fn rustfmt(line: &str) -> Option<Diagnostic> {
    let place = line.strip_prefix("Diff in ")?.trim_end_matches(':');
    let (file, at) = place
        .rsplit_once(" at line ")
        .or_else(|| place.rsplit_once(':'))?;
    Some(unformatted(file, at.parse().ok()))
}

/// Ruff and Black name the file; Ruff's preview output points at it as its lint does.
fn python(line: &str) -> Option<Diagnostic> {
    let line = line.trim();
    if let Some(file) = line
        .strip_prefix("Would reformat: ")
        .or_else(|| line.strip_prefix("would reformat "))
    {
        return Some(unformatted(file, None));
    }
    let mut place = line.strip_prefix("--> ")?.rsplitn(3, ':');
    let (_, at, file) = (place.next()?, place.next()?, place.next()?);
    Some(unformatted(file, at.parse().ok()))
}

/// Prettier's `[warn] src/a.ts`, and Biome's `src/a.ts format ━━━`.
fn js(line: &str) -> Option<Diagnostic> {
    if let Some(rest) = line.strip_prefix("[warn] ") {
        return (!rest.contains(' ')).then(|| unformatted(rest, None));
    }
    if let Some((file, message)) = line
        .strip_prefix("[error] ")
        .and_then(|rest| rest.split_once(": "))
    {
        return Some(Diagnostic {
            message: message.to_string(),
            ..unformatted(file, None)
        });
    }
    let (file, _) = line.split_once(" format ━")?;
    Some(unformatted(file, None))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places(language: &str, stdout: &str, stderr: &str) -> Vec<(String, Option<u64>)> {
        parse_format_text(language, stdout, stderr)
            .into_iter()
            .map(|found| (found.file.unwrap(), found.line))
            .collect()
    }

    #[test]
    fn every_formatter_names_the_files_it_would_change() {
        let rust = "Diff in /w/a/src/lib.rs:1:\n-pub fn f( ){ }\n+pub fn f() {}\nDiff in /w/a/src/lib.rs:5:\n";
        assert_eq!(
            places("rust", rust, ""),
            [("/w/a/src/lib.rs".into(), Some(1))]
        );
        assert_eq!(places("go", "cmd/a.go\n", ""), [("cmd/a.go".into(), None)]);
        let ruff = "unformatted: File would be reformatted\n --> py/a.py:1:6\n\n1 file would be reformatted\n";
        assert_eq!(places("python", ruff, ""), [("py/a.py".into(), Some(1))]);
        let old = "Would reformat: a.py\n";
        assert_eq!(places("python", old, ""), [("a.py".into(), None)]);
        let prettier = "[warn] src/a.ts\n[warn] Code style issues found in the above file. Run Prettier with --write to fix.\n";
        assert_eq!(
            places("typescript", "Checking formatting...\n", prettier),
            [("src/a.ts".into(), None)]
        );
        let clang = "a.c:1:6: error: code should be clang-formatted [-Wclang-format-violations]\na.c:2:1: error: code should be clang-formatted [-Wclang-format-violations]\n";
        assert_eq!(places("cpp", "", clang), [("a.c".into(), Some(1))]);
    }
}
