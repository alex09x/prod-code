/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What the compiler says about a move, and what follows from it: imports that nobody needs any more
//! go, and a trait that the item needs for its methods comes.

use super::clean::Cleaner;
use super::execute::{Job, Written};
use super::needs::{with_lines, without_braces};
use super::ownership::features::PlainBuild;
use super::rust_syntax::{Condition, condition_of, parse};
use super::world::{conditions, is_condition, scopes};
use crate::diagnostics::{PLATFORM_EXCLUDED, says_no_crate};
use anyhow::Result;
use ra_ap_syntax::{AstNode, ast};
use std::path::{Path, PathBuf};
use std::time::Duration;

const UNCOMPILED: &str = "nothing that is compiled on this node has this code, which is for another \
                          platform or feature, or in no target";

/// How often the imports are cleaned up at most. Each time but the last one the compiler has a look.
const MOST_ROUNDS: usize = 4;

/// Something that the compiler has found in a file as the move leaves it.
#[derive(Clone, Debug)]
pub(super) struct Finding {
    pub file: PathBuf,
    pub line: u32,
    pub column: u32,
    pub code: String,
    pub is_error: bool,
    pub message: String,
}

impl Finding {
    fn told(&self, job: &Job) -> String {
        let first = self.message.lines().next().unwrap_or("");
        let code = match self.code.as_str() {
            "" => String::new(),
            code => format!(" [{code}]"),
        };
        let file = job.called(&self.file);
        format!("{first}{code} ({file}:{}:{})", self.line, self.column)
    }
}

#[derive(Default)]
pub(super) struct Checked {
    pub errors: Vec<String>,
    pub unchecked: Option<String>,
}

/// Checks what is `written`, and changes it where the answer tells how.
pub(super) async fn checked(job: &Job<'_>, written: &mut Written, apply: bool) -> Result<Checked> {
    tidied(job, written);
    let (mut found, mut unchecked) = compiled(job, written, apply).await?;
    let is_new = |it: &Finding| it.file == job.target && it.is_error;
    // "cannot find function `helper` in this scope": it is what the item has in tokens.
    let guesses = std::mem::take(&mut written.guesses);
    let lacking = guesses.into_iter().filter(|(name, ..)| {
        let sign = format!("`{name}`");
        let lacks = |it: &&Finding| is_new(it) && it.message.starts_with("cannot find");
        found
            .iter()
            .filter(lacks)
            .any(|it| it.message.contains(&sign))
    });
    let (lines, closed): (Vec<_>, Vec<_>) = lacking.map(|(_, line, it)| (line, it)).unzip();
    if !lines.is_empty() {
        super::opened::for_the_item(job, &closed, written);
        super::opened::seen(job, written);
        let known = written.texts.get(job.target).cloned().unwrap_or_default();
        let text = with_lines(&known, &lines, job.edition);
        written.texts.insert(job.target.to_path_buf(), text);
        (found, unchecked) = compiled(job, written, apply).await?;
    }
    // "no method named `read_to_string` found": a trait of the old file has it.
    let lacks_trait = |it: &Finding| matches!(it.code.as_str(), "E0599" | "E0277" | "E0407");
    if !written.traits.is_empty() && found.iter().any(|it| is_new(it) && lacks_trait(it)) {
        let lines = std::mem::take(&mut written.traits);
        let known = written.texts.get(job.target).cloned().unwrap_or_default();
        let text = with_lines(&known, &lines, job.edition);
        written.texts.insert(job.target.to_path_buf(), text);
        (found, unchecked) = compiled(job, written, apply).await?;
        let called = job.called(job.target);
        let notes = lines
            .iter()
            .map(|it| format!("{called}: carried `{}`", it.text));
        written.notes.extend(notes);
        let uses = lines
            .iter()
            .flat_map(|it| scopes(&it.text, &[], job.edition));
        let uses = uses.flat_map(|it| it.uses);
        written.went_by.extend(uses.map(|it| it.parts.join("::")));
    }
    // What the compiler tells of one use can hide another one.
    for _ in 0..3 {
        if !super::fields::opened(job, written, &found) {
            break;
        }
        super::opened::seen(job, written);
        (found, unchecked) = compiled(job, written, apply).await?;
    }
    if super::lints::kept(job, written, &found) {
        (found, unchecked) = compiled(job, written, apply).await?;
    }
    // An import that has gone or stands somewhere else can leave another one without a use.
    let mut cleaner = Cleaner::new(job);
    for _ in 0..MOST_ROUNDS {
        cleaner.look_back(written, &found, apply).await;
        let known = written.clone();
        let cleaned = cleaner.clean(written, &found);
        tidied(job, written);
        let had_errors = found.iter().any(|it| it.is_error);
        if !(cleaned.is_open || (cleaned.is_any && had_errors)) {
            break;
        }
        let mut again = compiled(job, written, apply).await;
        let is_restored = match &again {
            Ok((again, _)) => cleaner.restored(written, &found, again),
            Err(_) => false,
        };
        if is_restored {
            tidied(job, written);
            again = compiled(job, written, apply).await;
        }
        // What was there before has passed, with an import too many at the worst.
        match again {
            Ok((again, late)) if !is_worse((&found, &unchecked), (&again, &late)) => {
                (found, unchecked) = (again, late);
            }
            _ => {
                *written = known;
                break;
            }
        }
    }
    for file in written.texts.keys().filter(|it| !job.plan.is_checked(it)) {
        if file.extension().is_some_and(|it| it == "rs") {
            let called = job.called(file);
            let why = "its package is no part of the workspace";
            written
                .notes
                .push(format!("{called}: is not checked, as {why}"));
        }
    }
    let old = super::old_errors::with_old_errors(job, written, &mut found).await;
    for it in old {
        let called = job.called(job.file);
        let told = it.message.lines().next().unwrap_or_default();
        let note = format!(
            "{called}:{}: the item had this error before: {told}",
            it.line
        );
        written.notes.push(note);
    }
    written.problems.extend(taken(job, &found));
    if unchecked.is_none() {
        written.notes.extend(unseen(job, written));
        written.notes.extend(unseen_files(job, written));
    }
    let errors = found.iter().filter(|it| it.is_error);
    Ok(Checked {
        errors: errors.map(|it| it.told(job)).collect(),
        unchecked,
    })
}

/// Tells when the new module cannot have its name, as the one above it has something else called so:
/// `use std::path;` for a new `path.rs`.
fn taken(job: &Job, found: &[Finding]) -> Option<String> {
    let name = job.plan.added.first()?.owner.module.segments.last()?;
    let told = format!("the name `{name}` is defined multiple times");
    let is_it = |it: &&Finding| {
        let is_parent = job.plan.parents.iter().any(|one| one.file == it.file);
        is_parent && it.is_error && it.message.starts_with(&told)
    };
    let file = job.called(&found.iter().find(is_it)?.file);
    Some(format!(
        "{file} has something else called `{name}`, so it cannot have a module of that name: give the new \
         file another one"
    ))
}

/// Whether the second check of a move is less than the first one: it has more errors, or did not end
/// in time.
fn is_worse(
    (found, unchecked): (&[Finding], &Option<String>),
    (again, late): (&[Finding], &Option<String>),
) -> bool {
    let errors = |all: &[Finding]| all.iter().filter(|it| it.is_error).count();
    errors(again) > errors(found) || (late.is_some() && unchecked.is_none())
}

/// Writes `use a::One;` for `use a::{One};` where the other names of an import have gone. A file that
/// has lost all of its lines keeps their ends for the new ones.
fn tidied(job: &Job, written: &mut Written) {
    for (file, text) in &mut written.texts {
        if file.extension().is_some_and(|it| it == "rs") {
            let before = std::fs::read_to_string(job.plan.was_at(file)).unwrap_or_default();
            *text = without_braces(text, &before, job.edition);
            if before.contains("\r\n") && !text.contains("\r\n") {
                *text = text.replace('\n', "\r\n");
            }
        }
    }
}

async fn compiled(
    job: &Job<'_>,
    written: &Written,
    apply: bool,
) -> Result<(Vec<Finding>, Option<String>)> {
    let edits = job.plan.edits(job.root, &written.texts)?;
    let mut users = written.users.clone();
    users.extend(job.plan.roots(&written.texts));
    users.retain(|it| job.plan.is_checked(it) && !written.texts.contains_key(it));
    users.sort();
    users.dedup();
    let moved = job.plan.moved();
    let how = (users.as_slice(), moved.as_slice());
    let found = job.budget.validate(job.remote, job.root, &edits, how);
    let found = match apply {
        true => found.await.map(|found| (found, None)),
        false => super::budget::preview_validation(found, Duration::from_secs(30)).await,
    };
    match found {
        Err(error) if says_no_crate(&format!("{error:#}")) => {
            let why = why_unchecked(&format!("{error:#}"));
            Ok((Vec::new(), Some(why.unwrap_or(UNCOMPILED.to_string()))))
        }
        Ok((mut found, unchecked)) => {
            found.retain(|it| !is_unread(job, it));
            let is_left = is_for_others(job, written, &found);
            let mut told = found.iter().filter(|it| says_no_crate(&it.message));
            let why = told.find_map(|it| why_unchecked(&it.message));
            let why = why.unwrap_or(UNCOMPILED.to_string());
            found.retain(|it| !(is_left && it.file == job.target && says_no_crate(&it.message)));
            Ok((found, unchecked.or(is_left.then_some(why))))
        }
        Err(error) => Err(error),
    }
}

/// What the node says of a crate that it cannot compile: "the index has no data for `app` of app (core
/// does not compile)".
fn why_unchecked(error: &str) -> Option<String> {
    let start = error.find("he index has no data for ")?;
    let own = error.get(start.checked_sub(1)?..)?;
    let why = own.find(" (").filter(|it| !own[..*it].contains(". "))?;
    let end = why + own[why..].find(')')? + 1;
    let told = own[..end].replacen("The index", "the index", 1);
    Some(format!("{told}, and `prod-code check` shows its errors"))
}

/// The same for each file of a module that has moved.
fn unseen_files(job: &Job, written: &Written) -> Vec<String> {
    let moved = job.plan.moved().into_iter();
    let texts = moved.filter_map(|(new, _)| {
        let text = written.texts.get(&new)?;
        Some((new.clone(), text.clone()))
    });
    let notes = texts.filter_map(|(file, text)| {
        let whole = Written {
            item: format!("mod it {{\n{text}\n}}"),
            ..Written::default()
        };
        unseen_in(job, &whole, &file)
    });
    notes.collect()
}

/// Tells of the code of the item that a plain build leaves out, which the compiler has not seen.
fn unseen(job: &Job, written: &Written) -> Option<String> {
    unseen_in(job, written, job.target)
}

fn unseen_in(job: &Job, written: &Written, file: &Path) -> Option<String> {
    let tree = parse(&written.item, job.edition);
    let build = PlainBuild::of(&job.plan.to[0]);
    let is_unseen = |it: &String| {
        let condition = condition_of(std::slice::from_ref(it));
        let is_for_tests = condition == Condition::Atom("test".to_string());
        !is_for_tests && build.meets(&condition) != Some(true)
    };
    let nodes = tree.syntax().descendants();
    let attributes = nodes
        .filter_map(ast::Attr::cast)
        .map(|it| (it.syntax().parent(), it));
    let all = attributes.map(|(of, it)| {
        let is_whole = of.is_some_and(|it| it.parent().is_none_or(|it| it.parent().is_none()));
        (is_whole, it.syntax().text().to_string())
    });
    let all = all.filter(|(_, it)| is_condition(it) && is_unseen(it));
    let all: Vec<(bool, String)> = all.collect();
    let is_whole = all.iter().any(|it| it.0);
    let mut told: Vec<String> = Vec::new();
    for (_, it) in all.into_iter().filter(|it| it.0 == is_whole) {
        let it = format!("`{}`", it.split_whitespace().collect::<Vec<_>>().join(" "));
        if !told.contains(&it) {
            told.push(it);
        }
    }
    let what = match is_whole {
        true => format!("`{}` is", job.name),
        false => format!("a part of `{}` is", job.name),
    };
    (!told.is_empty()).then(|| {
        format!(
            "{}: {what} for {}, and the check has seen that only if the build of the node has it",
            job.called(file),
            told.join(" and ")
        )
    })
}

/// Whether nothing on this node compiles the old file, and the item is for the same builds in the new
/// one.
fn is_for_others(job: &Job, written: &Written, found: &[Finding]) -> bool {
    let is_out = |it: &Finding| it.file == job.file && it.code == PLATFORM_EXCLUDED;
    let added = job.plan.added.first();
    let own = scopes(&written.item, &[], job.edition);
    let own = own.iter().flat_map(|it| &it.items);
    let mut own = own.flat_map(|it| conditions(&it.attributes));
    found.iter().any(is_out)
        && (added.is_some_and(|it| !it.conditions.is_empty()) || own.next().is_some())
}

/// Whether the compiler only cannot open what a new file takes in with `include_str!`. The folder of
/// the file is not there yet, and no path leads through it.
fn is_unread(job: &Job, found: &Finding) -> bool {
    let is_new = found.file == job.target && job.target.parent().is_some_and(|it| !it.exists());
    let path = found.message.strip_prefix("couldn't read `");
    let path = path.and_then(|it| it.split('`').next()).filter(|_| is_new);
    path.is_some_and(|it| {
        let file = super::ownership::normalize(Path::new(it));
        let packages = job.target.ancestors().skip(1);
        let mut packages = packages.take_while(|it| it.starts_with(job.root));
        file.is_file() || packages.any(|it| it.join(&file).is_file())
    })
}
