/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The thing that a name leads to.

use super::Place;
use super::scopes::{Named, TYPE};

/// The thing that a name means.
#[derive(Clone)]
pub(in crate::move_item) enum Target {
    /// It is declared in a module of the checkout, as the item of that index.
    Item(Place, usize),
    /// A variant of an enum there.
    Variant(Place, usize, String),
    Module(Place),
    /// It is of another crate, `::std::fmt::Display`, or nobody here can tell.
    Other(String),
}

impl Target {
    /// The item in the checkout.
    pub fn item(&self) -> Option<&Named> {
        match self {
            Target::Item(place, index) | Target::Variant(place, index, _) => {
                Some(&place.scope().items[*index])
            }
            _ => None,
        }
    }

    /// The crate that has it, when that is one of the checkout.
    pub fn krate(&self) -> Option<&str> {
        match self {
            Target::Item(place, _) | Target::Variant(place, ..) | Target::Module(place) => {
                Some(place.krate())
            }
            Target::Other(_) => None,
        }
    }

    /// Whether the other one is the same. Of several macros with one name in a module it is that which
    /// stands before the code.
    pub fn is(&self, other: &Self) -> bool {
        let place = |it: &Self| {
            let item = it.item().filter(|it| it.is_by_order());
            item.map(|it| it.span.clone())
        };
        self.key() == other.key() && place(self) == place(other)
    }

    /// The same text for the same thing. That of a module ends in `::`, as an item beside it can have
    /// its name.
    pub fn key(&self) -> String {
        match self {
            Target::Item(place, index) => {
                let item = &place.scope().items[*index];
                let name = &item.name;
                match () {
                    // The root can have one of its own by that name.
                    () if item.is_exported() => format!("{} crate::{name}!", place.krate()),
                    // A module that the graph does not have yet.
                    () if item.is_module => {
                        format!("{} {}::{name}::", place.krate(), place.path())
                    }
                    () => format!("{} {}::{name}", place.krate(), place.path()),
                }
            }
            Target::Variant(place, index, variant) => {
                let name = &place.scope().items[*index].name;
                format!("{} {}::{name}::{variant}", place.krate(), place.path())
            }
            Target::Module(place) => format!("{} {}::", place.krate(), place.path()),
            Target::Other(path) => {
                let same = ["::core::", "::alloc::"].into_iter();
                let mut rest = same.filter_map(|it| path.strip_prefix(it));
                rest.next()
                    .map_or(path.clone(), |it| format!("::std::{it}"))
            }
        }
    }

    /// The same with the number of a macro of `macro_rules!` among those of its name in the module. Each
    /// of them hides the ones before it.
    pub fn numbered(&self) -> String {
        let (key, place) = (self.key(), self.item().filter(|it| it.is_by_order()));
        let (Some(own), Target::Item(home, index)) = (place, self) else {
            return key;
        };
        let above = home.scope().items[..*index].iter();
        let same = above.filter(|it| it.is_by_order() && it.name == own.name);
        match same.count() {
            0 => key,
            count => format!("{key}#{count}"),
        }
    }

    /// Whether it is a value and no type. Of another crate only the name tells, `MAX` or `Error`.
    pub fn is_plain_value(&self) -> bool {
        match self {
            Target::Item(..) => self.item().is_some_and(|it| it.kinds & TYPE == 0),
            Target::Variant(..) => true,
            Target::Module(_) => false,
            Target::Other(path) => {
                let name = path.rsplit("::").next().unwrap_or(path);
                !name.contains(char::is_lowercase)
            }
        }
    }

    /// Whether a name alone in a pattern means it. That of another crate tells it by its letters.
    pub fn is_constant(&self) -> bool {
        match self {
            Target::Item(..) => self.item().is_some_and(|it| it.is_constant),
            Target::Variant(..) => true,
            Target::Module(_) => false,
            Target::Other(path) => {
                let name = path.rsplit("::").next().unwrap_or(path);
                name.starts_with(char::is_uppercase)
            }
        }
    }
}

/// How a module has a name.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(in crate::move_item) enum By {
    /// It declares it.
    Own,
    /// By the import of this index.
    Import(usize),
    /// By the star of this index.
    Star(usize),
    /// By an import that the call of a macro writes.
    Call,
    /// Everybody in the crate has it: another crate, or a macro.
    Crate,
}

#[derive(Clone)]
pub(in crate::move_item) struct Found {
    pub target: Target,
    pub by: By,
    /// The conditions under which the name is there.
    pub conditions: Vec<String>,
}
