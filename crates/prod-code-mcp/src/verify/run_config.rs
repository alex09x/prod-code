/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a project says about how its checks run, from `prod-code.toml` (#1961):
//!
//! ```toml
//! [rust]
//! toolchain = "1.97.1"   # RUSTUP_TOOLCHAIN for the Rust commands; it must be on the node
//! runner = "cargo"       # "mitts" (default) or "cargo"
//!
//! [commands.python]
//! test = ["python3", "-m", "pytest", "-q", "{filter}"]
//! ```
//!
//! A `[commands.<language>]` entry (`test`, `check`, `lint`, `format` or `bench`) is the argv to run: it
//! replaces the planned command and the planner's scope narrowing is not applied to it.
//! `{filter}` stands for the test filter. Without the file, or without these keys, the planner
//! behaves as it did.

use std::collections::BTreeMap;
use std::path::Path;

use anyhow::{Result, bail};
use prod_code_protocol::rust_runner::RustRunner;
use serde::Deserialize;

use super::types::VerifyKind;

const FILE_NAME: &str = "prod-code.toml";
const KINDS: [&str; 5] = ["test", "check", "lint", "bench", "format"];

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct RunConfig {
    rust: RustRun,
    commands: BTreeMap<String, BTreeMap<String, Vec<String>>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
struct RustRun {
    toolchain: Option<String>,
    runner: Option<String>,
}

fn kind_key(kind: VerifyKind) -> &'static str {
    match kind {
        VerifyKind::Test => "test",
        VerifyKind::Check => "check",
        VerifyKind::Lint => "lint",
        VerifyKind::Bench => "bench",
        VerifyKind::Format => "format",
    }
}

impl RunConfig {
    /// Reads `<root>/prod-code.toml`. A missing file is the default; a malformed one is
    /// reported and ignored, as the Rust analysis options are.
    pub fn load(root: &Path) -> Self {
        let Ok(text) = std::fs::read_to_string(root.join(FILE_NAME)) else {
            return Self::default();
        };
        Self::parse(&text)
    }

    /// The settings a `prod-code.toml` with this text gives.
    pub(crate) fn parse(text: &str) -> Self {
        match toml::from_str::<Self>(text) {
            Ok(config) => {
                for (language, kinds) in &config.commands {
                    for kind in kinds.keys().filter(|kind| !KINDS.contains(&kind.as_str())) {
                        tracing::warn!(
                            language,
                            kind,
                            "prod-code.toml: [commands.{language}] names no such command; \
                             use test, check, lint, format or bench"
                        );
                    }
                }
                config
            }
            Err(error) => {
                tracing::warn!(%error, "prod-code.toml run settings ignored");
                Self::default()
            }
        }
    }

    /// The settings of a nested project at `project`: its own `prod-code.toml` when it has one
    /// (taken as a whole, not merged), otherwise the one at the workspace root `workspace`.
    pub fn load_within(project: &Path, workspace: &Path) -> Self {
        if project.join(FILE_NAME).is_file() {
            Self::load(project)
        } else {
            Self::load(workspace)
        }
    }

    /// Whether the project chooses the Rust runner or toolchain.
    pub(crate) fn sets_rust(&self) -> bool {
        self.rust.runner.is_some() || self.rust.toolchain.is_some()
    }

    /// Whether the project names the command for `kind` in `language`.
    pub fn has_command(&self, language: &str, kind: VerifyKind) -> bool {
        self.commands
            .get(language)
            .is_some_and(|kinds| kinds.contains_key(kind_key(kind)))
    }

    /// The project's own command for `kind` in `language`, with `{filter}` filled in. An
    /// argument that names `{filter}` is dropped when there is no filter; a filter that the
    /// command has no place for is refused, since it would not be applied.
    pub fn command_for(
        &self,
        language: &str,
        kind: VerifyKind,
        filter: Option<&str>,
    ) -> Result<Option<Vec<String>>> {
        let Some(template) = self
            .commands
            .get(language)
            .and_then(|kinds| kinds.get(kind_key(kind)))
        else {
            return Ok(None);
        };
        let place = format!("[commands.{language}] {}", kind_key(kind));
        if template.is_empty() || template[0].trim().is_empty() {
            bail!("prod-code.toml: {place} is empty; give the command as a list of arguments");
        }
        let places_filter = template.iter().any(|arg| arg.contains("{filter}"));
        if filter.is_some() && !places_filter {
            bail!(
                "prod-code.toml: {place} has no {{filter}}, so the filter cannot be applied; \
                 add {{filter}} to it or run without a filter"
            );
        }
        let command = template
            .iter()
            .filter_map(|arg| match (arg.contains("{filter}"), filter) {
                (true, Some(filter)) => Some(arg.replace("{filter}", filter)),
                (true, None) => None,
                (false, _) => Some(arg.clone()),
            })
            .collect();
        Ok(Some(command))
    }

    /// `command`, planned for `language`, after the project's runner and toolchain apply. A
    /// command the project wrote itself (`custom`) is run as written, except that the Rust
    /// toolchain still applies.
    pub fn finish(
        &self,
        language: &str,
        custom: bool,
        mut command: Vec<String>,
    ) -> Result<Vec<String>> {
        if language != "rust" {
            return Ok(command);
        }
        // Formatting compiles nothing, and `mitts fmt` takes one package at a time.
        if !custom && command.get(1).is_none_or(|sub| sub != "fmt") {
            command = RustRunner::from_key(self.rust.runner.as_deref())?.argv(command)?;
        }
        if let Some(toolchain) = self.rust.toolchain.as_deref() {
            if toolchain.trim().is_empty() || toolchain.chars().any(char::is_control) {
                bail!("prod-code.toml: [rust] toolchain must be a rustup toolchain name");
            }
            let mut wrapped = vec!["env".to_string(), format!("RUSTUP_TOOLCHAIN={toolchain}")];
            wrapped.extend(command);
            command = wrapped;
        }
        Ok(command)
    }
}

#[cfg(test)]
#[path = "run_config_tests.rs"]
mod tests;
