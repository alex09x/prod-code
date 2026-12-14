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
        "antigravity" => (
            "antigravity",
            home.join(".gemini/antigravity/mcp_config.json"),
        ),
        "vscode" => ("code", std::env::current_dir()?.join(".vscode/mcp.json")),
        "zed" => ("zed", home.join(".config/zed/settings.json")),
        _ => bail!("unknown client"),
    };
    let found = std::env::split_paths(&std::env::var_os("PATH").unwrap_or_default())
        .any(|p| p.join(tool).is_file());
    eprintln!(
        "{} {} on PATH. {} {}. Preview only. Preserve other entries.",
        tool,
        if found { "found" } else { "not found" },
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
