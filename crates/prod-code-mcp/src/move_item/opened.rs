/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Items and modules that get `pub(crate)`, as code in another module needs them after a move.

use super::arrive::Shape;
use super::callers::{Callers, Followed};
use super::execute::{Job, Written};
use super::item::display;
use super::needs::Closed;
use super::ownership::Owner;
use super::rust_syntax::{Condition, behind_remark, condition_of, unwrapped};
use super::visibility::{self, for_module};
use super::world::{MACRO, Named, conditions};
use ra_ap_syntax::ast::{self, HasName};
use ra_ap_syntax::{AstNode, Edition};
use std::collections::{BTreeMap, BTreeSet};
use std::ops::Range;
use std::path::PathBuf;

type Texts = BTreeMap<PathBuf, String>;

/// Lets the new module have what is `closed` to it and what the moved item needs, and name the way
/// there.
pub(super) fn for_the_item(job: &Job, closed: &[Closed], written: &mut Written) {
    let (from, to) = (&job.plan.from[0], &job.plan.to[0]);
    let all: BTreeSet<&Closed> = closed.iter().collect();
    let modules = all.iter().filter(|it| !it.is_shown);
    let modules: BTreeSet<&Vec<String>> = modules.map(|it| &it.module).collect();
    for module in modules {
        let mut owner = from.clone();
        owner.module.segments = module.clone();
        let notes = way_to(job, &mut written.texts, &owner, &[to]);
        written.notes.extend(notes);
    }
    let why = format!("the item needs it in {}", job.called(job.target));
    open(job, (&all, &why, false), written);
}

/// Lets each of these modules have what is `closed` to it, and name the way there.
pub(super) fn for_users(job: &Job, closed: &[(Closed, Owner)], written: &mut Written) {
    for (it, user) in closed {
        let mut owner = user.clone();
        owner.module.segments = it.module.clone();
        let notes = way_to(job, &mut written.texts, &owner, &[user]);
        written.notes.extend(notes);
        let why = format!("`{}` uses it", user.module.absolute());
        let how = (&BTreeSet::from([it]), why.as_str(), Some(user));
        open_for(job, how, written);
    }
}

/// Lets all of the crate have what is `closed`. True when something of it was not open.
pub(super) fn opened_to_all(
    job: &Job,
    (closed, why): (&[Closed], &str),
    written: &mut Written,
) -> bool {
    open(job, (&closed.iter().collect(), why, true), written)
}

/// Opens these, `is_for_all` of the crate or for the new module alone.
fn open(
    job: &Job,
    (all, why, is_for_all): (&BTreeSet<&Closed>, &str, bool),
    written: &mut Written,
) -> bool {
    let user = (!is_for_all).then_some(&job.plan.to[0]);
    open_for(job, (all, why, user), written)
}

/// The same for the module of `user`, or for all of the crate.
fn open_for(
    job: &Job,
    (all, why, user): (&BTreeSet<&Closed>, &str, Option<&Owner>),
    written: &mut Written,
) -> bool {
    let is_for_all = user.is_none();
    let to = user.unwrap_or(&job.plan.to[0]);
    let mut own = job.plan.from.iter();
    let from = own.find(|it| it.identity == to.identity);
    let from = from.unwrap_or(&job.plan.from[0]);
    let mut has_any = false;
    for it in all {
        let world = job.plan.after(&written.texts);
        let there = world.places(&to.identity, &to.module.segments);
        if it.kinds == MACRO {
            for from in &job.plan.from {
                has_any |= shown(job, (from, it), written);
            }
            continue;
        }
        let word = match is_for_all {
            true => "pub(crate)",
            false => for_module(&it.module, &to.module.segments),
        };
        let mut spans: BTreeMap<PathBuf, Vec<Range<usize>>> = BTreeMap::new();
        for place in world.places(&from.identity, &it.module) {
            let items = place.scope().items.iter();
            let own = items.filter(|one| one.name == it.name && one.kinds & it.kinds != 0);
            let own = own.filter(|one| {
                let is_open = |to| world.is_open(one.visibility.as_deref(), &place, to);
                is_for_all || !there.iter().all(is_open)
            });
            // `pub(super) use unix::open;` shows it to the module above alone.
            let uses = place.scope().uses.iter().filter(|one| {
                let is_it = one.local.as_ref() == Some(&it.name) && one.visibility.is_some();
                let is_open = |to| world.is_open(one.visibility.as_deref(), &place, to);
                is_it && (is_for_all || !there.iter().all(is_open))
            });
            let own = own
                .map(|it| it.span.clone())
                .chain(uses.map(|it| it.span.clone()));
            let file = place.file.owner.file.clone();
            spans.entry(file).or_default().extend(own);
        }
        for (file, spans) in spans {
            let text = world.text(&file).unwrap_or_default();
            let (opened, is_any) = opened(&text, spans, (word, job.edition));
            if !is_any {
                continue;
            }
            has_any = true;
            written.opened.insert(it.name.clone());
            written.open_items.insert((*it).clone());
            let is_letter = |it: char| it.is_alphanumeric() || it == '_';
            let words = text.split(|it| !is_letter(it));
            // The one place is where it is declared.
            let is_alone = file == job.file && words.filter(|one| *one == it.name).count() == 1;
            let called = job.called(&file);
            let hint = match is_alone {
                true => format!(". Nothing else in {called} has the name: it can move too"),
                false => String::new(),
            };
            written.notes.push(format!(
                "{called}: `{}` is now `{word}`: {why}{hint}",
                it.name
            ));
            written.texts.insert(file, opened);
        }
    }
    has_any
}

/// Looks at the files that can have what is open now without a word of theirs: by a star over its module,
/// and by a call that went to another function of the name before.
pub(super) fn seen(job: &Job, written: &mut Written) {
    let (mut done, items) = (Followed::default(), written.open_items.clone());
    for it in &items {
        let mut owner = job.plan.from[0].clone();
        owner.module.segments = it.module.clone();
        // What moves with its module was in another one.
        let world = job.plan.after(&written.texts);
        let home = world.places(&owner.identity, &it.module).into_iter().next();
        let was = home.map(|at| job.plan.was_module(&at.file.owner.file, &it.module));
        let mut old = owner.clone();
        old.module.segments = was.unwrap_or_else(|| it.module.clone());
        let (from, to) = ([old], [owner]);
        let shape = Shape {
            kinds: it.kinds,
            ..Shape::default()
        };
        let callers = Callers {
            from: &from,
            to: &to,
            name: &it.name,
            ..super::whole::callers(job, (shape, &[]), None)
        };
        callers.clashes(it.kinds, &written.texts, &mut done, false);
    }
    let problems = done.problems.into_iter();
    let problems: Vec<String> = problems
        .filter(|it| !written.problems.contains(it))
        .collect();
    written.problems.extend(problems);
    let users = done.users.into_iter();
    let users: Vec<PathBuf> = users.filter(|it| !written.users.contains(it)).collect();
    written.users.extend(users);
    meant(job, written);
}

/// Tells of the files that see a function or a field now which is open to them, and had another one of
/// its name before: that of a trait, or of what is behind `Deref`.
fn meant(job: &Job, written: &mut Written) {
    let world = job.plan.after(&written.texts);
    let own = world
        .nodes()
        .filter(|it| it.scope.start == 0 && it.identity == job.plan.from[0].identity);
    let texts = own.filter_map(|it| Some((&it.file, world.text(&it.file)?, it.edition)));
    let texts: Vec<_> = texts.collect();
    let is_letter = |it: char| it.is_alphanumeric() || it == '_';
    let functions = written.open_functions.iter().map(|it| (it, true));
    let fields = written.open_fields.iter().map(|it| (it, false));
    let mut notes = Vec::new();
    for ((of, name), is_function) in functions.chain(fields) {
        let has_other = texts.iter().any(|(_, text, edition)| {
            let can_be = text.contains(&format!("for {of}"));
            can_be && has_other(text, *edition, (of, is_function.then_some(name)))
        });
        // `.len(`, and `.name` with nothing of the two behind it.
        let sign = format!(".{name}");
        let has_it = |text: &str| {
            let mut places = text
                .match_indices(&sign)
                .map(|(at, _)| &text[at + sign.len()..]);
            places.any(|it| !it.starts_with(is_letter) && it.starts_with('(') == is_function)
        };
        let is_other = |it: &PathBuf| it != job.file && it != job.target;
        let others = texts.iter().filter(|(it, ..)| has_other && is_other(it));
        for (file, _, _) in others.filter(|(_, text, _)| has_it(text)) {
            let does = if is_function { "calls" } else { "reads" };
            notes.push(format!(
                "{} {does} `{name}` too, and `{of}::{name}` is open to it now: see that this is still \
                 the one that it was",
                job.called(file)
            ));
        }
    }
    notes.retain(|it| !written.notes.contains(it));
    written.notes.extend(notes);
}

/// Whether a value of the type can have a `function` of the name from a trait, or anything from what is
/// behind `Deref`.
fn has_other(text: &str, edition: Edition, (of, function): (&str, Option<&String>)) -> bool {
    let tree = unwrapped(text, edition).tree;
    let last = |it: Option<ast::Type>| match it {
        Some(ast::Type::PathType(it)) => {
            let name = it.path().and_then(|it| it.segment()?.name_ref());
            name.map_or(String::new(), |it| it.text().to_string())
        }
        _ => String::new(),
    };
    let mut blocks = tree.syntax().descendants().filter_map(ast::Impl::cast);
    blocks.any(|it| {
        let items = it.assoc_item_list().into_iter();
        let mut items = items.flat_map(|it| it.assoc_items().collect::<Vec<_>>());
        let has_it = items.any(|it| match it {
            ast::AssocItem::Fn(it) => {
                let name = it.name();
                name.is_some_and(|it| function.is_some_and(|own| it.text() == own))
            }
            _ => false,
        });
        let by = last(it.trait_());
        !by.is_empty() && last(it.self_ty()) == of && (has_it || by == "Deref")
    })
}

/// Gives a macro of `macro_rules!` a path, with `pub(crate) use five;` below it.
fn shown(job: &Job, (from, it): (&Owner, &Closed), written: &mut Written) -> bool {
    let mut is_any = false;
    let world = job.plan.after(&written.texts);
    let places = world.places(&from.identity, &it.module);
    for place in places {
        let mut uses = place
            .scope()
            .uses
            .iter()
            .filter(|one| one.visibility.is_some());
        if uses.any(|one| one.parts.len() == 1 && one.parts[0] == it.name) {
            continue;
        }
        let items = place.scope().items.iter();
        let own = items.filter(|one| one.name == it.name && one.is_by_order());
        let own: Vec<&Named> = own.collect();
        let file = place.file.owner.file.clone();
        let mut text = world.text(&file).unwrap_or_default().to_string();
        let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
        let of = |it: &Named| {
            let own: Vec<String> = conditions(&it.attributes).cloned().collect();
            condition_of(&own)
        };
        for (at, one) in own.iter().enumerate().rev() {
            // A later one of the name takes its place, in the builds that have that.
            let later = own[at + 1..].iter();
            let later = later.fold(Condition::False, |all, it| all.or(&of(it)));
            let left = of(one).and(&later.not());
            if left.implies(&Condition::False) {
                continue;
            }
            // The one for some builds is there for these alone.
            let when = conditions(&one.attributes).map(|it| format!("{it}{ending}"));
            let when: String = match of(one).implies(&left) || !left.is_plain() {
                true => when.collect(),
                false => format!("#[cfg({left})]{ending}"),
            };
            let line = format!("{ending}{when}pub(crate) use {};", it.name);
            text.insert_str(behind_remark(&text, one.span.end), &line);
        }
        if own.is_empty() {
            continue;
        }
        is_any = true;
        written.opened.insert(it.name.clone());
        let why = match &job.plan.later {
            Some(_) => "other modules import the macro by that".to_string(),
            None => format!("the item calls the macro in {}", job.called(job.target)),
        };
        written.notes.push(format!(
            "{}: added `pub(crate) use {};`: {why}",
            job.called(&file),
            it.name
        ));
        written.texts.insert(file, text);
    }
    is_any
}

/// `text` with this visibility for the items at these places, and whether that has changed one.
fn opened(
    text: &str,
    mut spans: Vec<Range<usize>>,
    (word, edition): (&str, Edition),
) -> (String, bool) {
    let mut out = text.to_string();
    spans.sort_by_key(|it| it.start);
    let is_letter = |it: char| it.is_alphanumeric() || it == '_';
    for span in spans.into_iter().rev() {
        let own = &text[span.clone()];
        if own.chars().all(is_letter) {
            let at = made_at(text, span.start);
            out.insert_str(at, &format!("{word} "));
        } else if let Some(wider) = visibility::opened(own, word, edition) {
            out.replace_range(span, &wider);
        }
    }
    let is_any = out != text;
    (out, is_any)
}

/// Where the visibility of the name at `at` goes, which stands in what a macro gets:
/// `static ref ALL: Vec<u8> = ..;`.
fn made_at(text: &str, at: usize) -> usize {
    let mut head = text[..at].trim_end();
    for word in ["ref", "mut"] {
        head = head.strip_suffix(word).unwrap_or(head).trim_end();
    }
    let is_letter = |it: char| it.is_alphanumeric() || it == '_';
    head.trim_end_matches(is_letter).len()
}

/// Lets the modules of `users` name the one of `owner`: `mod x;` on the way there gets `pub(crate)`, or
/// `pub(super)`, where it is closed to one of them. A note for each.
pub(super) fn way_to(job: &Job, texts: &mut Texts, owner: &Owner, users: &[&Owner]) -> Vec<String> {
    let mut notes = Vec::new();
    let path = &owner.module.segments;
    let near: Vec<&&Owner> = users
        .iter()
        .filter(|it| it.identity == owner.identity)
        .collect();
    for end in 0..path.len() {
        let mut words = near
            .iter()
            .map(|it| for_module(&path[..end], &it.module.segments));
        let is_near = words.all(|it| it == "pub(super)");
        let word = if is_near { "pub(super)" } else { "pub(crate)" };
        let world = job.plan.after(texts);
        let places = near.iter().flat_map(|it| {
            let places = world.places(&it.identity, &it.module.segments).into_iter();
            places.filter(|place| place.file.owner.file == it.file)
        });
        let places: Vec<_> = places.collect();
        let mut edits: BTreeMap<PathBuf, Vec<Range<usize>>> = BTreeMap::new();
        for parent in world.places(&owner.identity, &path[..end]) {
            let modules = parent.scope().items.iter();
            let modules = modules.filter(|it| it.is_module && it.name == path[end]);
            let closed = modules.filter(|it| {
                let is_open = |from| world.is_open(it.visibility.as_deref(), &parent, from);
                !places.iter().all(is_open)
            });
            let spans = closed.map(|it| it.span.clone());
            let file = parent.file.owner.file.clone();
            edits.entry(file).or_default().extend(spans);
        }
        for (file, spans) in edits.into_iter().filter(|(_, it)| !it.is_empty()) {
            let text = world.text(&file).unwrap_or_default();
            let (text, is_any) = opened(&text, spans, (word, job.edition));
            if is_any {
                notes.push(format!(
                    "{}: `mod {}` is now `{word}`: code outside of it needs `{}`",
                    display(job.root, &file),
                    path[end],
                    owner.module.absolute()
                ));
                texts.insert(file, text);
            }
        }
    }
    notes
}
