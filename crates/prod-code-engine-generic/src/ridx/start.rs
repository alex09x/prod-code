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

fn folder(root: &str) -> Option<Value> {
    let path = Path::new(root);
    let uri = Url::from_directory_path(path).ok()?;
    let name = path.file_name()?.to_str()?;
    Some(json!({ "uri": uri.to_string(), "name": name }))
}

impl GenericLspEngine {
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
