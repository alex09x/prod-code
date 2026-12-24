/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Targets the index of a root has no data for (#2411).
//!
//! `ridx/status` calls a root indexed once the crates that compiled are in its index. A target
//! behind a crate that does not compile is left out, and its uses are missing from an answer that
//! looks whole. ridx writes down both: `complete` in the index's manifest, and the first three
//! such targets in the log of the run.

use prod_code_protocol::readiness::Busy;
use serde_json::Value;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// How much of the end of a run's log is read: the targets are named in its last lines.
const LOG_TAIL: u64 = 64 * 1024;
/// ridx names no more targets than this in one log.
const NAMED_AT_MOST: usize = 3;

/// The note for `method`'s answer when it lists uses and an index of `status` lacks targets.
pub(super) async fn uses_left_out(method: &str, status: &Value) -> Option<Busy> {
    if !lists_uses(method) {
        return None;
    }
    let roots = roots(status);
    tokio::task::spawn_blocking(move || note(&roots))
        .await
        .ok()
        .flatten()
}

/// Requests whose answer lists uses, which a target without an index may hold too.
fn lists_uses(method: &str) -> bool {
    matches!(
        method,
        "textDocument/references"
            | "textDocument/implementation"
            | "textDocument/rename"
            | "callHierarchy/incomingCalls"
            | "typeHierarchy/subtypes"
    )
}

/// The roots of a `ridx/status` result.
fn roots(status: &Value) -> Vec<PathBuf> {
    status
        .get("roots")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|root| root.get("root").and_then(Value::as_str))
        .map(PathBuf::from)
        .collect()
}

/// The note for an answer from the indexes of `roots`, or `None` when all of them are complete.
fn note(roots: &[PathBuf]) -> Option<Busy> {
    let missing: Vec<String> = roots
        .iter()
        .filter_map(|root| missing_targets(root))
        .collect();
    (!missing.is_empty()).then(|| Busy::not_indexed(missing.join(", ")))
}

/// The targets the index of `root` lacks, named as far as its log names them.
fn missing_targets(root: &Path) -> Option<String> {
    #[derive(serde::Deserialize)]
    struct Manifest {
        complete: Option<bool>,
    }
    let index = root.join("target/ridx");
    let file = std::fs::File::open(index.join("ridx_manifest.json")).ok()?;
    let manifest: Manifest = serde_json::from_reader(std::io::BufReader::new(file)).ok()?;
    if manifest.complete != Some(false) {
        return None;
    }
    // A run for one saved file names no targets: the run before it did.
    let named = ["reindex.log", "reindex.prev.log"]
        .iter()
        .map(|log| named_in(&tail(&index.join(log)).unwrap_or_default()))
        .find(|names| !names.is_empty())
        .unwrap_or_default();
    Some(match named.len() {
        0 => "some targets".to_string(),
        NAMED_AT_MOST => format!("{} and maybe others", named.join(", ")),
        _ => named.join(", "),
    })
}

fn tail(log: &Path) -> std::io::Result<String> {
    let mut file = std::fs::File::open(log)?;
    let length = file.metadata()?.len();
    file.seek(SeekFrom::Start(length.saturating_sub(LOG_TAIL)))?;
    let mut bytes = Vec::new();
    file.take(LOG_TAIL).read_to_end(&mut bytes)?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

/// The targets of the ``Not indexed    : `b` of b`` lines.
fn named_in(log: &str) -> Vec<String> {
    log.lines()
        .filter_map(|line| line.trim_start().strip_prefix("Not indexed"))
        .filter_map(|rest| rest.trim_start().strip_prefix(':'))
        .map(|name| name.trim().to_string())
        .filter(|name| !name.is_empty())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn index(complete: &str, logs: &[(&str, &str)]) -> tempfile::TempDir {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path().join("target/ridx");
        std::fs::create_dir_all(&dir).unwrap();
        let manifest = format!(r#"{{"crates":[{{"name":"a"}}],{complete}"version":"2.0"}}"#);
        std::fs::write(dir.join("ridx_manifest.json"), manifest).unwrap();
        for (name, text) in logs {
            std::fs::write(dir.join(name), text).unwrap();
        }
        root
    }

    fn missing(root: &tempfile::TempDir) -> Option<String> {
        note(&[root.path().to_path_buf()]).and_then(|busy| busy.not_indexed)
    }

    const NAMES_B: &str = "error: could not compile `a` (lib)\n  Not indexed    : `b` of b\n\nSuccess: Indexed workspace\n";

    #[test]
    fn an_incomplete_index_names_the_targets_its_log_names() {
        let incomplete = r#""complete":false,"#;
        let one = index(incomplete, &[("reindex.log", NAMES_B)]);
        assert_eq!(missing(&one).as_deref(), Some("`b` of b"));

        // The run for one saved file says nothing of targets; the run before it does.
        let saved = index(
            incomplete,
            &[
                ("reindex.log", "RIDX Success: Direct fast-path indexing\n"),
                ("reindex.prev.log", NAMES_B),
            ],
        );
        assert_eq!(missing(&saved).as_deref(), Some("`b` of b"));

        let three = "  Not indexed    : `b` of b\n  Not indexed    : `c` of c as a test\n  Not indexed    : `d` of d\n";
        let many = index(incomplete, &[("reindex.log", three)]);
        assert_eq!(
            missing(&many).as_deref(),
            Some("`b` of b, `c` of c as a test, `d` of d and maybe others")
        );

        let unnamed = index(incomplete, &[]);
        assert_eq!(missing(&unnamed).as_deref(), Some("some targets"));
    }

    #[test]
    fn a_complete_index_and_one_that_does_not_say_get_no_note() {
        for complete in [r#""complete":true,"#, ""] {
            assert!(missing(&index(complete, &[("reindex.log", NAMES_B)])).is_none());
        }
        assert!(note(&[PathBuf::from("/no/such/root")]).is_none());
        assert!(!lists_uses("textDocument/definition"));
        assert!(lists_uses("callHierarchy/incomingCalls"));
    }
}
