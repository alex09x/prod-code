/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use std::{fs, path::Path, process::Command};

const TEXT: &str = include_str!("../../../skills/prod-code/SKILL.md");
const DIR: &str = "skills/prod-code-search";

fn run(home: &Path, action: &str, success: bool) -> String {
    let result = Command::new(env!("CARGO_BIN_EXE_prod-code"))
        .args(["skill", action])
        .env("HOME", home)
        .env("PROD_CODE_REMOTE", "invalid-address")
        .current_dir(home)
        .output()
        .unwrap();
    assert_eq!(result.status.success(), success, "{result:?}");
    String::from_utf8(result.stdout).unwrap()
}

#[test]
fn skill_install_detects_six_profiles_and_status_is_read_only() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path();
    assert!(run(root, "install", true).contains("No supported"));
    assert_eq!(fs::read_dir(root).unwrap().count(), 0);
    let profiles = [
        ".codex",
        ".claude",
        ".gemini",
        ".gemini/config",
        ".config/opencode",
        ".pi/agent",
    ];
    for p in profiles {
        fs::create_dir_all(root.join(p)).unwrap();
    }
    assert_eq!(run(root, "status", true).matches(": missing").count(), 6);
    for p in profiles {
        assert!(!root.join(p).join("skills").exists());
    }
    assert_eq!(run(root, "install", true).matches(": installed").count(), 6);
    for p in profiles {
        assert_eq!(
            fs::read_to_string(root.join(p).join(DIR).join("SKILL.md")).unwrap(),
            TEXT
        );
    }
    assert_eq!(run(root, "install", true).matches(": current").count(), 6);
    assert!(TEXT.contains("\"files\":true"));
    assert!(TEXT.len() < 600);
}

#[test]
fn skill_refresh_preserves_custom_text_and_unrelated_packages() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let profile = root.join(".codex");
    let other = profile.join("skills/prod-code/SKILL.md");
    fs::create_dir_all(other.parent().unwrap()).unwrap();
    fs::write(&other, "other package").unwrap();
    let dir = profile.join(DIR);
    fs::create_dir(&dir).unwrap();
    let file = dir.join("SKILL.md");
    fs::write(&file, "user text").unwrap();
    assert!(run(root, "install", true).contains("preserved"));
    assert_eq!(fs::read_to_string(&file).unwrap(), "user text");
    fs::write(dir.join(".prod-code-installed"), "old text").unwrap();
    assert!(run(root, "install", true).contains("preserved"));
    assert_eq!(fs::read_to_string(&file).unwrap(), "user text");
    fs::write(&file, "old text").unwrap();
    assert!(run(root, "install", true).contains("installed"));
    assert_eq!(fs::read_to_string(&file).unwrap(), TEXT);
    assert_eq!(fs::read_to_string(other).unwrap(), "other package");
}

#[cfg(unix)]
#[test]
fn skill_refuses_redirected_writes_but_continues_other_profiles() {
    use std::os::unix::fs::symlink;
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path();
    let outside = tempfile::tempdir().unwrap();
    let linked = root.join(".codex").join(DIR);
    fs::create_dir_all(&linked).unwrap();
    symlink(outside.path().join("target"), linked.join("SKILL.md")).unwrap();
    fs::create_dir(root.join(".claude")).unwrap();
    symlink(outside.path(), root.join(".claude/skills")).unwrap();
    fs::create_dir(root.join(".gemini")).unwrap();
    assert!(run(root, "install", false).contains("Gemini CLI: installed"));
    assert_eq!(fs::read_dir(outside.path()).unwrap().count(), 0);
}
