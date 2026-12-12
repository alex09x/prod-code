/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What kind of command a metrics event records: Mitts commands, plain or behind
//! `env NAME=VALUE ...`, count as Rust compilation as Cargo's do, and the engine an event is
//! attributed to when the request named none.

/// The file name of a command word (`/usr/bin/cargo` -> `cargo`).
fn base(word: &str) -> &str {
    std::path::Path::new(word)
        .file_name()
        .and_then(|f| f.to_str())
        .unwrap_or(word)
}

/// The words after `mitts` when `cmd` runs Mitts: `mitts ...`, or `env NAME=VALUE ... mitts ...`.
/// `None` for every other command, `env ... cargo` included.
pub(crate) fn mitts_args(cmd: &str) -> Option<Vec<&str>> {
    mitts_words(cmd.split_whitespace())
}

/// [`mitts_args`] over the words of a command, one argument each: an `env` assignment whose
/// value holds a space (`PATH=/opt/Rust Tools/bin`) stays one word.
fn mitts_words<'a>(words: impl IntoIterator<Item = &'a str>) -> Option<Vec<&'a str>> {
    let mut words = words.into_iter();
    match base(words.next()?) {
        "mitts" => Some(words.collect()),
        "env" => {
            while let Some(word) = words.next() {
                if word
                    .split_once('=')
                    .is_some_and(|(name, _)| !name.is_empty())
                {
                    continue;
                }
                return (base(word) == "mitts").then(|| words.collect());
            }
            None
        }
        _ => None,
    }
}

/// The method of a Mitts command (`mitts-check`, `mitts-test-release`), as Cargo's are named.
pub(crate) fn mitts_method(cmd: &str) -> Option<String> {
    mitts_args(cmd).map(|args| method_of(&args))
}

/// Whether a Mitts command compiles Rust; `None` when `cmd` is not a Mitts command.
pub(crate) fn mitts_compiles(cmd: &str) -> Option<bool> {
    mitts_args(cmd).map(|args| compiles(&args))
}

fn method_of(args: &[&str]) -> String {
    match args.first() {
        Some(sub) if args.contains(&"--release") => format!("mitts-{sub}-release"),
        Some(sub) => format!("mitts-{sub}"),
        None => "mitts".to_string(),
    }
}

fn compiles(args: &[&str]) -> bool {
    args.first().is_none_or(|sub| {
        matches!(
            *sub,
            "build" | "check" | "test" | "clippy" | "bench" | "run"
        )
    })
}

/// The method of an exec event and, for a compilation command, its compiler, from the argv
/// the gateway ran. Mitts is recognised from the argv itself, before it is joined for display.
pub fn exec_kind(metrics: &super::Metrics, argv: &[String]) -> (String, Option<String>) {
    if let Some(args) = mitts_words(argv.iter().map(String::as_str)) {
        let compiler = compiles(&args)
            .then(|| metrics.resolve_compiler("rustc"))
            .flatten();
        return (method_of(&args), compiler);
    }
    let cmd = argv.join(" ");
    if mitts_args(&cmd).is_some() {
        // The argv runs another program (`env "NOTE= mitts check" cargo check`): joining its
        // words must not turn it into a Mitts command. It keeps the plain program's method.
        let program = argv.first().map_or("exec", |w| base(w));
        return (program.to_string(), None);
    }
    let compiler = super::is_compilation_command(&cmd)
        .then(|| metrics.resolve_compiler(&cmd))
        .flatten();
    (super::command_method(&cmd), compiler)
}

/// The engine an exec event is attributed to, from its method, when the request named none.
pub fn engine_of_method(method: &str) -> &'static str {
    match method {
        m if m.starts_with("cargo") || m.starts_with("mitts") || m == "rustc" => "rust",
        m if m.starts_with("go") => "go",
        m if m.starts_with("clang") || m.starts_with("gcc") => "cpp",
        m if m.starts_with("swift") => "swift",
        m if m.starts_with("npm")
            || m.starts_with("pnpm")
            || m.starts_with("yarn")
            || m == "tsc" =>
        {
            "typescript"
        }
        m if m.starts_with("python") => "python",
        _ => "none",
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::metrics::{Metrics, command_method, is_compilation_command};

    #[test]
    fn mitts_commands_count_as_rust_compilation_like_cargo() {
        let dir = tempfile::tempdir().unwrap();
        let metrics = Metrics::new(dir.path().to_path_buf());
        for (cmd, method) in [
            ("cargo check --workspace", "cargo-check"),
            ("cargo test -p a", "cargo-test"),
            ("mitts check --workspace --all-targets", "mitts-check"),
            ("mitts test -p a name", "mitts-test"),
            (
                "env RUSTUP_TOOLCHAIN=1.97.1 mitts check --workspace",
                "mitts-check",
            ),
            ("env RUSTUP_TOOLCHAIN=stable mitts test name", "mitts-test"),
            ("mitts test --release", "mitts-test-release"),
        ] {
            assert!(is_compilation_command(cmd), "{cmd}");
            assert_eq!(command_method(cmd), method, "{cmd}");
            assert_eq!(engine_of_method(&command_method(cmd)), "rust", "{cmd}");
            assert_eq!(
                metrics.resolve_compiler(cmd).as_deref(),
                Some("rustc"),
                "{cmd}"
            );
        }
    }

    #[test]
    fn exec_argv_with_a_spaced_assignment_still_counts_mitts() {
        let dir = tempfile::tempdir().unwrap();
        let metrics = Metrics::new(dir.path().to_path_buf());
        let argv: Vec<String> = [
            "env",
            "PATH=/opt/Rust Tools/bin:/usr/bin",
            "RUSTUP_TOOLCHAIN=stable",
            "mitts",
            "check",
            "--workspace",
        ]
        .map(String::from)
        .to_vec();
        let (method, compiler) = exec_kind(&metrics, &argv);
        assert_eq!(method, "mitts-check");
        assert_eq!(engine_of_method(&method), "rust");
        assert_eq!(compiler.as_deref(), Some("rustc"));
        let cargo: Vec<String> = ["cargo", "test", "-p", "a"].map(String::from).to_vec();
        let (method, compiler) = exec_kind(&metrics, &cargo);
        assert_eq!(method, "cargo-test");
        assert_eq!(compiler.as_deref(), Some("rustc"));
        let fmt: Vec<String> = ["mitts", "fmt"].map(String::from).to_vec();
        assert_eq!(exec_kind(&metrics, &fmt), ("mitts-fmt".to_string(), None));
    }

    #[test]
    fn exec_argv_of_wrapped_cargo_is_not_counted_as_mitts() {
        let dir = tempfile::tempdir().unwrap();
        let metrics = Metrics::new(dir.path().to_path_buf());
        let argv: Vec<String> = ["env", "NOTE= mitts check", "cargo", "check"]
            .map(String::from)
            .to_vec();
        assert_eq!(exec_kind(&metrics, &argv), ("env".to_string(), None));
        let plain: Vec<String> = ["env", "RUSTUP_TOOLCHAIN=stable", "cargo", "check"]
            .map(String::from)
            .to_vec();
        assert_eq!(exec_kind(&metrics, &plain), ("env".to_string(), None));
    }

    #[test]
    fn other_commands_keep_their_classification() {
        let dir = tempfile::tempdir().unwrap();
        let metrics = Metrics::new(dir.path().to_path_buf());
        let wrapped_cargo = "env RUSTUP_TOOLCHAIN=stable cargo check";
        assert_eq!(command_method(wrapped_cargo), "env");
        assert!(!is_compilation_command(wrapped_cargo));
        assert_eq!(metrics.resolve_compiler(wrapped_cargo), None);
        assert!(!is_compilation_command("mitts fmt"));
        assert!(!is_compilation_command("env FOO=1 ls"));
        assert_eq!(mitts_args("env FOO=1"), None);
        assert_eq!(engine_of_method("go-test"), "go");
        assert_eq!(engine_of_method("env"), "none");
    }
}
