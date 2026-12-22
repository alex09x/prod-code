/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The part of a JavaScript/TypeScript project one command covers.

/// Narrows `command` to `relative`, a file or a directory (`is_dir`) of the project. A linter
/// takes any path. A test runner takes a test file or a directory: a source file names no tests,
/// so such a run keeps the whole project. `tsc` and a package script have no narrower unit.
pub(super) fn narrow(command: &mut Vec<String>, relative: &str, is_dir: bool) {
    if let Some(all) = command.iter_mut().find(|arg| arg.as_str() == ".") {
        *all = relative.to_string();
        return;
    }
    if !is_dir && !is_test_file(relative) {
        return;
    }
    if is_dir && command.iter().any(|arg| arg == "jest") {
        command.push(format!("{relative}/"));
    } else if let Some(selection) = test_selection(command, relative) {
        command.extend(selection);
    }
}

/// The arguments that make the test runner of `command` run `relative` and nothing else.
pub(crate) fn test_selection(command: &[String], relative: &str) -> Option<Vec<String>> {
    let runs = |name: &str| command.iter().any(|arg| arg == name);
    if command.first().is_some_and(|arg| arg == "bun") && runs("test") {
        // Without `./` the name is a pattern that other paths can contain as well (#2370).
        Some(vec![format!("./{relative}")])
    } else if runs("jest") {
        Some(vec!["--runTestsByPath".to_string(), relative.to_string()])
    } else if runs("vitest") || runs("mocha") {
        Some(vec![relative.to_string()])
    } else {
        None
    }
}

/// `page.test.ts`, `page_spec.js`, or a file under `__tests__`.
pub(crate) fn is_test_file(relative: &str) -> bool {
    let (dir, name) = relative.rsplit_once('/').unwrap_or(("", relative));
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    [".test", ".spec", "_test", "_spec"]
        .iter()
        .any(|suffix| stem.ends_with(suffix))
        || dir.split('/').any(|part| part == "__tests__")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::plan::strs;

    fn narrowed(command: &[&str], relative: &str, is_dir: bool) -> String {
        let mut command = strs(command);
        narrow(&mut command, relative, is_dir);
        command.join(" ")
    }

    #[test]
    fn a_test_file_stays_the_only_one_that_runs() {
        let file = "src/page.test.ts";
        for (command, expected) in [
            (
                &["bun", "test", "-t", "one"][..],
                "bun test -t one ./src/page.test.ts",
            ),
            (
                &["npx", "--no-install", "vitest", "run", "-t", "one"],
                "npx --no-install vitest run -t one src/page.test.ts",
            ),
            (
                &["npx", "--no-install", "jest", "--ci"],
                "npx --no-install jest --ci --runTestsByPath src/page.test.ts",
            ),
            (&["yarn", "mocha"], "yarn mocha src/page.test.ts"),
            (&["npm", "run", "test"], "npm run test"),
            (
                &["bunx", "eslint", ".", "-f", "json"],
                "bunx eslint src/page.test.ts -f json",
            ),
        ] {
            assert_eq!(narrowed(command, file, false), expected);
        }
    }

    #[test]
    fn a_source_file_names_no_tests() {
        assert_eq!(narrowed(&["bun", "test"], "src/page.ts", false), "bun test");
        assert_eq!(narrowed(&["bun", "test"], "src", true), "bun test ./src");
        assert_eq!(narrowed(&["npx", "jest"], "src", true), "npx jest src/");
        assert!(is_test_file("src/__tests__/page.ts"));
        assert!(!is_test_file("src/latest.ts"));
    }
}
