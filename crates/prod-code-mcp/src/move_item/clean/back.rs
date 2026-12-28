/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the compiler said of the imports before the move. It tells of one that nobody uses, and not
//! since when.

use super::told::is_told;
use super::{Cleaner, Spare, Word};
use crate::move_item::check::Finding;
use crate::move_item::execute::{Job, Written};
use crate::move_item::spare::{Import, Need};
use crate::move_item::world::World;
use crate::signature::offset_of;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// How long the answer can take when nothing is written yet.
const PREVIEW: Duration = Duration::from_secs(30);

impl Cleaner<'_> {
    /// Asks the compiler about the files as they were, when it tells of an import now that nobody needed
    /// before either, as far as the sources say for sure.
    pub async fn look_back(&mut self, written: &Written, found: &[Finding], apply: bool) {
        let mut files = self.unsure(written, found);
        files.retain(|it| self.asked.insert(it.clone()));
        if files.is_empty() {
            return;
        }
        let job = self.job;
        let known = job.budget.known(job.remote, job.root, &files);
        let known = match apply {
            true => known.await,
            false => tokio::time::timeout(PREVIEW, known).await.ok().flatten(),
        };
        if let Some(known) = known {
            self.old.get_or_insert_default().extend(known);
        }
    }

    /// Whether the sources tell for sure that the import had a use before. A module that moves changes the
    /// ways of others to the same things, and these needed one of them.
    pub(super) fn is_sure(&self, was: Option<&[Need]>) -> bool {
        let is_module = self.job.plan.later.is_some();
        was.is_none_or(|it| !is_module && it.iter().any(Need::is_sure))
    }

    /// The old places of the files with such imports.
    fn unsure(&self, written: &Written, found: &[Finding]) -> Vec<PathBuf> {
        let (plan, before) = (self.job.plan, self.before());
        let after = self.world(&written.texts);
        let spare = self.spare(written, found, &before).into_iter();
        let own = spare.filter(|(file, all)| {
            all.values().any(|it| {
                let import = it.of(file);
                let is_carried = written.went_by.contains(&it.one.parts.join("::"));
                let was = || import.needs_before(plan, (&before, &after));
                it.word == Word::Unused && !is_carried && !self.is_sure(was().as_deref())
            })
        });
        own.map(|(file, _)| plan.was_at(&file).to_path_buf())
            .collect()
    }
}

impl Spare {
    pub(super) fn of<'s>(&'s self, file: &'s Path) -> Import<'s> {
        Import {
            file,
            module: &self.module,
            twin: self.twin,
            one: &self.one,
        }
    }
}

/// Whether the compiler has told of the import before the move, by what is `known` of that.
pub(super) fn was_told(
    import: &Import,
    job: &Job,
    known: &[Finding],
    worlds: (&World, &World),
) -> bool {
    let Some((place, one)) = import.old(job.plan, worlds) else {
        return false;
    };
    let (file, text) = (&place.file.owner.file, &place.file.text);
    known.iter().any(|it| {
        let at = || offset_of(text, it.line, it.column).unwrap_or(0);
        let is_here = it.code == "unused_imports" && it.file == *file && one.span.contains(&at());
        is_here && is_told(text, &one, &it.message)
    })
}
