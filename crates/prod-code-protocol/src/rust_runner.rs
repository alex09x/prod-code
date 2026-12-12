/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The one rule that decides which program runs the Rust checks prod-code plans.
//!
//! `[rust] runner` in the nearest `prod-code.toml` (the project's own file, else the workspace
//! root's) picks it: no file or no key means Mitts, `"cargo"` means Cargo, `"mitts"` stays
//! valid, anything else is an error that names the key. A planned Cargo argv is turned into the
//! runner's argv; a command Mitts cannot express is refused, never run through Cargo.

use std::path::Path;

use anyhow::{Result, bail};

const FILE_NAME: &str = "prod-code.toml";

/// Which program runs planned Rust commands.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum RustRunner {
    #[default]
    Mitts,
    Cargo,
}

impl RustRunner {
    /// The runner a `[rust] runner` value names; `None` is the default, Mitts.
    pub fn from_key(value: Option<&str>) -> Result<Self> {
        match value {
            None | Some("mitts") => Ok(Self::Mitts),
            Some("cargo") => Ok(Self::Cargo),
            Some(other) => bail!(
                "prod-code.toml: [rust] runner = \"{other}\" is not a runner; \
                 use \"mitts\" (default) or \"cargo\""
            ),
        }
    }

    /// The runner a `prod-code.toml` text names. A text that is not TOML names no runner.
    pub fn from_toml(text: &str) -> Result<Self> {
        let Ok(table) = text.parse::<toml::Table>() else {
            return Ok(Self::default());
        };
        let value = table
            .get("rust")
            .and_then(toml::Value::as_table)
            .and_then(|rust| rust.get("runner"));
        match value {
            None => Ok(Self::default()),
            Some(toml::Value::String(name)) => Self::from_key(Some(name)),
            Some(other) => bail!(
                "prod-code.toml: [rust] runner = {other} is not a runner; \
                 use \"mitts\" (default) or \"cargo\""
            ),
        }
    }

    /// The runner of the nearest `prod-code.toml` for `project`: its own file when it has one,
    /// otherwise the one at the workspace root `workspace`. No file means Mitts.
    pub fn load_within(project: &Path, workspace: &Path) -> Result<Self> {
        let dir = if project.join(FILE_NAME).is_file() {
            project
        } else {
            workspace
        };
        match std::fs::read_to_string(dir.join(FILE_NAME)) {
            Ok(text) => Self::from_toml(&text),
            Err(_) => Ok(Self::default()),
        }
    }

    /// The argv this runner runs for a planned Cargo argv. Under Cargo it is unchanged; a
    /// command that does not start with `cargo` is not a Cargo command and stays as it is.
    pub fn argv(self, planned: Vec<String>) -> Result<Vec<String>> {
        match self {
            Self::Cargo => Ok(planned),
            Self::Mitts => to_mitts(planned),
        }
    }
}

fn refuse(what: &str) -> anyhow::Error {
    anyhow::anyhow!(
        "prod-code.toml: Mitts, the default Rust runner, cannot run {what}; \
         set [rust] runner = \"cargo\" or write the command in [commands.rust]"
    )
}

fn to_mitts(mut command: Vec<String>) -> Result<Vec<String>> {
    if command.first().map(String::as_str) != Some("cargo") {
        return Ok(command);
    }
    let sub = command.get(1).cloned().unwrap_or_default();
    match sub.as_str() {
        "check" | "clippy" => {}
        "test" | "bench" => {
            if let Some(at) = command.iter().position(|arg| arg == "--") {
                let tail: Vec<String> = command.drain(at..).skip(1).collect();
                match tail.as_slice() {
                    [] => {}
                    [name] if !name.starts_with('-') => command.push(name.clone()),
                    _ => return Err(refuse(&format!("`cargo {sub} -- {}`", tail.join(" ")))),
                }
            }
        }
        "llvm-cov" => {
            if command.iter().any(|arg| arg == "--no-report") {
                return Err(refuse("`cargo llvm-cov --no-report`"));
            }
        }
        other => return Err(refuse(&format!("`cargo {other}`"))),
    }
    command[0] = "mitts".to_string();
    Ok(command)
}

#[cfg(test)]
#[path = "rust_runner_tests.rs"]
mod tests;
