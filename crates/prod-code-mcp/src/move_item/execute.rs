/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use anyhow::{Context, Result};
use ra_ap_syntax::Edition;
use std::collections::{BTreeMap, BTreeSet};
use std::net::SocketAddr;
use std::path::{Path, PathBuf};

use super::budget::{MoveBudget, document_symbols};
use super::item::{display, span_at};
use super::needs::{Closed, Line};
use super::types::{ModulePath, Move};
use super::{plan::ItemPlan, rust_syntax};

/// A move with all that is known about it before anything is written.
pub(super) struct Job<'j> {
    pub budget: &'j MoveBudget,
    pub remote: SocketAddr,
    pub root: &'j Path,
    pub file: &'j Path,
    pub target: &'j Path,
    pub plan: &'j ItemPlan,
    /// The text of the old file.
    pub source: &'j str,
    pub edition: Edition,
    pub name: String,
    /// The lines of the item, from its attributes and documentation on, and the one of its name.
    pub start: u32,
    pub line: u32,
    pub end: u32,
    /// Its uses, with the line and the column, as the analyzer lists them.
    pub refs: Vec<(PathBuf, u32, u32)>,
}

impl Job<'_> {
    pub fn called(&self, file: &Path) -> String {
        display(self.root, file)
    }

    /// The uses outside of the item, by their files. A place in the old file is the one that it has
    /// without the `gone` lines from the item on.
    pub fn refs_by_file(
        &self,
        refs: Vec<(PathBuf, u32, u32)>,
        gone: u32,
    ) -> BTreeMap<PathBuf, Vec<(u32, u32)>> {
        let mut by_file: BTreeMap<PathBuf, Vec<(u32, u32)>> = BTreeMap::new();
        for (path, line, column) in refs {
            let line = match line {
                _ if path != self.file => line,
                // A use inside of the item goes along with it.
                line if (self.start..=self.end).contains(&line) => continue,
                line if line > self.end => line - gone,
                line => line,
            };
            by_file.entry(path).or_default().push((line, column));
        }
        by_file
    }
}

/// What a move writes, before anybody has checked it.
#[derive(Clone, Default)]
pub(super) struct Written {
    pub texts: BTreeMap<PathBuf, String>,
    /// The item as it stands in its new place.
    pub item: String,
    pub notes: Vec<String>,
    /// Why the result is wrong, as far as the move itself knows.
    pub problems: Vec<String>,
    /// The files that have to be checked although they do not change.
    pub users: Vec<PathBuf>,
    pub unmatched: Vec<String>,
    /// The imports that can be of a trait which the item needs for its methods, and the paths of those
    /// that it went by in the old file. That can be done with them.
    pub traits: Vec<Line>,
    pub went_by: Vec<String>,
    /// The lint levels that carried imports had, by the paths of these.
    pub levels: Vec<(String, Vec<String>)>,
    /// The module that an inline one has become.
    pub module: Option<ModulePath>,
    pub created: Option<(String, String)>,
    /// The path that other crates go on having.
    pub others: Option<String>,
    /// How others have it, when that is not by its module.
    pub had_by: Option<String>,
    /// The macros that have to stand before the new module.
    pub macros: Vec<String>,
    /// The names of what has become `pub(crate)`, with its module, and with its type for a function.
    pub opened: BTreeSet<String>,
    pub open_items: BTreeSet<Closed>,
    pub open_functions: BTreeSet<(String, String)>,
    pub open_fields: BTreeSet<(String, String)>,
    /// Private things that the item can mean by a name, with the import for each.
    pub guesses: Vec<(String, Line, Closed)>,
}

impl Written {
    /// The lines of the item in its new place, from 1 on.
    pub fn lines_of_item(&self, target: &Path) -> std::ops::Range<u32> {
        let plain = |it: &str| it.replace('\r', "");
        let text = self.texts.get(target).map_or(String::new(), |it| plain(it));
        let item = plain(&self.item);
        let Some(at) = text.find(&item).filter(|_| !item.is_empty()) else {
            return 0..0;
        };
        let first = text[..at].matches('\n').count() as u32 + 1;
        first..first + item.lines().count() as u32
    }

    /// Writes `item` in the place of the one that has moved. True when that has changed something.
    pub fn change_item(&mut self, target: &Path, item: String) -> bool {
        let Some(text) = self.texts.get(target) else {
            return false;
        };
        let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let as_there = |it: &str| it.replace("\r\n", "\n").replace('\n', ending);
        let changed = text.replacen(&as_there(&self.item), &as_there(&item), 1);
        if item == self.item || *text == changed {
            return false;
        }
        self.texts.insert(target.to_path_buf(), changed);
        self.item = item;
        true
    }
}

/// Moves the declaration at `file:line:col` into `target`, rewriting the imports of every file
/// that uses it. Nothing is written unless `apply`, and not then if it does not compile.
#[allow(clippy::too_many_arguments)]
pub async fn move_item(
    remote: SocketAddr,
    root: &Path,
    file: &Path,
    line: u32,
    col: u32,
    target: &Path,
    apply: bool,
    force: bool,
) -> Result<Move> {
    anyhow::ensure!(
        file != target,
        "the item is already in {}",
        display(root, target)
    );
    let ext = file.extension().and_then(|s| s.to_str()).unwrap_or("");
    if ext != "rs" {
        return crate::move_polyglot::move_item(
            remote, root, file, line, col, target, apply, force,
        )
        .await;
    }
    let place = (file, line, col);
    move_within(
        MoveBudget::new(),
        remote,
        root,
        place,
        target,
        (apply, force),
    )
    .await
}

/// The same for a Rust item, in the time that the budget has.
pub(super) async fn move_within(
    budget: MoveBudget,
    remote: SocketAddr,
    root: &Path,
    (file, line, col): (&Path, u32, u32),
    target: &Path,
    (apply, force): (bool, bool),
) -> Result<Move> {
    let source_text = ItemPlan::source(root, file, target)?;
    let plan = ItemPlan::new(root, file, target, line, col, &source_text)?;
    let from_module = plan.from[0].module.clone();
    let to_module = plan.to[0].module.clone();
    anyhow::ensure!(
        from_module != to_module,
        "{} and {} are the same module",
        display(root, file),
        display(root, target)
    );
    let edition = plan.from[0].edition;
    let symbols = document_symbols(remote, root, file);
    let symbols = budget.run("reading document symbols", symbols).await?;
    let (name, decl_start, decl_end) = declaration(&symbols, &source_text, (line, col), edition)?;
    ensure_no_module_line(&source_text, &name, decl_start, decl_end)?;
    // A method goes to an `impl` of the same type (#196, #1084).
    let method_of = super::block::Old::around(&source_text, decl_start, &name, edition);
    rust_syntax::ensure_whole_lines(&source_text, decl_start, &name, edition)?;
    let mut job = Job {
        budget: &budget,
        remote,
        root,
        file,
        target,
        plan: &plan,
        source: &source_text,
        edition,
        start: rust_syntax::item_start(&source_text, decl_start, Some(&name), edition),
        line: decl_start,
        end: decl_end,
        name,
        refs: Vec::new(),
    };
    let is_new = plan.new_module_parent.is_some() || plan.target_text.trim().is_empty();
    let inline = match method_of.is_none() && is_new {
        true => super::inline::extracted(&job),
        false => None,
    };
    let mut written = match (inline, method_of) {
        (Some(written), _) => written,
        (None, method_of) => {
            // Ask before the text moves: afterwards the declaration is not where the analyzer left it.
            // It finds the other programs by the sources.
            let ask = || crate::signature::references_told(remote, root, file, line, col);
            let refs = budget.run_on_index("finding references", ask).await;
            job.refs = refs.with_context(|| {
                format!(
                    "cannot find the uses of `{}`; nothing was planned",
                    job.name
                )
            })?;
            match method_of {
                Some(of) => super::method::moved(&job, of).await?,
                None => super::whole::moved(&job).await?,
            }
        }
    };
    let checked = super::check::checked(&job, &mut written, apply).await?;
    let mut diagnostics: Vec<String> = Vec::new();
    for problem in written.problems {
        if !diagnostics.contains(&problem) {
            diagnostics.push(problem);
        }
    }
    // What the move itself knows tells more than what the compiler makes of it.
    let most = if diagnostics.is_empty() { 20 } else { 3 };
    let more = checked.errors.len().saturating_sub(most);
    diagnostics.extend(checked.errors.into_iter().take(most));
    if more > 0 {
        diagnostics.push(format!("and {more} more error(s) of the compiler"));
    }
    let new_path = match &written.module {
        Some(module) => module.absolute(),
        None if written.had_by.is_some() => String::new(),
        None => format!("{}::{}", to_module.absolute(), job.name),
    };
    let mut result = Move {
        symbol: job.name.clone(),
        root: root.to_path_buf(),
        from: display(root, file),
        from_module: from_module.absolute(),
        to: display(root, target),
        to_module: written.module.unwrap_or(to_module).absolute(),
        new_path,
        moved_lines: written.item.lines().count(),
        // A file that has the item from a module that still shows it was checked, and stays.
        rewritten: written
            .texts
            .into_iter()
            .filter(|(p, t)| !std::fs::read_to_string(p).is_ok_and(|it| it == *t))
            .map(|(p, t)| (p.to_string_lossy().into_owned(), t))
            .collect(),
        imports: written.notes,
        left_alone: Vec::new(),
        unmatched: written.unmatched,
        diagnostics,
        unchecked: checked.unchecked,
        applied: false,
        created: written.created,
        others: written.others,
        had_by: written.had_by,
    };
    if apply {
        result.write(force)?;
    }
    Ok(result)
}

/// Refuses a place that is not the name of an item: the index can be behind the file, and what stands
/// in the body or in the call of a macro is none.
pub(crate) fn ensure_named(
    root: &Path,
    file: &Path,
    (line, col): (u32, u32),
    symbol: &str,
) -> Result<()> {
    let name = symbol.rsplit("::").next().unwrap_or(symbol);
    let name = name.trim().trim_start_matches("r#");
    let text = rust_syntax::read(file)?;
    let edition = rust_syntax::edition(file);
    let there = rust_syntax::declaration_span_at(&text, (line, col), edition);
    let plain = |it: &str| it.trim_start_matches("r#") == name;
    let called = display(root, file);
    if matches!(&there, Some(((found, ..), true)) if plain(found)) {
        return Ok(());
    }
    let at = crate::signature::offset_of(&text, line, col);
    let at = at.filter(|at| crate::signature::names_at(&text, *at, name));
    if let Some(call) = at.and_then(|at| rust_syntax::call_at(&text, at, edition)) {
        anyhow::bail!(
            "`{name}` at {called}:{line} is made by `{call}! {{ .. }}`, and is no item that can move on \
             its own; nothing was written. Move the whole call by hand"
        );
    }
    match there {
        Some(((around, ..), false)) => {
            anyhow::ensure!(
                at.is_some(),
                "`{name}` is not at {called}:{line}:{col} any more; nothing was written. The index is \
                 behind the file, ask again in half a minute"
            );
            anyhow::bail!(
                "`{name}` at {called}:{line} stands inside of `{around}`, and is no item that can \
                 move on its own; nothing was written"
            )
        }
        _ => anyhow::bail!(
            "no item `{name}` is at {called}:{line}:{col}; nothing was written. The index can be behind \
             the file, ask again in half a minute"
        ),
    }
}

/// The name of the declaration at `line:col`, with its first line, without its attributes, and its
/// last one.
fn declaration(
    symbols: &serde_json::Value,
    text: &str,
    (line, col): (u32, u32),
    edition: Edition,
) -> Result<(String, u32, u32)> {
    // The outline is the analyzer's view of the file; the text is read from disk just now. When
    // the two disagree (an earlier move left the analyzer's positions behind) the syntax wins.
    let there = rust_syntax::declaration_span_at(text, (line, col), edition);
    let known = span_at(symbols, line).filter(|(name, start, _)| {
        rust_syntax::item_at(text, *start, Some(name), edition).is_some()
    });
    match there {
        Some((found, true)) => Ok(found),
        there => known
            .or_else(|| there.map(|(found, _)| found))
            .with_context(|| format!("no declaration at line {line}")),
    }
}

/// A `mod x;` line declares a module whose code is in its own file; cutting the line would move
/// nothing of it (#188).
fn ensure_no_module_line(text: &str, name: &str, start: u32, end: u32) -> Result<()> {
    let declaration = format!("mod {name};");
    let lines = text.lines().skip(start.saturating_sub(1) as usize);
    let mut lines = lines.take((end + 1).saturating_sub(start) as usize);
    anyhow::ensure!(
        !lines.any(|it| it.trim_end().ends_with(&declaration)),
        "`{name}` is a module with its own file; move the module with `code_move_module` \
         (`prod-code move-module <its file> --to <new file>`)"
    );
    Ok(())
}
