/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Why the compiler has nothing to say of a file whose package did not get into the index.
//!
//! ridx compiles a text with the crates that its index was made from. When a crate does not
//! compile, those that need it are not there, and of their files it says that no crate includes
//! them. That sent one looking for a missing `mod`. Since 0.6.0 the status names such crates.

use prod_code_protocol::readiness::NotIndexed;
use serde_json::Value;
use std::path::Path;
use std::time::Duration;
use url::Url;

use crate::engine::GenericLspEngine;

use super::{compiling_buffers, coverage, index_building};

/// The name in the manifest nearest to `file`, at `root` at the furthest, and the folder of it.
fn package_of<'a>(file: &'a Path, root: &Path) -> Option<(String, &'a Path)> {
    let folders = file
        .ancestors()
        .skip(1)
        .take_while(|dir| dir.starts_with(root));
    let mut manifests = folders.filter_map(|dir| {
        let manifest = std::fs::read_to_string(dir.join("Cargo.toml"));
        Some((manifest.ok()?, dir))
    });
    let (manifest, folder) = manifests.next()?;
    let mut lines = manifest.lines().map(str::trim);
    lines.find(|line| *line == "[package]")?;
    let own = lines.take_while(|line| !line.starts_with('['));
    let mut names =
        own.filter_map(|line| line.strip_prefix("name")?.trim_start().strip_prefix('='));
    let name = names.next()?.trim_start();
    let quote = name.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    Some((name[1..].split(quote).next()?.to_string(), folder))
}

/// How often the state is looked at while a file waits for the compiler.
const LOOK: Duration = Duration::from_secs(1);

impl GenericLspEngine {
    /// Ends when the compiler is done and has nothing to say of `uri`, as a crate that the target of
    /// this file needs does not compile. ridx waits for it as long as it may, and 0.6.0 does so for
    /// all texts while one of such a target is open.
    pub(super) async fn why_nothing_comes(&self, uri: &str) -> String {
        let mut known = None;
        loop {
            tokio::time::sleep(LOOK).await;
            let status = self.ridx_status(LOOK).await.unwrap_or_default();
            let is_busy = index_building(&status).is_some() || compiling_buffers(&status);
            let why = match is_busy {
                true => None,
                false => self.unreached(&status, uri).await,
            };
            // Between two crates the compiler can seem to rest.
            if why.is_some() && why == known {
                return why.unwrap_or_default();
            }
            known = why;
        }
    }

    /// The same in the words of the server, which has refused the pull with `error`. ridx names the
    /// targets there since 0.6.1.
    pub(super) fn why_not_indexed(error: &Value) -> Option<String> {
        if error["data"]["detail"] != "notIndexed" {
            return None;
        }
        let missing = coverage::describe(&error["data"]["targets"]);
        let targets = missing.map_or("a target that it needs".to_string(), |it| it.targets);
        Some(format!(
            "the index has no data for {targets}, and the compiler does not get to this file"
        ))
    }

    /// Why the compiler does not get to `uri`, or to another text that is open.
    async fn unreached(&self, status: &Value, uri: &str) -> Option<String> {
        if let Some(own) = self.missing_target(status, uri) {
            return Some(format!(
                "the index has no data for {}, and the compiler does not get to this file",
                own.targets
            ));
        }
        let open: Vec<String> = self.sent.read().await.keys().cloned().collect();
        let mut found: Vec<(String, String)> = open
            .iter()
            .filter_map(|uri| Some((self.below(uri)?, self.missing_target(status, uri)?.targets)))
            .collect();
        found.sort();
        let targets = &found.first()?.1;
        let files: Vec<&str> = found.iter().map(|(file, _)| file.as_str()).collect();
        Some(format!(
            "the index has no data for {targets}, and the compiler does not get to {}; no text has \
             an answer while that is open",
            files.join(", ")
        ))
    }

    /// The path of an open text below the checkout.
    fn below(&self, uri: &str) -> Option<String> {
        let file = Url::parse(uri).ok()?.to_file_path().ok()?;
        let below = file.strip_prefix(&self.workspace_root).ok()?;
        Some(below.to_string_lossy().replace('\\', "/"))
    }

    /// The targets of the package that keep the file at `uri` out of an index of `status`.
    fn missing_target(&self, status: &Value, uri: &str) -> Option<NotIndexed> {
        let file = Url::parse(uri).ok()?.to_file_path().ok()?;
        let (package, folder) = package_of(&file, &self.workspace_root)?;
        let below = file.strip_prefix(folder).ok()?;
        coverage::missing_of(status, &package, below)
    }

    /// What stands behind the words of ridx that no crate includes `uri`, when the index lacks a
    /// target of its package.
    pub(super) async fn why_in_no_crate(&self, uri: &str) -> Option<String> {
        let status = self.ridx_status(LOOK).await.ok()?;
        let missing = self.missing_target(&status, uri)?;
        // The file can be a new one as well that no `mod` names.
        let then = match missing.mendable {
            true => {
                "it is in no crate until that is fixed, and `code_check` (`prod-code check`) shows \
                 the errors"
            }
            false => "it is in no crate here",
        };
        Some(format!(
            "The index has no data for {}. If the file belongs there, {then}",
            missing.targets
        ))
    }

    /// Adds that to the hint about such a file in `items`.
    pub(super) async fn explain_unlinked(&self, uri: &str, items: &mut [Value]) {
        let hint = items
            .iter_mut()
            .find(|item| item["code"] == "unlinked-file");
        let Some(hint) = hint else { return };
        if let Some(why) = self.why_in_no_crate(uri).await {
            let said = hint["message"].as_str().unwrap_or_default();
            hint["message"] = format!("{said} {why}").into();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_file_belongs_to_the_package_of_the_nearest_manifest() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("app/src/deep")).unwrap();
        let file = root.join("app/src/deep/a.rs");
        let package_of = |file: &Path, root: &Path| {
            let (name, folder) = super::package_of(file, root)?;
            Some((
                name,
                folder
                    .strip_prefix(dir.path())
                    .unwrap()
                    .to_str()?
                    .to_string(),
            ))
        };
        let package = |name: &str, folder: &str| Some((name.to_string(), folder.to_string()));
        assert_eq!(package_of(&file, root), None);
        let manifest = |at: &str, text: &str| std::fs::write(root.join(at), text).unwrap();
        manifest("Cargo.toml", "[package]\nname = \"outer\"\n");
        assert_eq!(package_of(&file, root), package("outer", ""));
        assert_eq!(package_of(&file, &root.join("app")), None);
        manifest(
            "app/Cargo.toml",
            "[[bin]]\nname = \"tool\"\n[package]\nedition = \"2024\"\nname='my-app' # it\n[lib]\n",
        );
        assert_eq!(package_of(&file, root), package("my-app", "app"));
        manifest(
            "app/Cargo.toml",
            "[package]\nversion = \"1.0.0\"\n[lib]\nname = \"x\"\n",
        );
        assert_eq!(package_of(&file, root), None);
    }
}
