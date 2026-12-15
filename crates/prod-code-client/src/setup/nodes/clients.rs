/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Print a configuration fragment without reading private configuration values.
use super::*;
use serde_json::json;

fn executable(path: &Path) -> bool {
    path.metadata()
        .is_ok_and(|m| m.is_file() && m.permissions().mode() & 0o111 != 0)
}

fn on_path(name: &str) -> bool {
    std::env::var_os("PATH")
        .is_some_and(|paths| std::env::split_paths(&paths).any(|dir| executable(&dir.join(name))))
}

fn installation(tool: &str, home: &Path) -> String {
    if on_path(tool) {
        return format!("{tool} found on PATH");
    }
    if tool == "code" {
        for root in [home.join("Applications"), PathBuf::from("/Applications")] {
            let app = root.join("Visual Studio Code.app");
            let macos = app.join("Contents/MacOS");
            if executable(&macos.join("Code")) || executable(&macos.join("Electron")) {
                return format!("Found {}. No code launcher on PATH", app.display());
            }
        }
    }
    format!("{tool} not found on PATH")
}

pub(super) fn preview(client: &str, name: &str, language: &str, workers: &[Worker]) -> Result<()> {
    ensure!(
        workers.iter().any(|w| w.name == name),
        "register {name} before configuring a client"
    );
    let home = PathBuf::from(std::env::var_os("HOME").context("HOME is required")?);
    let (tool, path) = match client {
        "codex" => (
            "codex",
            std::env::var_os("CODEX_HOME")
                .map(PathBuf::from)
                .unwrap_or_else(|| home.join(".codex"))
                .join("config.toml"),
        ),
        "claude" => ("claude", home.join(".claude.json")),
        "qwen" => ("qwen", home.join(".qwen/settings.json")),
        "antigravity" if on_path("agy") => ("agy", home.join(".gemini/config/mcp_config.json")),
        "antigravity" => (
            "antigravity",
            home.join(".gemini/antigravity/mcp_config.json"),
        ),
        "vscode" => ("code", std::env::current_dir()?.join(".vscode/mcp.json")),
        "zed" => ("zed", home.join(".config/zed/settings.json")),
        _ => bail!("unknown client"),
    };
    eprintln!(
        "{}. {} {}. Preview only. Preserve other entries.",
        installation(tool, &home),
        path.display(),
        if path.exists() { "exists" } else { "absent" }
    );
    let exe = std::env::current_exe()?;
    let command = exe.to_str().context("expected a UTF-8 executable path")?;
    let mut server = json!({"command":command,"args":["mcp"],"env":{"PROD_CODE_NODE":name}});
    let fragment = match client {
        "codex" => {
            println!(
                "[mcp_servers.prod-code]\ncommand = {}\nargs = [\"mcp\"]\n[mcp_servers.prod-code.env]\nPROD_CODE_NODE = {}",
                json!(command),
                json!(name)
            );
            return Ok(());
        }
        "vscode" => {
            server["type"] = json!("stdio");
            json!({"servers":{"prod-code":server}})
        }
        "zed" => {
            ensure!(
                language.bytes().all(|b| b.is_ascii_alphanumeric()) && !language.is_empty(),
                "expected a language ID"
            );
            json!({"lsp":{(format!("prod-code-{language}")):{"binary":{"path":command,"arguments":["lsp","--language",language],"env":{"PROD_CODE_NODE":name}}}}})
        }
        _ => json!({"mcpServers":{"prod-code":server}}),
    };
    println!("{}", serde_json::to_string_pretty(&fragment)?);
    Ok(())
}
