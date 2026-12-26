/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The file changes that ridx is told of, and when its status can be believed again.
//!
//! ridx takes the files of an event up on a thread of its own. Until then `ridx/status` calls the
//! index current, for 0.3 to 8 ms with one file on a build node, and a question right behind a
//! sync was answered from the index before it as if that was final. So the engine keeps what it
//! reported until the status lists it or had the time to. Since 0.6.0 changes are pending from the
//! moment that ridx has read the event, so a status that says none are is right about every file.

use anyhow::Result;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex as StdMutex;
use std::time::Duration;
use tokio::time::Instant;
use url::Url;

use crate::engine::GenericLspEngine;
use crate::types::lock_unpoisoned;

/// How long the status is asked again for a file that it does not list. One that has the text of
/// the index never appears.
const TAKEN_UP_WITHIN: Duration = Duration::from_millis(300);

/// The files that were reported and not listed since, by their [`real`] paths.
#[derive(Default)]
pub(crate) struct Reported(StdMutex<HashMap<PathBuf, Sent>>);

struct Sent {
    at: Instant,
    /// When a status asked for behind the event was answered. ridx reads its messages in order, so
    /// it had read the event by then, however busy it was before.
    read: Option<Instant>,
}

fn path_of(event: &Value) -> Option<PathBuf> {
    let uri = Url::parse(event["uri"].as_str()?).ok()?;
    // `to_file_path` takes any scheme.
    let path = (uri.scheme() == "file").then(|| uri.to_file_path())?;
    path.ok()
}

/// `path` without the links in it, as ridx names files. One that is gone is named by its directory.
pub(super) fn real(path: &Path) -> PathBuf {
    let by_directory = || Some(real(path.parent()?).join(path.file_name()?));
    let real = std::fs::canonicalize(path).ok().or_else(by_directory);
    real.unwrap_or_else(|| path.to_path_buf())
}

/// The files in the parameters of `workspace/didChangeWatchedFiles` by their [`real`] paths.
pub(crate) fn files_of(params: &Value) -> Vec<PathBuf> {
    let events = params["changes"].as_array().into_iter().flatten();
    events.filter_map(path_of).map(|path| real(&path)).collect()
}

impl Reported {
    /// `changed` is in an event that is about to be sent, or was sent just now.
    pub(crate) fn record(&self, changed: &[PathBuf]) {
        let sent = || Sent {
            at: Instant::now(),
            read: None,
        };
        let mut files = lock_unpoisoned(&self.0);
        files.extend(changed.iter().map(|file| (file.clone(), sent())));
    }

    /// Whether `status`, asked for at `asked` and answered just now, may be older than an event: a
    /// file reported before is not in its list, and ridx had little time for it since it read the
    /// event. A list that is cut off says that much is changed already.
    fn is_ahead_of(&self, status: &Value, asked: Instant) -> bool {
        let roots = status["roots"].as_array().map(Vec::as_slice);
        let roots = roots.unwrap_or_default();
        let has_nothing_pending =
            |root: &Value| root.get("outdatedFiles").is_some() && root["pendingChanges"] == false;
        let has_all = !roots.is_empty() && roots.iter().all(has_nothing_pending);
        let mut listed = Vec::new();
        for root in roots {
            // After a run that failed the files of before it stay in the list, so it does not tell
            // whether one of them changed again. The next run does.
            if root["error"].is_string() && root["building"] != true {
                continue;
            }
            let files = root["changedFiles"].as_array();
            let files = files.map(Vec::as_slice).unwrap_or_default();
            if root["changedFileCount"].as_u64().unwrap_or(0) > files.len() as u64 {
                return false;
            }
            listed.extend(files.iter().filter_map(Value::as_str).map(Path::new));
        }
        let now = Instant::now();
        let mut files = lock_unpoisoned(&self.0);
        files.retain(|file, sent| {
            if sent.at > asked {
                return true;
            }
            let read = *sent.read.get_or_insert(now);
            !has_all && now - read < TAKEN_UP_WITHIN && !listed.contains(&file.as_path())
        });
        files.values().any(|sent| sent.at <= asked)
    }
}

impl GenericLspEngine {
    /// `ridx/status`, asked again until it knows of the changes that ridx was told of a moment
    /// ago. Each request gets `limit`.
    pub(super) async fn ridx_status_with_changes(&self, limit: Duration) -> Result<Value> {
        let mut first = None;
        loop {
            let asked = Instant::now();
            let status = self.ridx_status(limit).await?;
            let first = *first.get_or_insert_with(Instant::now);
            // A change that came after the question is none of its business.
            if !self.reported.is_ahead_of(&status, asked) || first.elapsed() >= TAKEN_UP_WITHIN {
                return Ok(status);
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn events(files: &[&str]) -> Value {
        let event = |file: &&str| json!({ "uri": format!("file:///w/{file}"), "type": 2 });
        json!({ "changes": files.iter().map(event).collect::<Vec<_>>() })
    }

    /// The client may name the checkout by a link. ridx follows it.
    #[cfg(unix)]
    #[test]
    fn a_file_has_one_path_whatever_link_leads_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path().canonicalize().unwrap();
        std::fs::create_dir(dir.join("w")).unwrap();
        std::fs::write(dir.join("w/a.rs"), "").unwrap();
        std::os::unix::fs::symlink(dir.join("w"), dir.join("link")).unwrap();
        // The last two are gone.
        for file in ["a.rs", "b.rs", "src/c.rs"] {
            assert_eq!(real(&dir.join("link").join(file)), dir.join("w").join(file));
        }
        assert_eq!(real(Path::new("a.rs")), Path::new("a.rs"));
    }

    #[tokio::test(start_paused = true)]
    async fn a_status_without_a_file_just_reported_is_an_old_one() {
        let status = |files: Value, count: u64| {
            let root = json!({ "changedFiles": files, "changedFileCount": count });
            json!({ "roots": [root] })
        };
        let none = || status(json!([]), 0);
        let reported = Reported::default();
        assert!(!reported.is_ahead_of(&none(), Instant::now()));
        let before = Instant::now();
        tokio::time::advance(Duration::from_millis(1)).await;
        reported.record(&files_of(&events(&["src/a.rs", "Cargo.toml"])));
        // The status of before the event is right about its own time.
        assert!(!reported.is_ahead_of(&none(), before));
        // ridx was at something else for long and has read the event only now.
        tokio::time::advance(10 * TAKEN_UP_WITHIN).await;
        assert!(reported.is_ahead_of(&none(), Instant::now()));
        // One of another package with the same path in it is another file.
        let one = status(json!(["/w/src/a.rs", "/w/b/Cargo.toml"]), 2);
        assert!(reported.is_ahead_of(&one, Instant::now()));
        // A list that is cut off shows that the server is at it.
        let many = status(json!(["/w/src/b.rs"]), 101);
        assert!(!reported.is_ahead_of(&many, Instant::now()));
        let other = status(json!(["/w/Cargo.toml"]), 1);
        assert!(!reported.is_ahead_of(&other, Instant::now()));
        assert!(lock_unpoisoned(&reported.0).is_empty());

        // A file with the text of the index is never listed.
        reported.record(&files_of(&events(&["src/a.rs"])));
        assert!(reported.is_ahead_of(&none(), Instant::now()));
        tokio::time::advance(TAKEN_UP_WITHIN).await;
        assert!(!reported.is_ahead_of(&none(), Instant::now()));
        assert!(lock_unpoisoned(&reported.0).is_empty());
    }

    #[tokio::test(start_paused = true)]
    async fn a_server_that_says_that_nothing_is_pending_has_read_every_event() {
        let reported = Reported::default();
        let mut root = json!({ "changedFiles": [], "changedFileCount": 0, "outdatedFiles": null,
            "pendingChanges": true });
        let is_ahead = |root: &Value| {
            reported.record(&files_of(&events(&["src/a.rs"])));
            reported.is_ahead_of(&json!({ "roots": [root] }), Instant::now())
        };
        assert!(is_ahead(&root), "it is reading the files");
        root["pendingChanges"] = false.into();
        assert!(!is_ahead(&root) && lock_unpoisoned(&reported.0).is_empty());
        // Up to 0.5 that can be a status of before the event.
        root.as_object_mut().unwrap().remove("outdatedFiles");
        assert!(is_ahead(&root));

        // The file that a run failed at is still in the list when it is saved again.
        let mut failed = json!({ "changedFiles": ["/w/src/a.rs"], "changedFileCount": 1,
            "outdatedFiles": null, "pendingChanges": true, "error": "no package `nope`" });
        assert!(is_ahead(&failed));
        failed["building"] = true.into();
        assert!(!is_ahead(&failed), "the next run has it");
    }
}
