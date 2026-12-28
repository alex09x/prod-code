/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The modules of the crates in a checkout and what their names lead to, by the syntax trees of the
//! files as they are before a move or after it.

mod around;
mod bodies;
mod calls;
mod distinct;
mod inside;
mod macros;
mod named;
mod path;
mod resolve;
mod scopes;
mod solver;
mod target;

use super::ownership::{Graph, Owner};
pub(super) use bodies::Body;
pub(super) use macros::InMacro;
pub(super) use path::parts;
use ra_ap_syntax::Edition;
pub(super) use scopes::{
    Leaf, MACRO, Named, Scope, TYPE, Use, VALUE, attributes, conditions, is_condition, is_test,
    kinds, leaves, scopes,
};
use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::hash::{DefaultHasher, Hash, Hasher};
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::{Arc, OnceLock, PoisonError};
pub(super) use target::{By, Found, Target};

/// A number that stands for the text.
pub(super) fn sum(text: &str) -> u64 {
    let mut hasher = DefaultHasher::new();
    text.hash(&mut hasher);
    hasher.finish()
}

/// A source file as a part of one crate.
pub(super) struct File {
    pub owner: Owner,
    pub text: Arc<str>,
    pub edition: Edition,
    pub scopes: Vec<Scope>,
    /// What its macros write, by the places where these end.
    bodies: OnceLock<BTreeMap<usize, Body>>,
}

/// A module in one of the files.
#[derive(Clone)]
pub(super) struct Place {
    pub file: Arc<File>,
    index: usize,
}

impl Place {
    pub fn scope(&self) -> &Scope {
        &self.file.scopes[self.index]
    }

    /// All modules of its file, that of the file first.
    pub fn siblings(&self) -> Vec<Place> {
        let all = 0..self.file.scopes.len();
        let all = all.map(|index| Place {
            file: self.file.clone(),
            index,
        });
        all.collect()
    }

    pub fn module(&self) -> &[String] {
        &self.scope().module
    }

    pub fn krate(&self) -> &str {
        &self.file.owner.identity
    }

    pub fn is(&self, other: &Place) -> bool {
        self.krate() == other.krate()
            && self.file.owner.file == other.file.owner.file
            && self.module() == other.module()
            && self.index == other.index
    }

    /// Whether `item` of the module at `place` is what declares this one.
    fn is_declared_by(&self, place: &Place, item: &Named) -> bool {
        if self.file.owner.file == place.file.owner.file {
            return item.span.contains(&self.scope().span.start);
        }
        let declaration = self.file.owner.declaration.as_ref();
        declaration.is_some_and(|(file, it)| {
            *file == place.file.owner.file && it.span.end == item.span.end
        })
    }

    /// The number of the module in its file.
    pub fn index(&self) -> usize {
        self.index
    }

    /// `crate::a::b`
    pub fn path(&self) -> String {
        let parts = self.module().iter().map(String::as_str);
        let all: Vec<&str> = ["crate"].into_iter().chain(parts).collect();
        all.join("::")
    }

    /// A module of some other crate, which can use nothing but what is `pub`.
    fn outside(&self) -> Place {
        let mut owner = self.file.owner.clone();
        owner.identity = String::new();
        let file = File {
            owner,
            text: Arc::from(""),
            edition: self.file.edition,
            scopes: scopes("", &[], self.file.edition),
            bodies: OnceLock::new(),
        };
        Place {
            file: Arc::new(file),
            index: 0,
        }
    }

    /// The conditions under which the module is there.
    pub fn conditions(&self) -> &[String] {
        &self.scope().conditions
    }
}

/// The innermost of the modules around a place in their file.
pub(super) fn module_at(modules: &[Place], at: usize) -> Option<&Place> {
    let around = modules.iter();
    let around = around.filter(|it| it.scope().span.contains(&at));
    around.min_by_key(|it| it.scope().span.len())
}

/// A module that the move makes.
#[derive(Clone, Debug)]
pub(super) struct Added {
    pub owner: Owner,
    pub visibility: Option<String>,
    /// `#[cfg(unix)]` for its `mod x;`.
    pub conditions: Vec<String>,
}

type Files = BTreeMap<(PathBuf, String), Option<Arc<File>>>;

pub(super) struct World<'w> {
    graph: &'w Graph,
    /// The new texts of the files that the move changes.
    texts: BTreeMap<PathBuf, Arc<str>>,
    added: &'w [Added],
    /// These, parsed. The graph has the others.
    files: RefCell<Files>,
    /// The modules of a crate that others can name.
    open: RefCell<BTreeMap<String, Rc<BTreeSet<Vec<String>>>>>,
    /// What is known of the names in its modules.
    answers: RefCell<HashMap<solver::Question, Vec<Found>>>,
}

impl<'w> World<'w> {
    /// The crates of `graph` with the changed `texts` and the modules that are `added`.
    pub fn new(graph: &'w Graph, texts: BTreeMap<PathBuf, String>, added: &'w [Added]) -> Self {
        let texts = texts.into_iter().map(|(file, text)| (file, text.into()));
        Self {
            graph,
            texts: texts.collect(),
            added,
            files: RefCell::default(),
            open: RefCell::default(),
            answers: RefCell::default(),
        }
    }

    pub fn nodes(&self) -> impl Iterator<Item = &Owner> {
        let added = self.added.iter().map(|it| &it.owner);
        self.graph.nodes.iter().chain(added)
    }

    /// The modules that a file has.
    pub fn nodes_of<'f>(&'f self, file: &'f std::path::Path) -> impl Iterator<Item = &'f Owner> {
        let added = self.added.iter().map(|it| &it.owner);
        let added = added.filter(move |it| it.file == file);
        self.graph.of_file(file).chain(added)
    }

    /// The text of a file, without a look at its syntax.
    pub fn text(&self, file: &std::path::Path) -> Option<Arc<str>> {
        let own = self.texts.get(file).cloned();
        own.or_else(|| self.graph.disk.text(file))
    }

    /// The file of `owner`, which is a module of the file or in it.
    pub fn file(&self, owner: &Owner) -> Option<Arc<File>> {
        let key = (owner.file.clone(), owner.identity.clone());
        let is_whole = |it: &&Owner| it.scope.start == 0 && it.identity == owner.identity;
        let whole = self.graph.of_file(&owner.file).find(is_whole);
        if whole.is_some() && !self.texts.contains_key(&owner.file) {
            let files = || {
                self.graph
                    .files
                    .lock()
                    .unwrap_or_else(PoisonError::into_inner)
            };
            if let Some(known) = files().get(&key) {
                return known.clone();
            }
            let file = self.parsed(whole?);
            files().insert(key, file.clone());
            return file;
        }
        if let Some(known) = self.files.borrow().get(&key) {
            return known.clone();
        }
        let mut added = self.added.iter().map(|it| &it.owner);
        let whole = whole.or_else(|| added.find(|it| it.file == owner.file && is_whole(it)));
        let text = self.texts.get(&owner.file);
        let drafts = || {
            let drafts = self.graph.drafts.lock();
            drafts.unwrap_or_else(PoisonError::into_inner)
        };
        let draft = text.map(|it| (key.0.clone(), key.1.clone(), sum(it)));
        let known = draft.as_ref().and_then(|it| drafts().get(it).cloned());
        let file = match known {
            Some(known) => known,
            None => {
                let file = whole.and_then(|it| self.parsed(it));
                if let Some(draft) = draft {
                    drafts().insert(draft, file.clone());
                }
                file
            }
        };
        self.files.borrow_mut().insert(key, file.clone());
        file
    }

    fn parsed(&self, whole: &Owner) -> Option<Arc<File>> {
        let text = self.text(&whole.file)?;
        let mut scopes = scopes(&text, &whole.module.segments, whole.edition);
        self.graph.tell(&whole.identity, &mut scopes);
        Some(Arc::new(File {
            scopes,
            owner: whole.clone(),
            edition: whole.edition,
            text,
            bodies: OnceLock::new(),
        }))
    }

    /// The module of the crate `krate`, once for each file that it can be.
    pub fn places(&self, krate: &str, module: &[String]) -> Vec<Place> {
        let added = self.added.iter().map(|it| &it.owner);
        let added = added.filter(|it| it.identity == krate && it.module.segments == module);
        let nodes = self.graph.of_module(krate, module).chain(added);
        let mut found: Vec<Place> = Vec::new();
        for file in nodes.filter_map(|it| self.file(it)) {
            // `#[cfg(unix)] mod sys { .. }` can have one for the others beside it.
            let same = file.scopes.iter().enumerate();
            let same = same.filter(|(_, it)| it.module == module);
            for (index, _) in same {
                let file = file.clone();
                let place = Place { file, index };
                if !found.iter().any(|it| it.is(&place)) {
                    found.push(place);
                }
            }
        }
        found
    }

    /// The module at the top of the file of `owner`.
    pub fn top(&self, owner: &Owner) -> Option<Place> {
        let file = self.file(owner)?;
        Some(Place { file, index: 0 })
    }

    /// The libraries of the checkout by the names that the crate of `owner` has for them.
    fn crates_of(&self, owner: &Owner) -> Arc<BTreeMap<String, String>> {
        self.graph.libraries_of(owner)
    }
}

#[cfg(test)]
mod tests;
