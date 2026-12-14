/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Load Rust workspace policy without starting a compiler or running project code.
use serde::Deserialize;
use std::path::Path;

#[derive(Debug, Clone, Default, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ProdCodeConfig {
    pub rust: RustAnalysisOptions,
}

#[derive(Debug, Clone, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct RustAnalysisOptions {
    pub build_scripts: bool,
}

impl Default for RustAnalysisOptions {
    fn default() -> Self {
        Self {
            build_scripts: true,
        }
    }
}

impl ProdCodeConfig {
    /// The configuration file name looked up at the workspace root.
    pub const FILE_NAME: &'static str = "prod-code.toml";

    /// Reads the `prod-code.toml` that governs `root`: its own, or for a nested project without
    /// one, the nearest one above it within the checkout (up to the directory holding `.git`).
    /// No file is the default configuration; a malformed one is reported and ignored.
    ///
    /// Running the workspace's code is decided apart from the other options: `build_scripts`
    /// is off when any `prod-code.toml` from `root` up to the checkout's top turns it off, or
    /// cannot be read. A nested file that sets something else, or nothing, does not weaken a
    /// checkout's prohibition.
    pub fn load(root: &Path) -> Self {
        let files = Self::files_up_to_checkout(root);
        let mut config = match files.first() {
            None => Self::default(),
            Some(path) => match std::fs::read_to_string(path)
                .map_err(|e| e.to_string())
                .and_then(|text| toml::from_str::<Self>(&text).map_err(|e| e.to_string()))
            {
                Ok(config) => config,
                Err(e) => {
                    tracing::warn!(path = %path.display(), error = %e, "prod-code.toml ignored");
                    Self::default()
                }
            },
        };
        if files.iter().any(|path| Self::forbids_build_scripts(path)) {
            config.rust.build_scripts = false;
        }
        config
    }

    /// Every `prod-code.toml` at or above `root`, nearest first, not past the checkout's top
    /// (the first directory holding `.git`).
    fn files_up_to_checkout(root: &Path) -> Vec<std::path::PathBuf> {
        let mut files = Vec::new();
        for dir in root.ancestors() {
            let path = dir.join(Self::FILE_NAME);
            if path.is_file() {
                files.push(path);
            }
            if dir.join(".git").exists() {
                break;
            }
        }
        files
    }

    /// Whether the file at `path` turns build scripts off, or cannot be read and so cannot
    /// be shown to allow them.
    fn forbids_build_scripts(path: &Path) -> bool {
        let parsed = std::fs::read_to_string(path)
            .ok()
            .and_then(|text| text.parse::<toml::Table>().ok());
        match parsed {
            None => {
                tracing::warn!(path = %path.display(), "unreadable prod-code.toml: build scripts stay off");
                true
            }
            // Absent is no prohibition; `false`, or a value that is not a boolean
            // (`"false"`), is: a policy that cannot be read as allowing them does not.
            Some(table) => match table.get("rust").map(|rust| rust.get("build_scripts")) {
                None | Some(None) => false,
                Some(Some(value)) => {
                    if value.as_bool().is_none() {
                        tracing::warn!(path = %path.display(), "[rust] build_scripts is not a boolean: build scripts stay off");
                    }
                    value.as_bool() != Some(true)
                }
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_nested_project_cannot_override_a_parent_restriction() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join(".git")).unwrap();
        let child = root.join("nested");
        std::fs::create_dir(&child).unwrap();
        std::fs::write(
            child.join("prod-code.toml"),
            "[rust]\nbuild_scripts = true\n",
        )
        .unwrap();
        assert!(ProdCodeConfig::load(&child).rust.build_scripts);
        for config in [
            "[rust]\nbuild_scripts = false",
            "[rust]\nbuild_scripts = 'false'",
            "[rust",
        ] {
            std::fs::write(root.join("prod-code.toml"), config).unwrap();
            assert!(!ProdCodeConfig::load(&child).rust.build_scripts);
        }
    }
}
