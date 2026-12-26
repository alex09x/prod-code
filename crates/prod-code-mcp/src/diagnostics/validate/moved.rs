/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Rust code that finds a file by its path, in a change that moves files: `mod x;`, `#[path]` and
//! the `include` macros.
//!
//! The check has the moved sources open at their new places and reads everything else from the
//! checkout, where nothing has moved yet. What a moved source takes in beside it is missing there,
//! so the text for the check says where it is now. And what leads to an old place still works
//! there, so it is looked for in the sources.

use ra_ap_syntax::{AstNode, AstToken, Edition, SourceFile, SyntaxToken, T, ast};
use std::collections::{BTreeSet, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::diagnostics::filter::recount;
use crate::diagnostics::reexport::display;
use crate::diagnostics::types::{DiagnosticsReport, DocDiagnostic};
use crate::move_item::ownership::normalize;
use crate::move_item::rust_syntax::declarations;
use crate::tools::symbols::nested_projects::source_files;

#[cfg(test)]
#[path = "moved_tests.rs"]
mod tests;

const INCLUDES: [&str; 3] = ["include", "include_str", "include_bytes"];

/// The checkout as it is once a change that moves files is written.
#[derive(Clone)]
pub(super) struct Moved {
    root: PathBuf,
    /// The proposed texts.
    texts: HashMap<PathBuf, String>,
    /// The new path of each file that moves, by the one that it has on disk.
    to: HashMap<PathBuf, PathBuf>,
}

/// A place in a source that leads to a file by its path.
struct Lead {
    at: usize,
    /// How the place says it.
    what: String,
    /// The paths that it can mean, from the folder of the source. The first with a file is it.
    paths: Vec<PathBuf>,
    /// The paths are from the folder of the package instead, by `env!("CARGO_MANIFEST_DIR")`.
    is_from_package: bool,
    /// Where the path stands in an `include` macro.
    argument: Option<Range<usize>>,
}

/// The folder of the package that `file` is in, also when that one is not there yet.
fn package_of(file: &Path) -> Option<&Path> {
    let mut folders = file.ancestors().skip(1);
    folders.find(|folder| folder.join("Cargo.toml").is_file())
}

/// `file` from `folder`, which has to be there, with slashes.
fn from_folder(folder: &Path, file: &Path) -> String {
    let (mut up, mut around) = (String::new(), folder);
    while !file.starts_with(around) {
        up.push_str("../");
        around = around.parent().unwrap_or(Path::new(""));
    }
    let below = file.strip_prefix(around).unwrap_or(file);
    let below: Vec<_> = below.iter().map(|part| part.to_string_lossy()).collect();
    format!("{up}{}", below.join("/"))
}

/// What the answer to a change that moves files says when [`places_left_behind`] has nothing.
pub(crate) const NOT_LOOKED_FOR: &str = "Code that finds an old place in another way than by \
     `mod`, `#[path]` or a path in an `include` macro was not looked for";

/// The places in the checkout at `root` that lead to a file which `moved` takes away, as they are
/// told in an error. `edits` are the proposed texts.
pub(crate) async fn places_left_behind(
    root: &Path,
    edits: &[(PathBuf, String)],
    moved: &[(PathBuf, PathBuf)],
) -> Vec<String> {
    let Some(moved) = Moved::new(root, edits, moved) else {
        return Vec::new();
    };
    let reports = tokio::task::spawn_blocking(move || moved.left_behind());
    let reports = reports.await.unwrap_or_default();
    let places = reports.iter().flat_map(|report| {
        let place = |item: &DocDiagnostic| {
            format!(
                "{} ({}:{}:{})",
                item.message, report.file, item.line, item.col
            )
        };
        report.items.iter().map(place)
    });
    places.collect()
}

/// The path in "couldn't read `src/forms/help.txt`: No such file or directory".
fn unread(message: &str, what: &str) -> Option<String> {
    let path = message.strip_prefix(what)?.strip_prefix(" `")?;
    Some(path.split_once('`')?.0.to_string())
}

fn stem(file: &Path) -> &str {
    let stem = file.file_stem().and_then(|stem| stem.to_str());
    stem.unwrap_or_default()
}

impl Moved {
    /// `None` for a change that moves no Rust code.
    pub(super) fn new(
        root: &Path,
        edits: &[(PathBuf, String)],
        moved: &[(PathBuf, PathBuf)],
    ) -> Option<Self> {
        let is_rust = |(to, _): &(PathBuf, PathBuf)| to.extension().is_some_and(|ext| ext == "rs");
        if !moved.iter().any(is_rust) {
            return None;
        }
        let real = root.canonicalize().unwrap_or_else(|_| root.to_path_buf());
        let whole = |file: &Path| match file.strip_prefix(root) {
            Ok(below) => real.join(below),
            Err(_) => real.join(file),
        };
        Some(Self {
            texts: edits
                .iter()
                .map(|(file, text)| (whole(file), text.clone()))
                .collect(),
            to: moved
                .iter()
                .map(|(to, from)| (whole(from), whole(to)))
                .collect(),
            root: real,
        })
    }

    /// The path of `file` as the maps have it.
    fn whole(&self, root: &Path, file: &Path) -> PathBuf {
        self.root.join(file.strip_prefix(root).unwrap_or(file))
    }

    fn is_new_place(&self, file: &Path) -> bool {
        self.to.values().any(|to| to == file)
    }

    fn is_there(&self, file: &Path) -> bool {
        self.texts.contains_key(file)
            || self.is_new_place(file)
            || (file.is_file() && !self.to.contains_key(file))
    }

    /// Where a file that the compiler calls `path` is, if code in `file` led to it. The compiler
    /// names it by its place on the node or below the Cargo workspace, which both have the folder
    /// of `file` in them, and behind that what the code says.
    fn asked(&self, file: &Path, path: &str) -> Option<PathBuf> {
        let folder = file.parent()?;
        let mut below = folder.strip_prefix(&self.root).ok()?.components();
        while let Some(name) = below.as_path().to_str().filter(|name| !name.is_empty()) {
            // The node separates by a slash, also when this machine does not.
            let name = name.replace(std::path::MAIN_SEPARATOR, "/");
            let parts = path.split_once(&format!("{name}/"));
            let parts = parts.filter(|(before, _)| before.is_empty() || before.ends_with('/'));
            if let Some((_, said)) = parts {
                return Some(normalize(&folder.join(said)));
            }
            below.next();
        }
        None
    }

    /// Where the file at `path` after the move is until then.
    fn before(&self, path: &Path) -> Option<PathBuf> {
        if let Some((from, _)) = self.to.iter().find(|(_, to)| *to == path) {
            return Some(from.clone());
        }
        let is_there = path.is_file() && !self.to.contains_key(path);
        is_there.then(|| path.to_path_buf())
    }

    /// The `text` of `file` for the check, when it takes in a file with an `include` macro that is
    /// not found from its new place yet. A path from the package leads to it, since none goes
    /// through a folder that is not there.
    pub(super) fn for_the_check(&self, root: &Path, file: &Path, text: &str) -> Option<String> {
        let file = self.whole(root, file);
        if !self.is_new_place(&file) {
            return None;
        }
        let (folder, package) = (file.parent()?, package_of(&file)?);
        let mut leads = Vec::new();
        includes(text, &mut leads);
        let mut out = text.to_string();
        for lead in leads.into_iter().rev() {
            let base = if lead.is_from_package {
                package
            } else {
                folder
            };
            let path = normalize(&base.join(&lead.paths[0]));
            let (Some(argument), Some(now)) = (lead.argument, self.before(&path)) else {
                continue;
            };
            // Sources are open at their new places.
            if self.texts.contains_key(&path) || (now == path && base.is_dir()) {
                continue;
            }
            let now = format!("/{}", from_folder(package, &now));
            out.replace_range(
                argument,
                &format!("concat!(env!(\"CARGO_MANIFEST_DIR\"), {now:?})"),
            );
        }
        (out != text).then_some(out)
    }

    /// The sources that stay where they are and that a moved one takes in by `#[path]` from a folder
    /// that is not there yet, with a line more. The compiler gets the open texts that differ from the
    /// file on disk, and finds those.
    pub(super) fn taken_in(&self) -> Vec<(PathBuf, String)> {
        let mut found = BTreeSet::new();
        for file in self.to.values() {
            let (Some(text), Some(folder)) = (self.texts.get(file), file.parent()) else {
                continue;
            };
            if folder.is_dir() {
                continue;
            }
            let leads = leads(text, stem(file)).into_iter();
            let paths = leads
                .filter(|lead| lead.argument.is_none())
                .flat_map(|lead| lead.paths);
            let paths = paths.map(|path| normalize(&folder.join(path)));
            found.extend(paths.filter(|path| {
                path.starts_with(&self.root)
                    && path.is_file()
                    && !self.to.contains_key(path)
                    && !self.texts.contains_key(path)
            }));
        }
        let texts = found.into_iter().map(|file| {
            let text = std::fs::read_to_string(&file).ok()?;
            Some((file, text + "\n"))
        });
        texts.flatten().collect()
    }

    /// Takes back that `file` cannot read what is there with it after the move. A file that two
    /// packages take in has the wrong folder in one of them.
    pub(super) fn set_aside_reads(&self, root: &Path, file: &Path, report: &mut DiagnosticsReport) {
        let file = self.whole(root, file);
        if !self.is_new_place(&file) {
            return;
        }
        let checked = self.texts.get(&file);
        let checked = checked.and_then(|text| self.for_the_check(root, &file, text));
        report.items.retain(|item| {
            let Some(path) = unread(&item.message, "couldn't read") else {
                return true;
            };
            let tail = path.match_indices('/').map(|(at, _)| &path[at..]);
            let is_told = |text: &String| {
                tail.clone()
                    .any(|tail| tail.len() > 1 && text.contains(&format!("{tail:?})")))
            };
            !checked.as_ref().is_some_and(is_told)
        });
        recount(report);
    }

    /// Why the compiler gave up at `file`, if it is for a source that is there after the move only:
    /// without the code of an `include!` or a `#[path]` it goes no further.
    pub(super) fn why_unchecked(
        &self,
        root: &Path,
        file: &Path,
        report: &DiagnosticsReport,
    ) -> Option<String> {
        let whole = self.whole(root, file);
        let mut items = report.items.iter().filter(|_| self.is_new_place(&whole));
        items.find_map(|item| {
            let path = unread(&item.message, "couldn't find file")?;
            let path = self
                .asked(&whole, &path)
                .filter(|path| self.is_there(path))?;
            Some(format!(
                "{} takes in {}, which is not found from its new place before the change is \
                 written, and the compiler checks nothing without it",
                display(root, file),
                display(&self.root, &path)
            ))
        })
    }

    /// The names in the paths of the moved files, from the folder on where they part from their new
    /// ones. Whoever leads to such a file has one of them.
    fn changed_names(&self) -> BTreeSet<&str> {
        let changed = self.to.iter().flat_map(|(from, to)| {
            let same = from.components().zip(to.components());
            let same = same.take_while(|(from, to)| from == to).count();
            let names = from.components().skip(same);
            names.map(|name| stem(Path::new(name.as_os_str())))
        });
        changed.collect()
    }

    /// The places in the checkout that lead to a file where it is no more, each as an error of its
    /// file. The compiler finds the file there as long as nothing is written.
    pub(super) fn left_behind(&self) -> Vec<DiagnosticsReport> {
        let names = self.changed_names();
        let leading = ["mod ", "include!", "include_str!", "include_bytes!"];
        let may_lead = |text: &str| {
            leading.iter().any(|word| text.contains(word))
                && names.iter().any(|name| text.contains(name))
        };
        let mut reports = Vec::new();
        for file in
            source_files(&self.root).filter(|file| file.extension().is_some_and(|e| e == "rs"))
        {
            let to = self.to.get(&file).unwrap_or(&file);
            let text = match self.texts.get(to) {
                Some(text) => text.clone(),
                None => std::fs::read_to_string(&file).unwrap_or_default(),
            };
            if !may_lead(&text) {
                continue;
            }
            let found = |folder: &Path, lead: &Lead, is_there: &dyn Fn(&Path) -> bool| {
                let mut paths = lead.paths.iter().map(|path| normalize(&folder.join(path)));
                paths.find(|path| is_there(path))
            };
            let base = |file: &Path, lead: &Lead| {
                let folder = match lead.is_from_package {
                    true => package_of(file),
                    false => file.parent(),
                };
                folder.map(Path::to_path_buf)
            };
            let both = leads(&text, stem(&file))
                .into_iter()
                .zip(leads(&text, stem(to)));
            let items = both.filter_map(|(was, is)| {
                let old = found(&base(&file, &was)?, &was, &|path| path.is_file())?;
                let new = self.to.get(&old)?;
                if found(&base(to, &is)?, &is, &|path| self.is_there(path)).is_some() {
                    return None;
                }
                let (line, col) = crate::signature::position_at(&text, was.at).ok()?;
                let (old, new) = (display(&self.root, &old), display(&self.root, new));
                Some(DocDiagnostic {
                    severity: "error".to_string(),
                    code: None,
                    message: format!("`{}` leads to {old}, which moves to {new}", was.what),
                    line,
                    col,
                    source: Some("prod-code".to_string()),
                    note: None,
                    end: None,
                })
            });
            let items: Vec<DocDiagnostic> = items.collect();
            if !items.is_empty() {
                reports.push(DiagnosticsReport {
                    file: display(&self.root, to),
                    errors: items.len(),
                    warnings: 0,
                    items,
                    preexisting: Vec::new(),
                    in_derive: Vec::new(),
                    auto_trait: Vec::new(),
                    hallucinations: Vec::new(),
                });
            }
        }
        reports
    }
}

/// Every place in `text`, the source of a file called `stem`, that leads to another file.
fn leads(text: &str, stem: &str) -> Vec<Lead> {
    let mut leads = Vec::new();
    modules(text, 0..text.len(), &mut Vec::new(), stem, &mut leads);
    includes(text, &mut leads);
    leads
}

/// The modules in `scope` that have a file of their own. `within` are the inline ones around it.
fn modules(
    text: &str,
    scope: Range<usize>,
    within: &mut Vec<String>,
    stem: &str,
    leads: &mut Vec<Lead>,
) {
    for module in declarations(text, scope, Edition::CURRENT) {
        let name = module
            .name
            .strip_prefix("r#")
            .unwrap_or(&module.name)
            .to_string();
        if let Some(scope) = module.inline {
            within.push(name);
            modules(text, scope, within, stem, leads);
            within.pop();
            continue;
        }
        // From the folder of a `mod.rs`, or from that of the module beside its file.
        let inner: PathBuf = within.iter().collect();
        let folders = [inner.clone(), Path::new(stem).join(&inner)];
        let what = text[module.span.clone()].trim().to_string();
        let mut lead = |what: String, paths| {
            leads.push(Lead {
                at: module.name_at,
                what,
                paths,
                is_from_package: false,
                argument: None,
            });
        };
        for path in module.path.iter().chain(&module.cfg_paths) {
            let paths = match within.is_empty() {
                true => vec![PathBuf::from(path)],
                false => folders.iter().map(|folder| folder.join(path)).collect(),
            };
            lead(format!("#[path = \"{path}\"] mod {name};"), paths);
        }
        if module.path.is_none() {
            let own = |folder: &PathBuf| {
                [
                    folder.join(format!("{name}.rs")),
                    folder.join(&name).join("mod.rs"),
                ]
            };
            let what = what.lines().last().unwrap_or_default().trim().to_string();
            lead(what, folders.iter().flat_map(own).collect());
        }
    }
}

fn string_of(token: &SyntaxToken) -> Option<String> {
    let literal = ast::String::cast(token.clone())?;
    literal.value().ok().map(|text| text.into_owned())
}

/// The path in `concat!(env!("CARGO_MANIFEST_DIR"), "/help.txt")`, and how many of the tokens it is.
fn path_from_package(tokens: &[SyntaxToken]) -> Option<(String, usize)> {
    const PACKAGE: [&str; 8] = [
        "concat",
        "!",
        "(",
        "env",
        "!",
        "(",
        "\"CARGO_MANIFEST_DIR\"",
        ")",
    ];
    let texts = tokens.iter().map(|token| token.text()).take(PACKAGE.len());
    if !texts.eq(PACKAGE) {
        return None;
    }
    let (mut path, mut at) = (String::new(), PACKAGE.len());
    while tokens.get(at)?.text() == "," {
        at += 1;
        // A comma can stand at the end.
        if let Some(part) = string_of(tokens.get(at)?) {
            path.push_str(&part);
            at += 1;
        }
    }
    let is_whole = tokens.get(at)?.text() == ")" && path.starts_with('/');
    is_whole.then(|| (path.trim_start_matches('/').to_string(), at + 1))
}

/// `include_str!("help.txt")`, also in the arguments of another macro.
fn includes(text: &str, leads: &mut Vec<Lead>) {
    let file = SourceFile::parse(text, Edition::CURRENT).tree();
    let tokens = file
        .syntax()
        .descendants_with_tokens()
        .filter_map(|part| part.into_token());
    let tokens: Vec<_> = tokens.filter(|token| !token.kind().is_trivia()).collect();
    for (at, part) in tokens.windows(4).enumerate() {
        let is_call = INCLUDES.contains(&part[0].text())
            && part[1].kind() == T![!]
            && matches!(part[2].kind(), T!['('] | T!['['] | T!['{']);
        if !is_call {
            continue;
        }
        let behind = &tokens[at + 3..];
        let plain = string_of(&part[3]).map(|path| (path, 1));
        let is_from_package = plain.is_none();
        let Some((path, count)) = plain.or_else(|| path_from_package(behind)) else {
            continue;
        };
        let argument = Range {
            start: behind[0].text_range().start().into(),
            end: usize::from(behind[count - 1].text_range().end()),
        };
        leads.push(Lead {
            at: part[0].text_range().start().into(),
            what: format!("{}!({})", part[0].text(), &text[argument.clone()]),
            paths: vec![PathBuf::from(path)],
            is_from_package,
            argument: Some(argument),
        });
    }
}
