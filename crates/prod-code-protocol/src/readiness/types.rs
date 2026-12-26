/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// How a server tells that it is ready to answer from its index.
#[derive(Clone, Copy, Debug, Default)]
pub enum ReadySignal {
    /// It reports its loading and indexing as work-done progress (gopls, clangd, sourcekit-lsp):
    /// ready when no work it began is still going.
    Progress,
    /// It logs a line when it is set up, and again when it has listed the files of its project
    /// anew (basedpyright and pyright: `Found 2000 source files`); the function recognises that
    /// line. Progress it reports is work that no question needs.
    Log(fn(&str) -> bool),
    /// It holds a question until it can answer it (the native TypeScript server).
    HoldsQuestions,
    /// Nothing is known: its answers are taken as they come.
    #[default]
    Unknown,
}

/// The work a server is still doing when asked: what it calls it, how far it is, and for how
/// long it has been at it.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Busy {
    pub title: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percentage: Option<u64>,
    /// Milliseconds since the work began.
    pub for_ms: u64,
    /// Not work the server reported: the server was expected to report its loading and
    /// indexing and has said nothing, so there is no work to wait for. Its empty answer is not
    /// proven final, and asking again later changes nothing by itself (#1969).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub unreported: bool,
    /// The index is current and has no data of these targets: uses in them can be missing from the
    /// answer, and waiting changes nothing (#2411).
    /// `unreported` is set too, so that a client that does not know this member does not advise
    /// to ask again soon.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub not_indexed: Option<NotIndexed>,
    /// The loaded index lacks changes that the answer did not wait for, or that waiting does not
    /// bring in. This says which these are and what may be missing: "src/a.rs changed and is not
    /// in the index yet. This answer goes by the saved text of Rust files. ...". `unreported` is
    /// set too, as for `not_indexed`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub early: Option<String>,
}

/// Targets of the project that an index has no data for.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct NotIndexed {
    /// Their names, each with the reason in parentheses.
    pub targets: String,
    /// Whether code that compiles again brings some of them into the index.
    #[serde(default)]
    pub mendable: bool,
    /// For a rename that covered these targets as far as it could: the server's words about the
    /// places it left. They name the targets too.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub left: Option<String>,
}

impl NotIndexed {
    /// What the answer lacks and how to find it, for the line under an answer. `grep` and `check`
    /// are the names the reader's tools have.
    pub fn advice(&self, grep: &str, check: &str) -> String {
        if let Some(left) = &self.left {
            return format!("{left} Look at these places and rename them by hand where needed");
        }
        let mend = if self.mendable {
            format!(", or fix the errors {check} shows and ask again")
        } else {
            String::new()
        };
        format!(
            "the index has no data for {}: uses there can be missing from this answer. Look for the name with {grep}{mend}",
            self.targets
        )
    }
}

impl Busy {
    /// The note for an answer from an index that lacks `targets`.
    pub fn not_indexed(targets: NotIndexed) -> Self {
        Self {
            title: "index without some targets".to_string(),
            message: None,
            percentage: None,
            for_ms: 0,
            unreported: true,
            not_indexed: Some(targets),
            early: None,
        }
    }

    /// The note for an answer that did not wait for the index to have every change.
    pub fn early(note: String) -> Self {
        Self {
            title: "index without the latest changes".to_string(),
            message: None,
            percentage: None,
            for_ms: 0,
            unreported: true,
            not_indexed: None,
            early: Some(note),
        }
    }

    /// The note for a server that is expected to report and does not, `for_ms` after it
    /// started.
    pub fn unreported(for_ms: u64) -> Self {
        Self {
            title: "not reporting".to_string(),
            message: Some("the server does not say whether it is still indexing".to_string()),
            percentage: None,
            for_ms,
            unreported: true,
            not_indexed: None,
            early: None,
        }
    }

    /// "indexing (1234/5000, 25%) for 3 s", for a note under an answer.
    pub fn describe(&self) -> String {
        if let Some(lacking) = &self.not_indexed {
            return match &lacking.left {
                Some(left) => left.clone(),
                None => format!("the index has no data for {}", lacking.targets),
            };
        }
        if let Some(early) = &self.early {
            return early.clone();
        }
        if self.unreported {
            return "the server does not say whether it is still indexing".to_string();
        }
        let mut detail = Vec::new();
        if let Some(message) = self.message.as_deref().filter(|m| !m.is_empty()) {
            detail.push(message.to_string());
        }
        if let Some(percentage) = self.percentage {
            detail.push(format!("{percentage}%"));
        }
        let detail = if detail.is_empty() {
            String::new()
        } else {
            format!(" ({})", detail.join(", "))
        };
        format!("{}{detail} for {} s", self.title, self.for_ms / 1000)
    }

    /// When to ask again, in seconds: the time the work still needs if its percentage and the
    /// time it has run say so, else 30 s. Never under 5 s (the work moves in steps) and never
    /// over 60 s (a longer wait should be asked about again, not trusted).
    pub fn retry_after_secs(&self) -> u64 {
        const DEFAULT: u64 = 30;
        let estimate = match self.percentage {
            Some(done @ 1..=99) if self.for_ms > 0 => {
                (self.for_ms.saturating_mul(100 - done) / done).div_ceil(1000)
            }
            _ => DEFAULT,
        };
        estimate.clamp(5, 60)
    }
}

/// Whether an answer from the index is empty: no result, an empty list or an empty object. Such
/// an answer from a server whose readiness is not proven is not known to be final.
pub fn is_empty_answer(answer: &serde_json::Value) -> bool {
    if answer.get("error").is_some() {
        return false;
    }
    match answer.get("result") {
        None | Some(serde_json::Value::Null) => true,
        Some(serde_json::Value::Array(items)) => items.is_empty(),
        Some(serde_json::Value::Object(members)) => members.is_empty(),
        Some(_) => false,
    }
}

/// Whether a server is ready to answer from its index, still working, or has never said.
#[derive(Clone, Debug, PartialEq)]
pub enum ReadyState {
    /// Working on loading or indexing (or still within the settle or log window after
    /// `initialized`).
    Busy(Busy),
    /// Finished the work it reported, logged its setup line, or holds questions itself: an empty
    /// answer from its index is final.
    Ready,
    /// Never reported progress or its setup line (for example `sourcekit-lsp` 5.10, which has no
    /// background indexing, or a server with [`ReadySignal::Unknown`]): it is not busy, yet
    /// whether an empty answer is final is unknown.
    Unknown,
}

impl ReadyState {
    /// Short label for diagnostics and usage metrics (`loading`, `indexing`, `ready`, `unknown`).
    pub fn as_str(&self) -> &'static str {
        match self {
            Self::Busy(busy) if busy.title == "starting" => "loading",
            Self::Busy(_) => "indexing",
            Self::Ready => "ready",
            Self::Unknown => "unknown",
        }
    }
}

/// The JSON-RPC member an engine adds to an answer given while its server was still busy, and
/// the notification the gateway turns it into for its client.
pub const BUSY_MEMBER: &str = "prodCodeIndexing";
pub const BUSY_NOTIFICATION: &str = "prod-code/indexing";

/// The member of a question's parameters with which a client says that it only reads the answer. It
/// can then come before the index has the latest changes, with a note. With `true` an answer that
/// has no place and no use waits all the same. With [`READING_ANY`] it does not, where nothing is
/// as good an answer. A tool that writes edits from the answer leaves the member out, and its
/// question waits.
pub const READING_MEMBER: &str = "prodCodeReading";
pub const READING_ANY: &str = "any";

/// Requests a server answers from its index, which are empty or partial until it has indexed.
pub fn needs_index(method: &str) -> bool {
    matches!(
        method,
        "workspace/symbol"
            | "textDocument/references"
            | "textDocument/implementation"
            | "textDocument/rename"
            | "textDocument/definition"
            | "textDocument/prepareCallHierarchy"
            | "textDocument/prepareTypeHierarchy"
            | "callHierarchy/incomingCalls"
            | "callHierarchy/outgoingCalls"
            | "typeHierarchy/supertypes"
            | "typeHierarchy/subtypes"
    )
}

/// How long a question answered from the index waits for the server to finish loading and
/// indexing before it is asked anyway, with a note of how far the server got.
pub const INDEX_WAIT: Duration = Duration::from_secs(30);

/// Default settle window after `initialized` for a server that reports progress to begin its
/// first work item: `gopls` and `clangd` began within 0.15 s on a build node, while slower
/// presets (such as `sourcekit-lsp`, ~1.4 s) set a longer window per server (#1969).
pub const SETTLE: Duration = Duration::from_millis(500);

/// How long a server that announces its readiness in its log is waited for at most: one that
/// never logs the line is not waited on forever.
pub(crate) const LOG_LIMIT: Duration = Duration::from_secs(120);

/// How long such a server is waited for after a file was added to its project. The line came
/// after 1 s for 200 files and after 2.7 s for 11 000. It never comes for a file that the
/// project's settings exclude.
pub(crate) const LISTING_LIMIT: Duration = Duration::from_secs(10);

/// How often a wait looks again when nothing was reported: the settle and log windows end
/// without a message.
pub(crate) const RECHECK: Duration = Duration::from_millis(100);

pub(crate) struct Work {
    pub(crate) token: String,
    pub(crate) title: String,
    pub(crate) message: Option<String>,
    pub(crate) percentage: Option<u64>,
    pub(crate) began: Instant,
}

pub(crate) struct State {
    pub(crate) started: Instant,
    pub(crate) active: Vec<Work>,
    pub(crate) progress_seen: bool,
    pub(crate) logged_ready: bool,
    pub(crate) added: Option<Added>,
    /// File events so far, to number their marks.
    pub(crate) events: u64,
}

/// A file was added to the project, and the server has not listed the files since.
pub(crate) struct Added {
    pub(crate) at: Instant,
    /// The id of the request that was sent after the file event.
    pub(crate) mark: String,
    /// The server has answered that request, so it knows of the file.
    pub(crate) heard: bool,
}

/// A progress token as text, whether the server sent it as a string or a number.
pub(crate) fn token_text(token: &serde_json::Value) -> String {
    match token {
        serde_json::Value::String(s) => s.clone(),
        other => other.to_string(),
    }
}

/// Whether a basedpyright or pyright log line says it has found its source files, after which
/// it holds a question until it can answer it.
pub fn pyright_found_sources(line: &str) -> bool {
    line == "No source files found."
        || (line.starts_with("Found ") && line.trim_end().ends_with(" source files"))
        || (line.starts_with("Found ") && line.trim_end().ends_with(" source file"))
}
