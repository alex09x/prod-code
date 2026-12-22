/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::super::types::{Diagnostic, TestFailure};

/// Parses `tsc --pretty false` lines: `src/a.ts(12,5): error TS2322: message`.
pub fn parse_tsc_text(text: &str) -> Vec<Diagnostic> {
    text.lines()
        .filter_map(|line| {
            let (loc, rest) = line.split_once("): ")?;
            let (file, pos) = loc.rsplit_once('(')?;
            let (ln, col) = pos.split_once(',')?;
            let (level, rest) = rest.split_once(' ')?;
            let (code, message) = rest.split_once(": ")?;
            Some(Diagnostic {
                level: level.to_string(),
                code: Some(code.to_string()),
                message: message.to_string(),
                file: Some(file.trim().to_string()),
                line: ln.parse().ok(),
                column: col.parse().ok(),
            })
        })
        .collect()
}

/// Parses `eslint -f json`, the one machine format ESLint still has since version 9. `None` when
/// the output holds no such report.
pub fn parse_eslint_json(text: &str) -> Option<Vec<Diagnostic>> {
    // A package manager may print lines of its own around it.
    let files = text.lines().find_map(|line| {
        serde_json::from_str::<Vec<serde_json::Value>>(line.trim())
            .ok()
            .filter(|files| files.iter().all(|file| file["filePath"].is_string()))
    })?;
    let mut diagnostics = Vec::new();
    for file in &files {
        for message in file["messages"].as_array().into_iter().flatten() {
            let level = if message["severity"] == 1 {
                "warning"
            } else {
                "error"
            };
            diagnostics.push(Diagnostic {
                level: level.to_string(),
                code: message["ruleId"].as_str().map(String::from),
                message: message["message"].as_str().unwrap_or_default().to_string(),
                file: file["filePath"].as_str().map(String::from),
                line: message["line"].as_u64().map(|line| line as _),
                column: message["column"].as_u64().map(|column| column as _),
            });
        }
    }
    Some(diagnostics)
}

pub fn parse_jest_text(text: &str) -> (u64, u64, Vec<TestFailure>) {
    let mut passed = 0;
    let mut failed = 0;
    let mut failures: Vec<TestFailure> = Vec::new();
    let mut current: Option<(String, Vec<String>)> = None;
    for raw in text.lines() {
        let line = raw.trim_end();
        if let Some(rest) = line.trim().strip_prefix("Tests:") {
            for part in rest.split(',') {
                let part = part.trim();
                let mut it = part.split_whitespace();
                let n: u64 = it.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                match it.next() {
                    Some("passed") => passed = n,
                    Some("failed") => failed = n,
                    _ => {}
                }
            }
            continue;
        }
        if let Some(name) = line.trim().strip_prefix("● ") {
            if let Some((n, lines)) = current.take() {
                failures.push(TestFailure {
                    name: n,
                    output: lines.join("\n"),
                });
            }
            if !name.starts_with("Test suite failed") {
                current = Some((name.trim().to_string(), Vec::new()));
            }
            continue;
        }
        if let Some((_, lines)) = current.as_mut()
            && lines.len() < 40
        {
            lines.push(line.to_string());
        }
    }
    if let Some((n, lines)) = current.take() {
        failures.push(TestFailure {
            name: n,
            output: lines.join("\n"),
        });
    }
    failures.retain(|f| !f.name.is_empty());
    (passed, failed, failures)
}

/// Parses vitest output: ` Tests  1 failed | 2 passed (3)` and `FAIL  file > name` / ` × name`.
pub fn parse_vitest_text(text: &str) -> (u64, u64, Vec<TestFailure>) {
    let mut passed = 0;
    let mut failed = 0;
    let mut failures: Vec<TestFailure> = Vec::new();
    let mut current: Option<(String, Vec<String>)> = None;
    for raw in text.lines() {
        let line = raw.trim_end();
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("Tests ") {
            for part in rest.split('|') {
                let mut it = part.split_whitespace();
                let n: u64 = it.next().and_then(|n| n.parse().ok()).unwrap_or(0);
                match it.next() {
                    Some("passed") => passed = n,
                    Some("failed") => failed = n,
                    _ => {}
                }
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("FAIL ") {
            if let Some((n, lines)) = current.take() {
                failures.push(TestFailure {
                    name: n,
                    output: lines.join("\n"),
                });
            }
            current = Some((rest.trim().to_string(), Vec::new()));
            continue;
        }
        if trimmed.starts_with("Test Files") || trimmed.starts_with("Start at") {
            if let Some((n, lines)) = current.take() {
                failures.push(TestFailure {
                    name: n,
                    output: lines.join("\n"),
                });
            }
            continue;
        }
        if let Some((_, lines)) = current.as_mut()
            && lines.len() < 40
            && !trimmed.is_empty()
        {
            lines.push(line.to_string());
        }
    }
    if let Some((n, lines)) = current.take() {
        failures.push(TestFailure {
            name: n,
            output: lines.join("\n"),
        });
    }
    (passed, failed, failures)
}

/// The file a block of `bun test` results belongs to: `src/page.test.ts:`.
fn bun_test_file(line: &str) -> Option<&str> {
    let file = line.strip_suffix(':')?;
    let extension = file.rsplit_once('.')?.1;
    (!file.contains(char::is_whitespace)
        && ["js", "jsx", "ts", "tsx", "mjs", "cjs", "mts", "cts"].contains(&extension))
    .then_some(file)
}

/// Parses `bun test` output: ` 2 pass`, ` 1 fail` and `(fail) name` lines. Bun prints what a
/// test wrote and its error before the test's own line, under the name of the file (#2370), so a
/// failure is that file and those lines. The lines after it count only when there were none.
pub fn parse_bun_test_text(text: &str) -> (u64, u64, Vec<TestFailure>) {
    const KEPT_LINES: usize = 40;
    let mut passed = 0;
    let mut failed = 0;
    let mut failures: Vec<TestFailure> = Vec::new();
    let mut file: Option<&str> = None;
    let mut before: Vec<&str> = Vec::new();
    // The last failure has no output yet.
    let mut awaits_output = false;
    for raw in text.lines() {
        let line = raw.trim_end();
        if let Some(name) = bun_test_file(line) {
            file = Some(name);
            before.clear();
            awaits_output = false;
            continue;
        }
        let trimmed = line.trim();
        let mut it = trimmed.split_whitespace();
        if let (Some(n), Some(word), None) = (it.next(), it.next(), it.next())
            && let Ok(n) = n.parse::<u64>()
        {
            match word {
                "pass" => passed = n,
                "fail" => failed = n,
                _ => {}
            }
            if matches!(word, "pass" | "fail") {
                awaits_output = false;
                continue;
            }
        }
        // A long run names its failures once more at the end.
        if trimmed.ends_with(" tests failed:") {
            file = None;
            before.clear();
            awaits_output = false;
            continue;
        }
        if let Some(name) = trimmed.strip_prefix("(fail) ") {
            let name = name.split(" [").next().unwrap_or(name).to_string();
            if file.is_none() && failures.iter().any(|failure| failure.name == name) {
                continue;
            }
            awaits_output = before.is_empty();
            let output: Vec<&str> = file.into_iter().chain(before.drain(..)).collect();
            failures.push(TestFailure {
                name,
                output: output.join("\n"),
            });
            continue;
        }
        if ["(pass) ", "(skip) ", "(todo) ", "Ran "]
            .iter()
            .any(|start| trimmed.starts_with(start))
        {
            before.clear();
            awaits_output = false;
            continue;
        }
        if trimmed.is_empty() {
            continue;
        }
        if awaits_output && let Some(failure) = failures.last_mut() {
            if failure.output.lines().count() < KEPT_LINES {
                failure.output.push('\n');
                failure.output.push_str(line);
            }
        } else {
            // What a test prints is unbounded, and its error comes last.
            if before.len() == KEPT_LINES {
                before.remove(0);
            }
            before.push(line);
        }
    }
    (passed, failed, failures)
}
