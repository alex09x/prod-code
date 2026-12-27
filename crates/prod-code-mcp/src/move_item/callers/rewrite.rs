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
use crate::move_item::rust_syntax::{range, unwrapped};
use crate::move_item::world::{Found, Place, TYPE, Target, World};
use crate::move_module::rewrite_reference;
use ra_ap_syntax::AstNode;
use ra_ap_syntax::SyntaxKind::{MACRO_DEF, MACRO_RULES};
use std::cmp::Reverse;
use std::ops::Range;

impl Callers<'_> {
    /// The new path for code that has named the item by `one`. It goes on by the modules that lead to the
    /// new one as well, `a::inner::take` for `a::take`, or by the name of the new one where that is
    /// known: `b::take`. The `path` from the crate on is there for the rest.
    fn near(&self, after: &World, place: &Place, one: &Occurrence, path: &str) -> String {
        let (parts, _) = parts_of(path);
        let is_near = parts.first().is_some_and(|it| it == "crate");
        let Some(modules) = parts.get(1..parts.len() - 1).filter(|_| is_near) else {
            return path.to_string();
        };
        let name = [self.name.to_string()];
        let mut ways: Vec<(Vec<String>, bool)> = Vec::new();
        for end in (1..one.parts.len()).rev() {
            let above = &one.parts[..end];
            let found = after.follow_in_code(place, above, one.is_global, TYPE);
            if let [
                Found {
                    target: Target::Module(it),
                    ..
                },
            ] = found.as_slice()
                && it.krate() == place.krate()
                && let Some(rest) = modules.strip_prefix(it.module())
            {
                ways.push(([above, rest, &name].concat(), one.is_global));
            }
        }
        let last = modules.last().into_iter();
        ways.extend(last.map(|it| (vec![it.clone(), self.name.to_string()], false)));
        let is_right = |(parts, is_global): &(Vec<String>, bool)| {
            let found = after.follow_in_code(place, parts, *is_global, u8::MAX);
            let mine = self.mine(&found);
            let mut builds = self.ways(one);
            mine.len() == found.len() && builds.all(|it| self.is_there(after, place, &mine, it))
        };
        let near = ways.into_iter().find(is_right);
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
        let modules = self.modules(&self.before, owner);
        let after = self.after(texts);
        let now = self.modules(&after, owner);
        let mut found = self.occurrences(&modules, &text);
        found.retain(|it| !it.is_bare());
        found.sort_by_key(|it| Reverse(it.at));
        // `use a::{Kind::{self, One}};` leads there by both, and is one place.
        found.dedup_by(|it, known| it.role == Role::Import && it.at == known.at);
        let edition = owner.edition;
        let tree = unwrapped(&text, edition).tree;
        let rules = tree.syntax().descendants();
        let rules = rules.filter(|it| matches!(it.kind(), MACRO_RULES | MACRO_DEF));
        let rules: Vec<Range<usize>> = rules.map(|it| range(&it)).collect();
        let (mut out, mut is_closed) = (text.clone(), false);
        for mut one in found {
            // Nobody outside of a program calls its macros, or those whose paths are private.
            one.is_for_others &= self.led_others(&owner.identity, &one.parts);
            let Some(place) = now.get(one.scope) else {
                continue;
            };
            let is_kept = self.goes_on(&after, place, &one);
            let is_of_macro = text[..one.start].ends_with('$');
            let path = user.path.as_ref().filter(|it| {
                let (parts, is_global) = parts_of(it);
                // Whoever calls an exported macro has to be able to name what is in it, and nothing
                // of another crate can stand behind the `$`.
                let is_open = !one.is_for_others || self.is_open_to_all(&after);
                let is_by_sign = is_of_macro || one.is_in_rules || one.is_by_crate;
                let is_open = is_open && (!is_by_sign || it.starts_with("crate::"));
                is_open && self.leads(&after, place, (&parts, is_global))
            });
            if one.is_in_rules {
                if self.goes_on_by_place(&after, place, &one) {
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
            let is_for_all = || self.leads_others(&after, &owner.identity, &one.parts);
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
                out = rewrite_reference(&out, one.at, path, edition).unwrap_or(out);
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
            let is_shared = rules.iter().any(|it| it.contains(&one.at));
            let path = match is_shared {
                true => path.clone(),
                false => self.near(&after, place, &one, path),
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
