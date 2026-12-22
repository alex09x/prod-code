/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Commands that say whether sources are formatted. None of them writes a file. `.` stands for
//! the whole project where a tool takes paths.

use anyhow::{Result, bail};

use super::basic::strs;
use crate::verify::types::{ProjectTools, PythonRuntime};

/// `gofmt -l` exits 0 for unformatted files, so the names it prints decide.
const GOFMT_SCRIPT: &str = "files=$(gofmt -l \"$@\") || exit 2; [ -z \"$files\" ] || { printf '%s\\n' \"$files\"; exit 1; }";

/// The sources come as arguments; without any, the script looks for them.
const CLANG_FORMAT_SCRIPT: &str = "if [ $# -gt 0 ]; then exec clang-format --dry-run -Werror \"$@\"; fi; find . -path ./build -prune -o \\( -name '*.c' -o -name '*.cc' -o -name '*.cpp' -o -name '*.cxx' -o -name '*.h' -o -name '*.hh' -o -name '*.hpp' \\) -print0 | xargs -0 -r clang-format --dry-run -Werror";

pub(super) fn plan(tools: &ProjectTools, language: &str) -> Result<Vec<String>> {
    let js = |args: &[&str]| {
        let mut command = strs(&tools.package_manager.exec());
        command.extend(strs(args));
        command
    };
    Ok(match (language, &tools.style) {
        ("rust", _) => strs(&["cargo", "fmt", "--all", "--", "--check"]),
        ("go", _) => strs(&["sh", "-c", GOFMT_SCRIPT, "sh", "."]),
        ("python", style) => {
            let mut command = match style.python {
                Some("black") => strs(&["black", "--check", "."]),
                Some(_) => strs(&["ruff", "format", "--check", "."]),
                None => bail!("the project names no Python formatter (ruff or black)"),
            };
            if tools.python == PythonRuntime::Uv {
                command.splice(0..0, strs(&["uv", "run"]));
            }
            command
        }
        ("typescript", style) => match style.js {
            Some("prettier") => js(&["prettier", "--check", "."]),
            Some(_) => js(&["biome", "format", "."]),
            None => bail!("the project names no JavaScript formatter (prettier or biome)"),
        },
        ("cpp", style) if style.clang_format => strs(&["sh", "-c", CLANG_FORMAT_SCRIPT, "sh"]),
        ("cpp", _) => bail!("the project has no .clang-format"),
        ("swift", style) => match style.swift {
            Some("swiftformat") => strs(&["swiftformat", "--lint", "."]),
            Some(_) => strs(&["swift", "format", "lint", "--strict", "--recursive", "."]),
            None => bail!("the project has no .swiftformat or .swift-format"),
        },
        _ => bail!("no format command for language {language}"),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::verify::{VerifyKind, plan_command_with};

    #[test]
    fn a_format_check_uses_the_projects_formatter_and_writes_nothing() {
        let mut tools = ProjectTools::default();
        let format = |tools: &ProjectTools, language: &str| {
            plan_command_with(tools, language, VerifyKind::Format, None)
                .map(|command| command.join(" "))
                .map_err(|error| error.to_string())
        };
        assert_eq!(
            format(&tools, "rust").unwrap(),
            "cargo fmt --all -- --check"
        );
        assert!(format(&tools, "go").unwrap().contains("gofmt -l"));
        for language in ["python", "typescript", "cpp", "swift", "ruby"] {
            assert!(format(&tools, language).is_err(), "{language}");
        }
        tools.style.python = Some("ruff");
        tools.style.js = Some("prettier");
        tools.style.clang_format = true;
        tools.style.swift = Some("swift-format");
        assert_eq!(format(&tools, "python").unwrap(), "ruff format --check .");
        assert_eq!(
            format(&tools, "typescript").unwrap(),
            "npx --no-install prettier --check ."
        );
        assert!(format(&tools, "cpp").unwrap().contains("--dry-run -Werror"));
        assert_eq!(
            format(&tools, "swift").unwrap(),
            "swift format lint --strict --recursive ."
        );
    }
}
