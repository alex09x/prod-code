/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The private fields of a struct that moves away from the code which uses them. The compiler tells
//! which those are, and the sources do so for the code of other builds.

mod meant;
mod members;
mod own;
mod stays;
mod used;

use super::check::Finding;
use super::execute::{Job, Written};
use super::ownership::Owner;
use super::rust_syntax::{parse, range};
use super::world::World;
pub(super) use meant::meant;
pub(super) use own::known as open_own;
use ra_ap_syntax::ast::{self, HasName, HasVisibility};
use ra_ap_syntax::{AstNode, Edition};
use std::collections::BTreeSet;
use used::{Struct, used};

/// The most files that the compiler is asked about because of a field.
const MOST_ASKED: usize = 100;

/// The names of fields, without `r#`, and the numbers of those without a name.
type Fields = BTreeSet<String>;

fn plain(name: &str) -> String {
    name.trim_start_matches("r#").to_string()
}

/// The private fields of the struct or union `item`, each with the place where its visibility goes.
fn private(item: &str, edition: Edition) -> Vec<(String, usize)> {
    let tree = parse(item, edition);
    let mut items = tree.syntax().children();
    let list = items.find_map(|it| match ast::Item::cast(it)? {
        ast::Item::Struct(it) => it.field_list(),
        ast::Item::Union(it) => it.record_field_list().map(ast::FieldList::RecordFieldList),
        _ => None,
    });
    match list {
        Some(ast::FieldList::RecordFieldList(list)) => {
            let fields = list.fields().filter(|it| it.visibility().is_none());
            let fields = fields.filter_map(|it| {
                let name = it.name()?;
                Some((plain(name.text()), range(name.syntax()).start))
            });
            fields.collect()
        }
        Some(ast::FieldList::TupleFieldList(list)) => {
            let fields = list.fields().enumerate();
            let fields = fields.filter(|(_, it)| it.visibility().is_none());
            let fields = fields
                .filter_map(|(at, it)| Some((at.to_string(), range(it.ty()?.syntax()).start)));
            fields.collect()
        }
        None => Vec::new(),
    }
}

/// The struct with this `visibility` in front of those `wanted` fields that are private.
fn with_visibility(item: &str, edition: Edition, wanted: &Fields, visibility: &str) -> String {
    let mut out = item.to_string();
    for (name, at) in private(item, edition).into_iter().rev() {
        if wanted.contains(&name) {
            out.insert_str(at, &format!("{visibility} "));
        }
    }
    out
}

/// The fields of the struct `name` that code in these findings cannot use.
fn closed(
    found: &[Finding],
    name: &str,
    private: &Fields,
    names_it: impl Fn(&Finding) -> bool,
) -> Fields {
    let mut wanted = Fields::new();
    for it in found.iter().filter(|it| it.is_error) {
        let is_it = |path: &str| {
            let path = path.split('<').next().unwrap_or_default();
            path.rsplit("::").next() == Some(name)
        };
        match it.code.as_str() {
            // "fields `size` and `count` of struct `disk::Shop` are private"
            "E0616" | "E0451" if it.message.starts_with("field") => {
                let Some((fields, of)) = it.message.split_once(" of ") else {
                    continue;
                };
                if !of.split('`').nth(1).is_some_and(is_it) {
                    continue;
                }
                wanted.extend(fields.split('`').skip(1).step_by(2).map(plain));
                // "field `size` and 3 more"
                if fields.contains("more") || fields.contains("other") {
                    wanted.extend(private.iter().cloned());
                }
            }
            // "cannot match against a tuple struct which contains private fields"
            "E0423" | "E0532" if it.message.contains("which contains private") && names_it(it) => {
                wanted.extend(private.iter().cloned());
            }
            // The constructor `Shop(1)` is as open as all fields together.
            "E0603" | "E0423"
                if it.message.contains("constructor")
                    && it.message.split('`').nth(1).is_some_and(is_it) =>
            {
                wanted.extend(private.iter().cloned());
            }
            _ => {}
        }
    }
    wanted
}

/// Lets others use the fields that the findings call private: those of the struct that has moved, and
/// those of others that the moved code uses. True when there were some.
pub(super) fn opened(job: &Job, written: &mut Written, found: &[Finding]) -> bool {
    let stays = stays::opened(job, written, found);
    let shown = stays::shown(job, written, found);
    of_moved(job, written, found) || stays || shown
}

/// The path that is written where the compiler has found something, `Shop` of `Shop::<u8>(1)`.
fn written_at(written: &Written, it: &Finding) -> Vec<String> {
    let on_disk = || std::fs::read_to_string(&it.file).unwrap_or_default();
    let text = written.texts.get(&it.file).cloned().unwrap_or_else(on_disk);
    let at = crate::signature::offset_of(&text, it.line, it.column).unwrap_or(text.len());
    let path = text[at..].split(['(', ' ', '\n', '<']).next();
    let path = path.unwrap_or_default().trim_end_matches("::");
    path.split("::").map(plain).collect()
}

fn of_moved(job: &Job, written: &mut Written, found: &[Finding]) -> bool {
    let private = private(&written.item, job.edition).into_iter();
    let private: Fields = private.map(|(name, _)| name).collect();
    let names_it = |it: &Finding| written_at(written, it).last() == Some(&job.name);
    let wanted = closed(found, &job.name, &private, names_it);
    let mut files: BTreeSet<String> = BTreeSet::new();
    for it in found.iter().filter(|it| it.is_error) {
        if matches!(
            it.code.as_str(),
            "E0616" | "E0451" | "E0603" | "E0423" | "E0532"
        ) {
            files.insert(job.called(&it.file));
        }
    }
    open(job, written, &wanted, files, "uses them")
}

/// The same for the fields that the sources tell of. The compiler does not see the code of other
/// builds, and has no word on them while it finds other errors. It is asked about the rest.
pub(super) fn open_known(job: &Job, written: &mut Written) {
    let private = private(&written.item, job.edition).into_iter();
    let private: Fields = private.map(|(name, _)| name).collect();
    if private.is_empty() {
        return;
    }
    let graph = &job.plan.graph;
    let world = World::new(graph, written.texts.clone(), &job.plan.added);
    let of = Struct {
        name: &job.name,
        private: &private,
        keys: super::callers::keys(&job.plan.to, &job.name, false),
    };
    let crates: BTreeSet<&str> = job
        .plan
        .from
        .iter()
        .map(|it| it.identity.as_str())
        .collect();
    let (mut wanted, mut files) = (Fields::new(), BTreeSet::new());
    let (mut guessed, mut others) = (Fields::new(), BTreeSet::new());
    let mut open = Vec::new();
    for owner in graph.nodes.iter().filter(|it| it.scope.start == 0) {
        if !crates.contains(owner.identity.as_str()) {
            continue;
        }
        let is_below = |of: &[Owner]| {
            let mut of = of.iter().filter(|it| it.identity == owner.identity);
            of.any(|it| owner.module.segments.starts_with(&it.module.segments))
        };
        // These can use what is private in the old module, and cannot use that of the new one.
        if !is_below(&job.plan.from) || is_below(&job.plan.to) {
            continue;
        }
        let Some(top) = world.top(owner) else {
            continue;
        };
        let own = used(&world, &top.siblings(), &of);
        if !own.fields.is_empty() {
            files.insert(job.called(&owner.file));
            wanted.extend(own.fields);
        }
        if !own.guessed.is_empty() {
            others.insert(job.called(&owner.file));
            guessed.extend(own.guessed);
        }
        if own.is_open {
            open.push(owner.file.clone());
        }
    }
    written.users.extend(open.into_iter().take(MOST_ASKED));
    self::open(job, written, &wanted, files, "uses them");
    let why = "has code for other builds that can use them";
    self::open(job, written, &guessed, others, why);
}

/// Writes the visibility in front of the `wanted` fields, which `files` use.
fn open(
    job: &Job,
    written: &mut Written,
    wanted: &Fields,
    files: BTreeSet<String>,
    why: &str,
) -> bool {
    let (old, new) = (&job.plan.from[0].module, &job.plan.to[0].module);
    let above = new.segments.split_last().map(|(_, it)| it);
    let visibility = match above == Some(old.segments.as_slice()) {
        true => "pub(super)",
        false => super::visibility::for_module(&new.segments, &old.segments),
    };
    let item = with_visibility(&written.item, job.edition, wanted, visibility);
    if !written.change_item(job.target, item) {
        return false;
    }
    let files: Vec<String> = files.into_iter().collect();
    written.notes.push(format!(
        "{}: private fields of `{}` are now `{visibility}`, as {} {why}",
        job.called(job.target),
        job.name,
        files.join(", ")
    ));
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields(names: &[&str]) -> Fields {
        names.iter().map(|it| it.to_string()).collect()
    }

    #[test]
    fn the_compiler_tells_which_fields_are_closed() {
        let found = [
            (
                "E0616",
                "field `size` of struct `disk::Shop` is private: private field",
            ),
            (
                "E0451",
                "fields `r#type` and `count` of struct `Shop<T>` are private: private field",
            ),
            (
                "E0616",
                "field `other` of struct `disk::Other` is private: private field",
            ),
            (
                "E0616",
                "field `1` of struct `disk::Shop` is private: private field",
            ),
        ];
        let found = found.map(|(code, message)| Finding {
            file: "src/a.rs".into(),
            line: 1,
            column: 1,
            code: code.into(),
            is_error: true,
            message: message.into(),
        });
        let wanted = closed(&found, "Shop", &fields(&["more"]), |_| false);
        assert_eq!(wanted, fields(&["1", "count", "size", "type"]));
    }

    #[test]
    fn a_visibility_goes_behind_the_attributes() {
        let item = "pub struct Shop {\n    /// Its host.\n    #[allow(dead_code)]\n    r#type: String,\n    \
                    secret: String,\n    pub open: u8,\n    #[cfg(unix)]\n    handle: i32,\n}\n";
        let changed = with_visibility(item, Edition::CURRENT, &fields(&["handle", "type"]), "pub");
        assert_eq!(
            changed,
            "pub struct Shop {\n    /// Its host.\n    #[allow(dead_code)]\n    pub r#type: String,\n    \
             secret: String,\n    pub open: u8,\n    #[cfg(unix)]\n    pub handle: i32,\n}\n"
        );
        let item = "struct Pair(#[allow(dead_code)] u32, u8, pub String);";
        let changed = with_visibility(item, Edition::CURRENT, &fields(&["0", "2"]), "pub(super)");
        assert_eq!(
            changed,
            "struct Pair(#[allow(dead_code)] pub(super) u32, u8, pub String);"
        );
        let item = "pub union Bits { a: u32, pub b: f32 }";
        let changed = with_visibility(item, Edition::CURRENT, &fields(&["a", "b"]), "pub");
        assert_eq!(changed, "pub union Bits { pub a: u32, pub b: f32 }");
    }
}
