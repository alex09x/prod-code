/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

#![cfg(unix)]
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::Path;
use std::process::Command;

fn preview(home: &Path, client: &str) -> String {
    let nodes = home.join(".prod-code/nodes");
    fs::create_dir_all(&nodes).unwrap();
    fs::write(
        nodes.join("workers.json"),
        r#"[{"id":20000,"name":"box","ssh":"box","port":9400,"engines":[]}]"#,
    )
    .unwrap();
    let result = Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .current_dir(home)
        .env("HOME", home)
        .env("PATH", home)
        .args(["node", "config", client, "--node", "box"])
        .output()
        .unwrap();
    assert!(result.status.success(), "{result:?}");
    assert!(String::from_utf8_lossy(&result.stdout).contains("PROD_CODE_NODE"));
    String::from_utf8(result.stderr).unwrap()
}

#[test]
fn detects_agy_and_preserves_existing_config() {
    let home = tempfile::tempdir().unwrap();
    let config = home.path().join(".gemini/config/mcp_config.json");
    fs::create_dir_all(config.parent().unwrap()).unwrap();
    fs::write(&config, "untouched").unwrap();
    let exe = home.path().join("agy");
    fs::write(&exe, "#!/bin/sh\nexit 1\n").unwrap();
    fs::set_permissions(&exe, fs::Permissions::from_mode(0o755)).unwrap();
    let info = preview(home.path(), "antigravity");
    assert!(info.contains("agy found on PATH"), "{info}");
    assert!(
        info.contains(".gemini/config/mcp_config.json exists"),
        "{info}"
    );
    assert_eq!(fs::read_to_string(&config).unwrap(), "untouched");
}

#[test]
fn detects_user_vscode_bundle_without_a_shell_launcher() {
    let home = tempfile::tempdir().unwrap();
    let bundle = home.path().join("Applications/Visual Studio Code.app");
    let macos = bundle.join("Contents/MacOS");
    fs::create_dir_all(&macos).unwrap();
    for name in ["Code", "Electron"] {
        let binary = macos.join(name);
        fs::write(&binary, "").unwrap();
        fs::set_permissions(&binary, fs::Permissions::from_mode(0o755)).unwrap();
        let info = preview(home.path(), "vscode");
        assert!(info.contains(bundle.to_str().unwrap()), "{info}");
        fs::remove_file(binary).unwrap();
    }
    assert!(!home.path().join(".vscode/mcp.json").exists());
}

#[test]
fn non_executable_agy_keeps_the_legacy_client_path() {
    let home = tempfile::tempdir().unwrap();
    fs::write(home.path().join("agy"), "").unwrap();
    let legacy = home.path().join("antigravity");
    fs::write(&legacy, "").unwrap();
    fs::set_permissions(legacy, fs::Permissions::from_mode(0o755)).unwrap();
    let info = preview(home.path(), "antigravity");
    assert!(info.contains("antigravity found on PATH"), "{info}");
    assert!(
        info.contains(".gemini/antigravity/mcp_config.json"),
        "{info}"
    );
}
