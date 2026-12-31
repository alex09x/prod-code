/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! #2456: crates that compile one file are opened by one server.

use super::{GenericLspEngine, config, started_as_ridx, workspace};
use std::path::Path;

fn add_crate(root: &Path, name: &str, source: &str) {
    let folder = root.join(name);
    std::fs::create_dir_all(folder.join("src")).unwrap();
    let manifest = format!("[package]\nname = \"{name}\"\n");
    std::fs::write(folder.join("Cargo.toml"), manifest).unwrap();
    std::fs::write(folder.join("src/lib.rs"), source).unwrap();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_server_opens_the_crates_that_share_a_file() {
    const USES: &str = "#[path = \"../../shared/x.rs\"]\npub mod x;\n";
    let (dir, script) = workspace();
    let root = dir.path();
    std::fs::create_dir(root.join("shared")).unwrap();
    std::fs::write(root.join("shared/x.rs"), "pub fn take() {}\n").unwrap();
    add_crate(root, "a", USES);
    add_crate(root, "b", USES);
    add_crate(root, "c", "");
    let told = root.join("initialize.json");
    let folders = async |is_ridx: bool| {
        let mut config = config(&script);
        if is_ridx {
            config.command = started_as_ridx(root);
        }
        let file = told.display().to_string();
        config.env.insert("FAKE_INITIALIZE_FILE".into(), file);
        let engine = GenericLspEngine::spawn(root, config).await.unwrap();
        let told = std::fs::read_to_string(&told).unwrap();
        let told: serde_json::Value = serde_json::from_str(&told).unwrap();
        let folders = told["workspaceFolders"].as_array().unwrap().iter();
        let uris = folders.map(|it| it["uri"].as_str().unwrap());
        let top = told["rootUri"].as_str().unwrap();
        let below = uris.map(|it| it.strip_prefix(top).unwrap().trim_matches('/').to_string());
        (engine, below.collect::<Vec<_>>())
    };
    let (engine, opened) = folders(true).await;
    assert_eq!(opened, ["a", "b"]);
    assert!(!engine.has_other_projects());
    add_crate(root, "c", USES);
    assert!(engine.has_other_projects(), "it has not opened the third");
    assert_eq!(folders(true).await.1, ["a", "b", "c"]);
    assert_eq!(folders(false).await.1, [""], "no Rust server");
    std::fs::write(root.join("Cargo.toml"), "[workspace]\n").unwrap();
    assert_eq!(folders(true).await.1, [""], "one workspace has all");
}
