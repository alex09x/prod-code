/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Starting the index of a root `ridx/status` reports as idle and unbuilt.
//!
//! Rust Intelligence has no method that starts a build. A root it was given but never queued
//! (`indexed: false`, `building: false`, no error) stays that way, and waiting for it only
//! times the question out. Removing the root as a workspace folder and adding it again is how a
//! client makes a language server take it up afresh, so that is what is sent.

use anyhow::Result;
use serde_json::{Value, json};
use std::path::Path;
use url::Url;

use crate::engine::GenericLspEngine;

/// The roots of a `ridx/status` result with no index and nothing working on one: not indexed,
/// not building, no changes waiting and no error. A root that is building, indexed or failed is
/// not listed, and neither is a status without roots (ridx has not taken the folders up yet).
pub fn idle_unbuilt_roots(status: &Value) -> Vec<String> {
    let Some(roots) = status.get("roots").and_then(Value::as_array) else {
        return Vec::new();
    };
    let flag = |root: &Value, key: &str| root.get(key).and_then(Value::as_bool) == Some(true);
    roots
        .iter()
        .filter(|root| {
            !flag(root, "indexed")
                && !flag(root, "building")
                && !flag(root, "pendingChanges")
                && root
                    .get("error")
                    .and_then(Value::as_str)
                    .is_none_or(str::is_empty)
        })
        .filter_map(|root| root.get("root").and_then(Value::as_str))
        .map(str::to_string)
        .collect()
}

/// The roots of `started` that `status` still reports idle and unbuilt. A root that has since
/// become building, indexed or failed is dropped: the start is then over and its own state
/// speaks, so a later idle report is not described as a build just started.
pub fn still_idle(started: &[String], status: &Value) -> Vec<String> {
    let idle = idle_unbuilt_roots(status);
    started
        .iter()
        .filter(|root| idle.contains(root))
        .cloned()
        .collect()
}

/// How long a root stays "just started" while it still reports idle: a build that did not show
/// up by then was not started, and the message says no build is running.
pub const START_GRACE: std::time::Duration = std::time::Duration::from_secs(3);

fn folder(root: &str) -> Option<Value> {
    let path = Path::new(root);
    let uri = Url::from_directory_path(path).ok()?;
    let name = path.file_name()?.to_str()?;
    Some(json!({ "uri": uri.to_string(), "name": name }))
}

/// The roots of a `ridx/status` result whose index was loaded from disk and which nothing is
/// checking.
fn idle_loaded_roots(status: &Value) -> Vec<&str> {
    let roots = status.get("roots").and_then(Value::as_array);
    roots
        .into_iter()
        .flatten()
        .filter(|root| {
            root["indexed"] == true && root["building"] != true && root["pendingChanges"] != true
        })
        .filter_map(|root| root["root"].as_str())
        .collect()
}

/// How long [`GenericLspEngine::check_loaded_indexes`] waits for ridx to take up the check. A
/// check that finds nothing to do can be over before it is seen.
const CHECK_SEEN_WITHIN: std::time::Duration = std::time::Duration::from_millis(300);

impl GenericLspEngine {
    /// Has a Rust Intelligence that has just started compare the indexes it loaded with the disk.
    /// It takes an index as current until it is told of a change, and files synced while no
    /// server ran were never told: references to new code came back empty, and after an upgrade
    /// of ridx the diagnostics failed on metadata of the older compiler (#2373). A changed
    /// manifest starts a run, which ends in milliseconds when nothing differs.
    pub async fn check_loaded_indexes(&self) -> Result<()> {
        if !self.config.is_ridx() {
            return Ok(());
        }
        let limit = std::time::Duration::from_secs(5);
        let status = self.ridx_status(limit).await?;
        let changes: Vec<Value> = idle_loaded_roots(&status)
            .into_iter()
            .map(|root| Path::new(root).join("Cargo.toml"))
            .filter(|manifest| manifest.is_file())
            .filter_map(|manifest| Url::from_file_path(manifest).ok())
            .map(|uri| json!({ "uri": uri.to_string(), "type": 2 }))
            .collect();
        if changes.is_empty() {
            return Ok(());
        }
        self.send_notification(
            "workspace/didChangeWatchedFiles",
            json!({ "changes": changes }),
        )
        .await?;
        // ridx reads the files of an event on another thread. Until then its status shows
        // nothing pending, and the first question would be answered from the old index.
        let started = tokio::time::Instant::now();
        while started.elapsed() < CHECK_SEEN_WITHIN
            && super::index_building(&self.ridx_status(limit).await?).is_none()
        {
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        Ok(())
    }

    /// Starts the index build of every idle unbuilt root in `status` by removing the root as a
    /// workspace folder and adding it again. Returns the roots it did this for; a root whose
    /// path is no folder is skipped. A failed notification is an error: the caller says the
    /// build could not be started.
    pub(crate) async fn start_idle_indexes(&self, status: &Value) -> Result<Vec<String>> {
        let mut started = Vec::new();
        for root in idle_unbuilt_roots(status) {
            let Some(folder) = folder(&root) else {
                continue;
            };
            for (added, removed) in [(json!([]), json!([folder])), (json!([folder]), json!([]))] {
                self.send_notification(
                    "workspace/didChangeWorkspaceFolders",
                    json!({ "event": { "added": added, "removed": removed } }),
                )
                .await?;
            }
            started.push(root);
        }
        Ok(started)
    }
}
