/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The semantic index of one loaded workspace, as `code_status` and the client's status report
//! it. Only the workspace's directory name travels, never its path.

use serde::{Deserialize, Serialize};

/// The longest error text a status carries.
const ERROR_CHARS: usize = 120;

/// Where a workspace's semantic index stands.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum IndexPhase {
    /// A build is running or queued.
    Building,
    /// Every root is indexed.
    Built,
    /// Not built, and no build is running: waiting does not help.
    Idle,
    /// The last build failed; see `error`.
    Failed,
    /// The engine has no index state, or did not answer in time.
    Unknown,
}

/// The index state of one loaded workspace.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceIndex {
    /// The workspace's directory name.
    pub workspace: String,
    pub phase: IndexPhase,
    /// For `failed`: the short error, without paths.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

impl WorkspaceIndex {
    pub fn new(workspace: impl Into<String>, phase: IndexPhase) -> Self {
        Self {
            workspace: workspace.into(),
            phase,
            error: None,
        }
    }

    /// A failed index with its error, cut short and with every path reduced to its last
    /// component.
    pub fn failed(workspace: impl Into<String>, error: &str) -> Self {
        Self {
            error: Some(short_error(error)),
            ..Self::new(workspace, IndexPhase::Failed)
        }
    }

    /// `shop: built`, `shop--wt-1a2b: idle, no build running`, `shop: failed: <error>`.
    pub fn describe(&self) -> String {
        let state = match (self.phase, &self.error) {
            (IndexPhase::Building, _) => "building".to_string(),
            (IndexPhase::Built, _) => "built".to_string(),
            (IndexPhase::Idle, _) => "idle, no build running".to_string(),
            (IndexPhase::Failed, Some(error)) => format!("failed: {}", short_error(error)),
            (IndexPhase::Failed, None) => "failed".to_string(),
            (IndexPhase::Unknown, _) => "unknown".to_string(),
        };
        format!("{}: {state}", self.workspace)
    }
}

fn trim_word(word: &str) -> &str {
    word.trim_matches(|c: char| "\"'`()[],;:".contains(c))
}

fn last_component(path: &str) -> Option<&str> {
    path.rsplit(['/', '\\']).find(|part| !part.is_empty())
}

/// `/x`, `~/x`, `\x` or `C:\x`.
fn starts_absolute(core: &str) -> bool {
    let bytes = core.as_bytes();
    core.starts_with(['/', '\\'])
        || core.starts_with("~/")
        || (bytes.len() > 2
            && bytes[0].is_ascii_alphabetic()
            && bytes[1] == b':'
            && bytes[2] == b'\\')
}

/// A word that closes the clause a path sits in: it ends in `:`, `,`, `;`, `)` or a quote.
fn ends_clause(word: &str) -> bool {
    word.ends_with([':', ',', ';', ')', '"', '\'', '`'])
}

/// `error` on one line, at most [`ERROR_CHARS`] characters, a word that is a path reduced to
/// its last component.
pub fn short_error(error: &str) -> String {
    let source: Vec<&str> = error.split_whitespace().collect();
    let mut words: Vec<String> = Vec::new();
    let mut i = 0;
    while i < source.len() {
        let word = source[i];
        let core = trim_word(word);
        if starts_absolute(core) {
            // An absolute path may contain spaces. Drop every following word up to and including
            // the next one that holds a separator, so no directory component after a space
            // survives (`/home/a/My Private Project/file.rs`). The scan stops at a word that
            // closes the clause, and when no separator follows the text is kept as it is.
            let mut end = i;
            let mut j = i;
            while j + 1 < source.len() && !ends_clause(source[j]) {
                j += 1;
                if source[j].contains(['/', '\\']) {
                    end = j;
                    break;
                }
            }
            let run = &source[i..=end];
            let final_word = run[run.len() - 1];
            let tail = trim_word(final_word);
            let last = if tail.contains(['/', '\\']) {
                last_component(tail)
            } else {
                None
            };
            let suffix = final_word
                .rfind(tail)
                .map_or("", |at| &final_word[at + tail.len()..]);
            words.push(format!("{}{suffix}", last.unwrap_or("<path>")));
            i = end + 1;
        } else if core.contains(['/', '\\']) {
            words.push(word.replace(core, last_component(core).unwrap_or("path")));
            i += 1;
        } else {
            words.push(word.to_string());
            i += 1;
        }
    }
    let line = words.join(" ");
    if line.chars().count() > ERROR_CHARS {
        let cut: String = line.chars().take(ERROR_CHARS).collect();
        format!("{cut}…")
    } else {
        line
    }
}
