/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Rust through Rust Intelligence (`ridx lsp`), the gateway's Rust server, run as an ordinary
//! language server.

use prod_code_protocol::readiness::ReadySignal;
use std::path::{Path, PathBuf};

use crate::config::types::GenericLspConfig;

/// Makes ridx reindex a saved file at once.
const REINDEX_ON_SAVE: &str = "RIDX_REINDEX_ON_SAVE";

/// Where `ridx` is: on `PATH`, else under `~/.local/bin` or `~/.cargo/bin`, where
/// `cargo install --root ~/.local` and a plain `cargo install` put it. A gateway started by a
/// service manager has neither directory on its `PATH`.
pub fn ridx_binary() -> Option<PathBuf> {
    if let Ok(found) = crate::config::discovery::which_bin("ridx") {
        return Some(found);
    }
    let home = std::env::var_os("HOME")?;
    [".local/bin/ridx", ".cargo/bin/ridx"]
        .iter()
        .map(|rel| Path::new(&home).join(rel))
        .find(|p| p.is_file())
}

impl GenericLspConfig {
    /// A server predating restricted indexing could start a build before it
    /// answers initialize. Check the CLI feature outside the checkout first.
    pub async fn require_restricted_ridx(program: &str) -> anyhow::Result<()> {
        use prod_code_protocol::transport::ScrubSecrets;
        let mut probe = tokio::process::Command::new(program);
        probe
            .args(["index", "--help"])
            .kill_on_drop(true)
            .scrub_cluster_secrets();
        let output =
            tokio::time::timeout(std::time::Duration::from_secs(5), probe.output()).await??;
        anyhow::ensure!(
            output.status.success()
                && String::from_utf8_lossy(&output.stdout)
                    .split_whitespace()
                    .any(|word| word == "--no-build-scripts"),
            "this project forbids build scripts. Install ridx 0.3.12 or newer with restricted indexing"
        );
        Ok(())
    }

    /// Apply policy before the initial index starts and to each validation server.
    pub fn for_rust_workspace(build_scripts: bool) -> Self {
        let mut config = Self::for_rust_ridx();
        if !build_scripts {
            config
                .env
                .insert("RIDX_NO_BUILD_SCRIPTS".into(), "1".into());
            config.initialization_options = Some(serde_json::json!({"buildScripts": false}));
        }
        config
    }

    /// `ridx lsp`. Readiness is its `ridx-index-*` work-done progress: `end` is sent once the
    /// new index is loaded (Rust Intelligence docs/integration.md §2). `ridx-driver` is found
    /// beside `ridx`; the index build runs `cargo` through rustup, so `PATH` gets the binary's
    /// directory and `~/.cargo/bin` ahead of the gateway's own.
    pub fn for_rust_ridx() -> Self {
        let binary = ridx_binary();
        let mut env = std::collections::HashMap::new();
        let mut dirs: Vec<PathBuf> = binary
            .as_deref()
            .and_then(Path::parent)
            .map(Path::to_path_buf)
            .into_iter()
            .collect();
        if let Some(home) = std::env::var_os("HOME") {
            dirs.push(Path::new(&home).join(".cargo/bin"));
        }
        if let Some(path) = std::env::var_os("PATH") {
            dirs.extend(std::env::split_paths(&path));
        }
        if let Ok(joined) = std::env::join_paths(dirs) {
            env.insert("PATH".to_string(), joined.to_string_lossy().into_owned());
        }
        // Since 0.4.1 ridx waits 30 to 120 s without a save before it reindexes a small change.
        // A tool that reads references writes a file and asks at once, and refuses to work from
        // an index that lacks the change. The operator's own setting stays.
        if std::env::var_os(REINDEX_ON_SAVE).is_none() {
            env.insert(REINDEX_ON_SAVE.to_string(), "1".to_string());
        }
        Self {
            command: binary
                .map(|b| b.to_string_lossy().into_owned())
                .unwrap_or_else(|| "ridx".to_string()),
            args: vec!["lsp".to_string()],
            env,
            ready: ReadySignal::Progress,
            ..Self::default()
        }
    }

    /// Whether this configuration starts Rust Intelligence (`ridx`, by name or path). The
    /// identity is carried in the configuration, so every clone of it (the validation server)
    /// is treated as ridx whatever the server declares in its handshake.
    pub fn is_ridx(&self) -> bool {
        std::path::Path::new(&self.command)
            .file_name()
            .is_some_and(|name| name == "ridx")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn restricted_rust_uses_ridx_with_build_scripts_disabled() {
        let config = GenericLspConfig::for_rust_workspace(false);
        assert!(config.is_ridx());
        assert_eq!(config.env["RIDX_NO_BUILD_SCRIPTS"], "1");
        assert_eq!(
            config.initialization_options.unwrap()["buildScripts"],
            false
        );
        let ordinary = GenericLspConfig::for_rust_workspace(true);
        assert!(!ordinary.env.contains_key("RIDX_NO_BUILD_SCRIPTS"));
    }

    #[test]
    fn ridx_runs_its_lsp_subcommand_and_waits_for_its_index() {
        let config = GenericLspConfig::for_rust_ridx();
        assert!(config.is_ridx(), "{}", config.command);
        assert_eq!(config.args, ["lsp"]);
        let path = config.env.get("PATH").expect("a PATH for the index build");
        assert!(path.contains(".cargo/bin"), "{path}");
        assert!(matches!(config.ready, ReadySignal::Progress));
        assert_eq!(
            config.env.get(REINDEX_ON_SAVE).map(String::as_str),
            std::env::var_os(REINDEX_ON_SAVE).is_none().then_some("1")
        );
        assert!(config.is_ridx());
        let mut by_path = config.clone();
        by_path.command = "/opt/ridx-0.3.8/bin/ridx".to_string();
        assert!(by_path.is_ridx());
        for other in ["rust-analyzer", "ridx-driver", "/usr/bin/clangd"] {
            by_path.command = other.to_string();
            assert!(!by_path.is_ridx(), "{other}");
        }
    }
}
