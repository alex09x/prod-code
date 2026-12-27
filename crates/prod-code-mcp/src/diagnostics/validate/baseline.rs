/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use anyhow::Result;
use std::collections::HashMap;
use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::budget::ValidationBudget;
use super::unreached::Unreached;
use crate::diagnostics::parse::parse_items;
use crate::diagnostics::reexport::display;
use crate::diagnostics::types::DiagnosticsReport;
use crate::session::LspSession;

/// The files of a proposal and of `also_check` as they were before it, in that order.
pub(super) struct Before<'a> {
    /// What the proposal calls them.
    names: Vec<&'a PathBuf>,
    /// The paths that they have in the checkout. Those of files that move are other ones.
    pub(super) files: Vec<&'a PathBuf>,
    pub(super) texts: Vec<Option<String>>,
}

impl<'a> Before<'a> {
    pub(super) fn new(
        root: &Path,
        edits: &'a [(PathBuf, String)],
        also_check: &'a [PathBuf],
        moved: &'a [(PathBuf, PathBuf)],
    ) -> Self {
        let mut before = Self {
            names: edits
                .iter()
                .map(|(file, _)| file)
                .chain(also_check)
                .collect(),
            files: Vec::new(),
            texts: Vec::new(),
        };
        let news = edits.iter().map(|(_, new)| Some(new.as_str()));
        let news = news.chain(also_check.iter().map(|_| None));
        for (name, new) in before.names.iter().copied().zip(news) {
            let from = moved
                .iter()
                .find(|(to, _)| to == name)
                .map(|(_, from)| from);
            let file = from.unwrap_or(name);
            before.files.push(file);
            // A file that moves is still there as it was, also when its text stays the same.
            before
                .texts
                .push(text(root, file, new.filter(|_| from.is_none())));
        }
        before
    }

    /// A session with all of the texts open.
    pub(super) async fn open(
        &self,
        remote: SocketAddr,
        root: &Path,
        hint: Option<&Path>,
        budget: &ValidationBudget,
    ) -> Result<LspSession> {
        let texts = self.texts.iter().zip(&self.files);
        let texts = texts.map(|(text, file)| as_edited(file, text.as_deref().unwrap_or("")));
        let texts: Vec<String> = texts.collect();
        let files = self.files.iter().map(|file| file.as_path());
        let texts = files.zip(texts.iter().map(String::as_str));
        open_texts(remote, root, hint, budget, "baseline", texts).await
    }

    /// The diagnostics the texts had, each with its text, for the files that are `wanted`. They are
    /// optional evidence and must not consume the proposal's budget: a file that gives none in time
    /// is left out.
    pub(super) async fn diagnostics(
        &self,
        session: &mut LspSession,
        root: &Path,
        budget: &ValidationBudget,
        wanted: impl Fn(&Path) -> bool,
    ) -> Result<HashMap<String, (DiagnosticsReport, String)>> {
        let mut found = HashMap::new();
        let mut unreached = Unreached::new(root);
        let files = self.names.iter().zip(&self.files).zip(&self.texts);
        for ((name, file), text) in files.filter(|((name, _), _)| wanted(name)) {
            let Some(text) = text else {
                continue;
            };
            let cap = budget.auxiliary * 2;
            let result = unreached.diagnostics(session, file, (budget, cap));
            if let Ok(result) = result.await {
                let shown = display(root, name);
                let report = parse_items(&shown, &result);
                found.insert(shown, (report, text.clone()));
            }
        }
        Ok(found)
    }
}

/// A text that did not change, as one that did. Rust Intelligence compiles all edited texts at once,
/// and one that is as it was saved on its own for each question: seconds in a large crate, for every
/// file. An empty line at the end makes it one of the edited ones.
pub(super) fn as_edited(file: &Path, text: &str) -> String {
    let is_rust = file.extension().is_some_and(|it| it == "rs");
    let more = if is_rust && !text.is_empty() {
        "\n"
    } else {
        ""
    };
    format!("{text}{more}")
}

/// A validation session with `texts` open. The node serves one at a time: the one before has to
/// be closed.
pub(super) async fn open_texts<'t>(
    remote: SocketAddr,
    root: &Path,
    hint: Option<&Path>,
    budget: &ValidationBudget,
    what: &str,
    texts: impl Iterator<Item = (&'t Path, &'t str)>,
) -> Result<LspSession> {
    let mut session = budget
        .run(
            budget.session,
            &format!("opening {what} session"),
            LspSession::open_for_validation(remote, root, hint),
        )
        .await?;
    for (file, text) in texts {
        budget
            .run(
                budget.auxiliary,
                &format!("opening {what} text"),
                session.open_text(file, text),
            )
            .await?;
    }
    Ok(session)
}

pub(super) async fn close(session: LspSession, what: &str, budget: &ValidationBudget) {
    let _ = budget
        .run(
            Duration::from_millis(500),
            &format!("closing {what} session"),
            async {
                session.close().await;
                Ok(())
            },
        )
        .await;
}

/// A separate proposal is compared with the current checkout. For an already-written
/// proposal, only the committed blob is evidence of what preceded the edit: both local
/// disk and the node's pre-flight sync already contain the proposal (#1191).
pub(super) fn text(root: &Path, file: &Path, proposed: Option<&str>) -> Option<String> {
    let abs = if file.is_absolute() {
        file.to_path_buf()
    } else {
        root.join(file)
    };
    let current = std::fs::read_to_string(&abs).ok()?;
    if proposed != Some(current.as_str()) {
        return Some(current);
    }
    let rel = abs.strip_prefix(root).ok()?.to_str()?;
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .arg("show")
        .arg(format!("HEAD:./{rel}"))
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use prod_code_testkit::Workspace;

    #[test]
    fn validate_baseline_preserves_disk_for_a_separate_proposal() {
        let ws = Workspace::new(&[("a.rs", "committed")]);
        ws.write("a.rs", "before proposal");
        assert_eq!(
            text(&ws.root(), Path::new("a.rs"), Some("proposal")).as_deref(),
            Some("before proposal")
        );
        assert_eq!(
            text(&ws.root(), Path::new("a.rs"), None).as_deref(),
            Some("before proposal")
        );
    }

    #[test]
    fn validate_baseline_uses_head_even_when_proposal_is_staged() {
        let ws = Workspace::new(&[("nested/a.rs", "committed")]);
        ws.write("nested/a.rs", "proposal");
        assert!(
            std::process::Command::new("git")
                .arg("-C")
                .arg(ws.root())
                .args(["add", "."])
                .status()
                .unwrap()
                .success()
        );
        assert_eq!(
            text(&ws.root(), &ws.path("nested/a.rs"), Some("proposal")).as_deref(),
            Some("committed")
        );
        assert_eq!(
            text(&ws.path("nested"), Path::new("a.rs"), Some("proposal")).as_deref(),
            Some("committed")
        );
    }

    #[test]
    fn validate_baseline_never_uses_an_untracked_proposal_as_old_text() {
        let ws = Workspace::empty();
        ws.write("a.rs", "proposal");
        assert!(text(&ws.root(), Path::new("a.rs"), Some("proposal")).is_none());
    }
}
