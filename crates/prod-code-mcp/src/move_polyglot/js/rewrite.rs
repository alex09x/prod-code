/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The new texts of the files that a move changes.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::ops::Range;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use super::follow::{Route, follow, show_again};
use super::markup::is_markup;
use super::module::Module;
use super::parallel::each;
use super::place::with_export;
use super::view::View;
use crate::move_polyglot::edits::text_in;
use crate::move_polyglot::specifiers::display;

/// The names that the classic runtime of JSX needs, though no code says them.
pub(super) const OF_MARKUP: [&str; 3] = ["React", "h", "Fragment"];

pub(super) struct Planner<'p> {
    pub root: &'p Path,
    pub route: &'p Route<'p>,
    pub before: &'p View<'p>,
    /// The old file.
    pub text: &'p str,
    /// What the old file has to export from now on.
    pub shown: Vec<String>,
    /// The modules that the old file imports only for what they do, when nothing else stays there.
    pub silent: Vec<String>,
    /// The places of what the new file needs a copy of, and whether nothing else needs that.
    pub along: Vec<(Range<usize>, bool)>,
    pub notes: Vec<String>,
    pub problems: Vec<String>,
}

impl<'p> Planner<'p> {
    pub fn new(root: &'p Path, route: &'p Route<'p>, before: &'p View<'p>, text: &'p str) -> Self {
        Self {
            root,
            route,
            before,
            text,
            shown: Vec::new(),
            silent: Vec::new(),
            along: Vec::new(),
            notes: Vec::new(),
            problems: Vec::new(),
        }
    }

    pub fn called(&self, file: &Path) -> String {
        display(self.root, file)
    }

    /// The files that have the item from the old file or could have it. The new texts of those that
    /// can follow go to `texts`.
    pub fn around(
        &mut self,
        scripts: &[PathBuf],
        texts: &mut BTreeMap<PathBuf, String>,
    ) -> Vec<PathBuf> {
        let route = self.route;
        // The words for the files of one folder.
        type Words = Rc<[Vec<String>; 2]>;
        let mut known: HashMap<&Path, Words> = HashMap::new();
        let others = scripts
            .iter()
            .filter(|it| *it != route.old && *it != route.new);
        let others = others.map(|file| {
            let words = |of: &Path| route.files.words_of(of, file);
            let words = known
                .entry(super::files::folder(file))
                .or_insert_with(|| Rc::new([route.old, route.new].map(words)));
            (file, words.clone())
        });
        let others: Vec<(&PathBuf, Words)> = others.collect();
        // The words of one folder are often those of another one.
        let all: BTreeSet<&String> = others
            .iter()
            .flat_map(|(_, it)| it.iter().flatten())
            .collect();
        let files: Vec<&PathBuf> = others.iter().map(|(file, _)| *file).collect();
        let has_one = |file: &&PathBuf| {
            let text = text_in(file).ok()?;
            all.iter()
                .any(|it| text.contains(it.as_str()))
                .then_some(text)
        };
        let texts_with = each(&files, has_one);
        let has = |text: &str, words: &[String]| words.iter().any(|it| text.contains(it.as_str()));
        let near = others
            .iter()
            .zip(texts_with)
            .filter_map(|((file, words), text)| {
                let text = text.filter(|text| words.iter().any(|it| has(text, it)))?;
                Some((*file, words.clone(), text))
            });
        let near: Vec<(&PathBuf, Words, String)> = near.collect();
        let files: Vec<PathBuf> = near.iter().map(|(file, ..)| (*file).clone()).collect();
        self.before.read_modules(&files);
        let item = route.item.exported().unwrap_or(&route.item.name);
        let mut around = Vec::new();
        for (file, words, text) in near {
            let module = self.before.module(file);
            let is_around = match module.as_ref() {
                Ok(module) => self.has_to_do(file, module) || loads_modules(&text),
                // Its words are all that there is to go by.
                Err(_) => has(&text, &words[0]) && text.contains(item),
            };
            if !is_around {
                continue;
            }
            around.push(file.clone());
            // Only the default export has other names in other files.
            if item != "default" && !text.contains(item) {
                continue;
            }
            if let Ok(Some((text, notes))) = follow(&text, file, route) {
                let called = self.called(file);
                self.notes
                    .extend(notes.iter().map(|it| format!("{called}: {it}")));
                texts.insert(file.clone(), text);
            }
        }
        around
    }

    /// Whether `file` imports or shows something of the old file or the new one.
    fn has_to_do(&self, file: &Path, module: &Module) -> bool {
        let (route, files) = (self.route, self.route.files);
        let mut modules = module.clauses.iter().filter(|it| it.source.is_some());
        modules.any(|it| match files.find(file, &it.module) {
            Some(found) => found == route.old || found == route.new,
            None => files.can_be(file, &it.module, route.old),
        })
    }

    /// Lets the package that the item goes to show it, when files of other packages import it by the
    /// name of that one now.
    pub fn entries(&mut self, texts: &mut BTreeMap<PathBuf, String>) {
        let (route, files) = (self.route, self.route.files);
        let Some(name) = route.item.exported().filter(|it| *it != "default") else {
            return;
        };
        let after = View::after(self.before, texts.clone());
        let mut entries: BTreeMap<PathBuf, String> = BTreeMap::new();
        for file in texts
            .keys()
            .filter(|it| files.packages.is_apart(it, route.new))
        {
            let module = after.module(file);
            let clauses = module.as_ref().as_ref().map(|it| it.clauses.as_slice());
            for clause in clauses.unwrap_or_default() {
                let has_name = clause.entries.iter().any(|it| it.name == name);
                let entry = files.find(file, &clause.module).filter(|_| has_name);
                let is_entry = |it: &PathBuf| {
                    it != route.new
                        && !files.packages.is_apart(it, route.new)
                        && files.find_itself(file, &clause.module).is_none()
                        && !after.shown(it).names.contains_key(name)
                };
                if let Some(entry) = entry.filter(is_entry) {
                    entries.insert(entry, clause.module.clone());
                }
            }
        }
        for (entry, package) in entries {
            let like = self.way_of_writing(std::slice::from_ref(&entry));
            let path = files.name(&entry, route.new, &like, route.new);
            let called = self.called(&entry);
            self.notes.push(format!(
                "{called}: exports `{name}` from `{path}` for those who import `{package}`"
            ));
            let text = after.text(&entry);
            let text = with_export(&text, &entry, name, &path, route.item.is_type);
            texts.insert(entry, text);
        }
    }

    /// Adds a line for the item to the files that showed it by a star and no longer do.
    pub fn stars(&mut self, around: &[PathBuf], texts: &mut BTreeMap<PathBuf, String>) {
        let Some(name) = self.route.item.exported() else {
            return;
        };
        let after = View::after(self.before, texts.clone());
        for file in around.iter().filter(|it| !is_markup(it)) {
            let was = self.before.shown(file).names.get(name).copied();
            let is = after.shown(file).names.get(name).copied();
            let is_lost = matches!((was, is), (Some(_), None) | (Some(false), Some(true)));
            let again = is_lost.then(|| show_again(&after.text(file), file, self.route));
            if let Some(text) = again.flatten() {
                let called = self.called(file);
                self.notes.push(format!("{called}: exports `{name}` again"));
                texts.insert(file.clone(), text);
            }
        }
    }
}

/// Whether something in `text` can load a module at run time.
fn loads_modules(text: &str) -> bool {
    // `require`, `createRequire` and `proxyquire` too.
    ["import(", "quire", "rewire", "mock"]
        .iter()
        .any(|word| text.contains(word))
}
