/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use anyhow::anyhow;
use prod_code_protocol::{AnyStream, ProdCodeCodec};
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use tokio_util::codec::Framed;

pub struct LspSession {
    pub remote: SocketAddr,
    pub(crate) framed: Framed<AnyStream, ProdCodeCodec>,
    pub(crate) root: PathBuf,
    /// The documents open in the server, by URI: the file, and a hash of the disk text last
    /// sent for it (`None` for a proposed text, which is not the file's).
    pub(crate) opened: HashMap<String, (PathBuf, Option<u64>)>,
    pub(crate) next_id: i64,
    /// The engine the gateway chose for this session.
    pub engine: String,
    /// When the gateway loaded that engine; `None` when it does not say (#381).
    pub(crate) engine_loaded: Option<std::time::Instant>,
    /// When a refresh last synced changed files to the node: the server may be indexing them
    /// again, however old its engine (#1422).
    pub(crate) refreshed: Option<std::time::Instant>,
    /// Whether the gateway holds this engine's index questions until its server is ready, so
    /// that an empty answer is final (#391).
    pub(crate) index_gated: bool,
    /// Whether the server goes by the text that files have on disk until its index has it, and
    /// knows the uses in code that is not compiled: Rust Intelligence since 0.6.0.
    pub(crate) goes_by_text: bool,
    /// Whether whoever holds this session goes on by itself where the gateway sends it.
    pub(crate) follows_moves: bool,
}

/// The gateway sent an open session to another node, where the question has to be asked again.
#[derive(Debug)]
pub(crate) struct Moved {
    pub(crate) to: Option<SocketAddr>,
    target: String,
    reason: String,
}

impl Moved {
    pub(crate) fn error(target: String, reason: Option<String>) -> anyhow::Error {
        let addresses = crate::cluster::parse_remotes(&target).ok();
        anyhow::Error::new(Self {
            to: addresses.and_then(|addresses| addresses.into_iter().next()),
            target,
            reason: reason.unwrap_or_default(),
        })
    }
}

impl std::fmt::Display for Moved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "session rebalanced to {}: {}", self.target, self.reason)
    }
}

impl std::error::Error for Moved {}

/// How long after its engine was loaded an empty `workspace/symbol` answer may still be early:
/// a language server indexes after it starts (#381).
pub const INDEXING_GRACE: std::time::Duration = std::time::Duration::from_secs(30);

// Includes connection, sync and cold engine loading. A dead gateway must not hold a caller
// indefinitely before its first LSP request even starts (#430).
pub(crate) const OPEN_BUDGET: std::time::Duration = std::time::Duration::from_secs(180);

pub(crate) fn timeout_error(stage: &str, budget: std::time::Duration) -> anyhow::Error {
    anyhow!(
        "timeout {stage} after {} ms; the gateway may be loading or short of capacity. \
             Run `prod-code cluster` to inspect it, then retry or select another node",
        budget.as_millis()
    )
}

/// The version a session opens a document with. As `minVersion` it makes Rust Intelligence answer
/// from the opened text once compiled. Without it, 0.4.0 and later answer unsaved text from its
/// syntax alone and miss a call whose method exists only there.
pub(crate) const OPENED_VERSION: i64 = 1;

/// A hash of a document's text, to tell whether the file still holds what was sent.
pub(crate) fn text_hash(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// How long a request may take before the session gives up on it. A structural rewrite searches
/// the workspace with type inference and legitimately takes minutes. A file's diagnostics are a
/// full check of it: 85 s cold for a 4,246-line file on an aarch64 build node, where 60 s made
/// the client give up and send the same work again (#237). Everything else is an interactive
/// query and should not take long.
pub(crate) fn budget_for(method: &str) -> std::time::Duration {
    std::time::Duration::from_secs(match method {
        "prodCode/structuralReplace" => 900,
        "textDocument/diagnostic" => 300,
        // The gateway may hold an index question while the server finishes indexing (#391).
        m if prod_code_protocol::readiness::needs_index(m) => 120,
        _ => 60,
    })
}

/// Notes of index questions that the gateway answered while the language server was still loading
/// or indexing, each with the checkout it is about; a tool's answer carries them (#391).
type Notes = std::sync::Mutex<Vec<(PathBuf, IndexingNote)>>;

/// The notes of commands, which ask for one thing in a process.
static INDEXING_NOTES: Notes = Notes::new(Vec::new());

tokio::task_local! {
    /// The notes of one tool call. Calls in the same checkout run side by side, and the one that
    /// ended first took the notes of the others.
    static CALL_NOTES: Notes;
}

/// Runs a tool call that has notes of its own. The scope holds the call by value, and in a debug
/// build its poll has room for a second one on the stack, so the call goes to the heap.
pub(crate) fn with_own_notes<F: Future>(call: F) -> impl Future<Output = F::Output> {
    CALL_NOTES.scope(Notes::default(), Box::pin(call))
}

fn is_in_call() -> bool {
    CALL_NOTES.try_with(|_| ()).is_ok()
}

fn notes<T>(change: impl FnOnce(&mut Vec<(PathBuf, IndexingNote)>) -> T) -> T {
    let locked = |notes: &Notes| change(&mut notes.lock().unwrap_or_else(|e| e.into_inner()));
    match is_in_call() {
        true => CALL_NOTES.with(locked),
        false => locked(&INDEXING_NOTES),
    }
}

/// Whether the notes about a checkout stand under an answer about `root`. In a tool call all do: a
/// question about a file goes to the checkout that the file is in, which can be another one.
fn belong_to(root: &Path) -> impl Fn(&Path) -> bool {
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    let all = is_in_call();
    move |about| all || about == root
}

/// What the language server was doing when it was asked, and when to ask again.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexingNote {
    /// "indexing (1 / 3, 33%) for 2 s".
    pub text: String,
    /// The estimate of when the work is done, 5 to 60 s. `None` for a server that does not
    /// report its indexing: there is no work to wait for, and asking again changes nothing by
    /// itself (#1969). Nor for an answer that did not wait for the work.
    pub retry_after_secs: Option<u64>,
    /// The index has no data of these targets, which `text` names too (#2411).
    pub not_indexed: Option<prod_code_protocol::readiness::NotIndexed>,
    /// The answer did not wait for the changes that `text` names.
    pub early: bool,
}

impl IndexingNote {
    /// Whether the server reported work it was still doing, as against saying nothing.
    pub fn is_busy(&self) -> bool {
        self.retry_after_secs.is_some()
    }
}

pub(crate) fn record_indexing_note(root: &Path, busy: &prod_code_protocol::readiness::Busy) {
    if busy.early.is_some() && busy.not_indexed.is_some() {
        // Two things to tell. Waiting helps with the first of them alone.
        let (mut early, mut lacking) = (busy.clone(), busy.clone());
        early.not_indexed = None;
        lacking.early = None;
        record_indexing_note(root, &early);
        return record_indexing_note(root, &lacking);
    }
    let note = IndexingNote {
        text: busy.describe(),
        retry_after_secs: (!busy.unreported && busy.early.is_none())
            .then(|| busy.retry_after_secs()),
        not_indexed: busy.not_indexed.clone(),
        early: busy.early.is_some(),
    };
    notes(|all| {
        let mut known = all.iter();
        if !known.any(|(about, known)| about == root && known.text == note.text) {
            all.push((root.to_path_buf(), note));
        }
    });
}

/// Drops the notes of a server that does not report its indexing from those recorded for the
/// checkout at `root`, and keeps the ones about work it reported. A tool that went on after an
/// empty answer, and found one by another way (the bare name after the qualified one, the
/// references after the index was built), has a non-empty answer: that the first one was empty
/// is no longer something to tell about it (#1969). That the index lacks targets is told about
/// any answer (#2411), and so is a change that an answer did not wait for.
pub fn retain_busy_indexing_notes(root: &Path) {
    let belongs = belong_to(root);
    notes(|all| {
        all.retain(|(about, note)| {
            !belongs(about) || note.is_busy() || note.not_indexed.is_some() || note.early
        });
    });
}

/// Whether an answer of this call came with a note, so that it is not one to keep for later calls.
pub(crate) fn has_indexing_notes(root: &Path) -> bool {
    let belongs = belong_to(root);
    notes(|all| all.iter().any(|(about, _)| belongs(about)))
}

/// The indexing notes recorded for the checkout at `root` itself since the last call.
pub fn take_indexing_notes(root: &Path) -> Vec<IndexingNote> {
    let root = std::fs::canonicalize(root).unwrap_or_else(|_| root.to_path_buf());
    take_notes(|about| about == root)
}

/// The notes that stand under an answer about `root`.
pub(crate) fn take_notes_of_call(root: &Path) -> Vec<IndexingNote> {
    take_notes(belong_to(root))
}

fn take_notes(is_meant: impl Fn(&Path) -> bool) -> Vec<IndexingNote> {
    notes(|all| {
        let taken = all.extract_if(.., |(about, _)| is_meant(about));
        taken.map(|(_, note)| note).collect()
    })
}
