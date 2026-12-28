/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Writes the new path of an item at the places that name it by one.

use super::in_macros::without_spare;
use super::occurrences::Occurrence;
use super::{Callers, Texts, User, parts_of};
use crate::move_item::needs::Role;
use crate::move_item::ownership::Owner;
use crate::move_item::rust_syntax::{behind_docs, behind_remark, line_start, range, unwrapped};
use crate::move_item::world::{Found, Place, TYPE, Target, World};
use crate::move_module::rewrite_reference;
use ra_ap_syntax::SyntaxKind::{MACRO_DEF, MACRO_RULES};
use ra_ap_syntax::{AstNode, Edition, ast};
use std::cmp::Reverse;
use std::ops::Range;

/// `text` with `pub use c::take;` behind the import that has the place `at`, like that one.
fn with_import_beside(text: &str, at: usize, path: &str, edition: Edition) -> Option<String> {
    let tree = unwrapped(text, edition).tree;
    let mut imports = tree.syntax().descendants().filter_map(ast::Use::cast);
    let import = imports.find(|it| range(it.syntax()).contains(&at))?;
    let start = behind_docs(import.syntax());
    let head = &text[start..range(import.use_tree()?.syntax()).start];
    let line = line_start(text, start);
    let indent = &text[line..start];
    let indent = if indent.trim().is_empty() { indent } else { "" };
    let ending = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let end = behind_remark(text, range(import.syntax()).end);
    let mut out = text.to_string();
    out.insert_str(end, &format!("{ending}{indent}{head}{path};"));
    Some(out)
}

impl Callers<'_> {
    /// The new path for a place that has named the item by `one`.
    fn near(&self, after: &World, place: &Place, one: &Occurrence, path: &str) -> String {
        let is_import = one.role == Role::Import;
        if let Some(path) = self.by_its_star(after, place, one, path) {
            return path;
        }
        // The names of this module are not known in one that a function has.
        if one.is_inside {
            return path.to_string();
        }
        let is_right = |parts: &[String], is_global: bool| {
            let found = match is_import {
                true if one.is_shown => after.follow_for_all(place, parts, is_global),
                true => after.follow(place, parts, is_global, one.kinds),
                false => after.follow_in_code(place, parts, is_global, one.kinds),
            };
            let mine = self.mine(&found);
            let mut builds = self.ways(one);
            mine.len() == found.len() && builds.all(|it| self.is_there(after, place, &mine, it))
        };
        let was = (one.parts.as_slice(), one.is_global);
        self.nearest((after, place), was, (path, is_import), &is_right)
    }

    /// `math::cast` for `num::cast`, where the star of a block goes on bringing the first name.
    fn by_its_star(
        &self,
        after: &World,
        place: &Place,
        one: &Occurrence,
        path: &str,
    ) -> Option<String> {
        let (whole, is_global) = one.whole.as_ref()?;
        let star = &whole[..whole.len() - one.parts.len()];
        let (parts, _) = parts_of(path);
        let modules = after.follow(place, star, *is_global, TYPE);
        let own = modules.iter().find_map(|it| match &it.target {
            Target::Module(it) if it.krate() == place.krate() => Some(it.module()),
            _ => None,
        });
        let rest = match own.filter(|_| parts[0] == "crate") {
            Some(own) => parts[1..].strip_prefix(own)?,
            // `use shop::*;` in an example
            None => parts.strip_prefix(star)?,
        };
        let there = [star, rest].concat();
        let found = after.follow(place, &there, *is_global, u8::MAX);
        (rest.len() > 1 && !self.mine(&found).is_empty()).then(|| rest.join("::"))
    }

    /// The new path for one that was `parts`. It goes on by the modules that lead to the new one as well,
    /// `a::inner::take` for `a::take`, or by the name of the new one where that is known: `b::take`. The
    /// `path` from the crate on is there for the rest.
    pub(super) fn nearest(
        &self,
        (after, place): (&World, &Place),
        (was, is_global): (&[String], bool),
        (path, is_import): (&str, bool),
        is_right: &dyn Fn(&[String], bool) -> bool,
    ) -> String {
        let (parts, _) = parts_of(path);
        let is_near = parts.first().is_some_and(|it| it == "crate");
        let Some(modules) = parts.get(1..parts.len() - 1).filter(|_| is_near) else {
            return path.to_string();
        };
        let name = [self.name.to_string()];
        let mut ways: Vec<(Vec<String>, bool)> = Vec::new();
        // The code of `c` says `b::take` for `crate::c::b::take`, when it had the item from elsewhere.
        let own = place.module();
        let inner = modules.strip_prefix(own);
        let inner = inner.filter(|_| !own.is_empty() && !is_import);
        let inner = inner.filter(|_| !self.from[0].module.segments.starts_with(own));
        ways.extend(inner.map(|it| ([it, &name].concat(), false)));
        for end in (1..was.len()).rev() {
            let above = &was[..end];
            let found = match is_import {
                true => after.follow(place, above, is_global, TYPE),
                false => after.follow_in_code(place, above, is_global, TYPE),
            };
            if let [
                Found {
                    target: Target::Module(it),
                    ..
                },
            ] = found.as_slice()
                && it.krate() == place.krate()
                && let Some(rest) = modules.strip_prefix(it.module())
            {
                ways.push(([above, rest, &name].concat(), is_global));
            }
        }
        // `use b::take;` for `use a::take;`
        let is_word = matches!(was[0].as_str(), "crate" | "self" | "super");
        let last = modules
            .last()
            .filter(|_| !(is_import && (is_word || is_global)));
        ways.extend(last.map(|it| (vec![it.clone(), self.name.to_string()], false)));
        let near = ways
            .into_iter()
            .find(|(parts, is_global)| is_right(parts, *is_global));
        near.map_or(path.to_string(), |(parts, is_global)| {
            let start = if is_global { "::" } else { "" };
            format!("{start}{}", parts.join("::"))
        })
    }

    /// Writes the new path at the places that name the item in the old module, and with `is_last` at
    /// those too whose path no longer leads to it. True when the new module is closed to one of them.
    pub(super) fn rewrite(&self, user: &User, texts: &mut Texts, is_last: bool) -> bool {
        let owner = &user.owners[0];
        let text = self.text(texts, &user.file);
        let modules = self.modules_before(owner);
        let after = self.after(texts);
        let now = self.modules(&after, owner);
        let mut found = self.occurrences(&modules, &text);
        found.retain(|it| !it.is_bare());
        found.sort_by_key(|it| (Reverse(it.at), !it.is_by_crate));
        // `use a::{Kind::{self, One}};` leads there by both, and so does a macro in a function by its
        // tokens and as a part of that. Each is one place, and by `use $crate::a;` it needs the `$`.
        found.dedup_by(|it, known| it.at == known.at);
        let edition = owner.edition;
        let tree = unwrapped(&text, edition).tree;
        let rules = tree.syntax().descendants();
        let rules = rules.filter(|it| matches!(it.kind(), MACRO_RULES | MACRO_DEF));
        let rules = rules.map(|it| (range(&it), it.text().to_string().contains("#[macro_export")));
        let rules: Vec<(Range<usize>, bool)> = rules.collect();
        let krate = owner.module.krate.as_str();
        // `shop::a::take` in the program of the library `shop`, which has the module `a` as well
        let is_own = |it: &Owner| it.identity == owner.identity;
        let is_outer = |one: &Occurrence| {
            let is_other = !one.crates.is_empty() && !one.crates.contains(&owner.identity);
            is_other && self.to.iter().any(is_own)
        };
        let has_outer = found.iter().any(is_outer);
        let of_others = |all: &[Owner]| -> Vec<Owner> {
            let others = all.iter().filter(|it| has_outer && !is_own(it));
            others.cloned().collect()
        };
        let (from, to) = (of_others(self.from), of_others(self.to));
        let outer = Callers {
            from: &from,
            to: &to,
            before: World::new(self.graph, Default::default(), &[]),
            known: Default::default(),
            macros: Default::default(),
            ..*self
        };
        let outer_path = has_outer.then(|| outer.path_for(&user.owners)).flatten();
        let (mut out, mut is_closed) = (text.clone(), false);
        for mut one in found {
            let (by, path) = match is_outer(&one) {
                true => (&outer, &outer_path),
                false => (self, &user.path),
            };
            // `::shop::a::take` in a macro that other crates call goes on from the name of the crate.
            let mut around = rules.iter().filter(|(it, _)| it.contains(&one.at));
            let is_exported = around.clone().any(|(_, it)| *it);
            let is_shared = around.next().is_some();
            let is_by_name = is_exported && one.parts.len() > 1 && one.parts[0] == krate;
            one.is_for_others |= is_by_name;
            let for_others = match is_by_name {
                true => [&["crate".to_string()], &one.parts[1..]].concat(),
                false => one.parts.clone(),
            };
            // Nobody outside of a program calls its macros, or those whose paths are private.
            one.is_for_others &= by.led_others(&owner.identity, &for_others);
            let Some(place) = now.get(one.scope) else {
                continue;
            };
            // `::shop::a::take` where nobody knows `shop`
            let is_outside = one.crates.is_empty();
            let by_name = is_outside.then(|| by.path_from_outside(&after)).flatten();
            let library = self.to.iter().find(|it| it.kind == "lib");
            let is_shown_there = |library: &Owner| {
                let parts = [&["crate".to_string()], &one.parts[1..]].concat();
                is_outside && by.leads_others(&after, &library.identity, &parts)
            };
            let is_kept = library.is_some_and(is_shown_there) || by.goes_on(&after, place, &one);
            // `use crate::wrap;` goes on bringing the function, and whoever needs the module gets an
            // import of that. `pub use wrap;` has shown both to others.
            let is_double = one.is_shared && !is_kept;
            let leads = || after.follow(place, &one.parts, one.is_global, u8::MAX);
            if is_double && is_last && !leads().is_empty() {
                let was = modules.get(one.scope).filter(|_| one.is_shown);
                let shown = was.map(|it| self.before.follow_for_all(it, &one.parts, one.is_global));
                let was = by.was();
                let is_shown = shown
                    .iter()
                    .flatten()
                    .any(|it| was.contains(&it.target.key()));
                // It has the line from the round before.
                let there = after.lookup(place, self.name, TYPE);
                let is_there = !by.mine(&there).is_empty();
                let path = path.as_ref().filter(|_| is_shown && !is_there);
                if let Some(path) = path {
                    let path = by.near(&after, place, &one, path);
                    out = with_import_beside(&out, one.at, &path, edition).unwrap_or(out);
                }
                continue;
            }
            if is_double && !is_last {
                continue;
            }
            let is_of_macro = text[..one.start].ends_with('$');
            let by_crate = path.as_deref().and_then(|it| it.strip_prefix("crate"));
            let sign = if one.is_global { "::" } else { "" };
            let by_crate = by_crate.filter(|_| is_by_name && one.is_for_others);
            let by_crate = by_crate.map(|it| format!("{sign}{krate}{it}"));
            let path = by_crate.as_ref().or(by_name.as_ref()).or(path.as_ref());
            let path = path.filter(|it| {
                let (parts, is_global) = parts_of(it);
                // Whoever calls an exported macro has to be able to name what is in it, and nothing
                // of another crate can stand behind the `$`.
                let is_open = !one.is_for_others || by.is_open_to_all(&after);
                let is_by_sign = is_of_macro || one.is_in_rules || one.is_by_crate;
                let is_open = is_open && (!is_by_sign || it.starts_with("crate::"));
                is_open && by.leads(&after, place, (&parts, is_global))
            });
            if one.is_in_rules {
                if by.goes_on_by_place(&after, place, &one) {
                    continue;
                }
                match path {
                    Some(path) => {
                        out.replace_range(one.at..one.at + self.name.len(), &format!("${path}"))
                    }
                    None => is_closed = true,
                }
                continue;
            }
            let is_for_all = || by.leads_others(&after, &owner.identity, &for_others);
            let is_kept = is_kept && (!one.is_for_others || is_for_all());
            let Some(path) = path.filter(|_| !one.is_fixed) else {
                is_closed |= !is_kept;
                continue;
            };
            if is_kept || !(one.is_direct || is_last) {
                continue;
            }
            if one.is_by_crate {
                out.replace_range(one.start..one.at + self.name.len(), &format!("${path}"));
                continue;
            }
            if let Some(start) = one.statement {
                let end = out[start..]
                    .find(';')
                    .map_or(out.len(), |it| start + it + 1);
                let own = out[start..end].to_string();
                let line = crate::move_item::rust_syntax::line_start(&out, start);
                let indent: String = out[line..].chars().take_while(|it| *it == ' ').collect();
                if let Some(new) = rewrite_reference(&own, one.at - start, path, edition) {
                    let new = new.trim_end().replace('\n', &format!("\n{indent}"));
                    out.replace_range(start..end, &new);
                }
                continue;
            }
            if one.role == Role::Import {
                let path = by.near(&after, place, &one, path);
                out = rewrite_reference(&out, one.at, &path, edition).unwrap_or(out);
                continue;
            }
            let sign = match one.is_global {
                true => out[..one.start].trim_end(),
                false => "",
            };
            let start = match sign.strip_suffix("::") {
                Some(it) => it.len(),
                None => one.start,
            };
            // The code of a macro stands in all the modules that call it.
            let path = match is_shared {
                true => path.clone(),
                false => by.near(&after, place, &one, path),
            };
            let above = &path[..path.len() - self.name.len()];
            out.replace_range(start..one.at, above);
        }
        if out != text {
            let out = without_spare(&out, &text, edition);
            texts.insert(user.file.clone(), out);
        }
        is_closed
    }
}
