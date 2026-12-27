/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::*;
use prod_code_testkit::Workspace;

const CARGO: (&str, &str) = (
    "Cargo.toml",
    "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2024\"\n",
);

/// What `path` means in the module of `file`, or in the module `inner` in it.
fn leads(
    files: &[(&str, &str)],
    (file, inner): (&str, &str),
    path: &str,
    kinds: u8,
) -> Vec<String> {
    let ws = Workspace::new(&[&[CARGO], files].concat());
    let graph = Graph::load(&ws.root(), &ws.path("src/lib.rs")).unwrap();
    let world = World::new(&graph, BTreeMap::new(), &[]);
    let owner = graph.owners(&ws.path(file), None).unwrap().remove(0);
    let mut module = owner.module.segments.clone();
    module.extend(
        inner
            .split("::")
            .filter(|it| !it.is_empty())
            .map(String::from),
    );
    let place = world.places(&owner.identity, &module).remove(0);
    let is_global = path.starts_with("::");
    let parts = path.trim_start_matches("::").split("::");
    let parts: Vec<String> = parts.map(String::from).collect();
    let found = world.follow(&place, &parts, is_global, kinds).into_iter();
    let found = found.map(|it| {
        let key = it.target.key();
        let key = key.rsplit(' ').next().unwrap_or_default();
        let key = key.trim_end_matches("::");
        format!("{key}{}", it.conditions.concat())
    });
    found.collect()
}

#[test]
fn a_name_leads_to_its_declaration() {
    let files = [
        (
            "src/lib.rs",
            "mod a;\npub mod b;\npub use a::*;\nuse std::fmt;\nfn root() {}\npub mod prelude { pub use crate::{a::take, b::inner::*}; }\n",
        ),
        (
            "src/a.rs",
            "use super::*;\npub fn take() {}\nfn own() {}\npub(super) fn near() {}\npub enum Kind { One, Two(u8) }\npub use Kind::One;\n",
        ),
        (
            "src/b/mod.rs",
            "pub mod inner;\nuse crate::a::{self, Kind as Sort};\nuse inner::deep as low;\n#[cfg(unix)]\nuse std::io::Read;\n",
        ),
        (
            "src/b/inner.rs",
            "pub fn deep() {}\npub(crate) struct Unit;\nstruct Closed;\n",
        ),
    ];
    let at = |file: &str, path: &str, kinds: u8| leads(&files, (file, ""), path, kinds).join(" ");
    for (file, path, kinds, expected) in [
        ("src/lib.rs", "take", VALUE, "crate::a::take"),
        ("src/lib.rs", "a::own", VALUE, ""),
        ("src/a.rs", "own", VALUE, "crate::a::own"),
        ("src/a.rs", "root", VALUE, "crate::root"),
        ("src/a.rs", "fmt::Display", TYPE, "::std::fmt::Display"),
        ("src/a.rs", "prelude::deep", VALUE, "crate::b::inner::deep"),
        ("src/a.rs", "One", VALUE, "crate::a::Kind::One"),
        ("src/b/mod.rs", "a::near", VALUE, "crate::a::near"),
        ("src/lib.rs", "a::near", VALUE, "crate::a::near"),
        ("src/b/mod.rs", "Sort::Two", VALUE, "crate::a::Kind::Two"),
        ("src/b/mod.rs", "low", VALUE, "crate::b::inner::deep"),
        ("src/b/mod.rs", "low", TYPE, "::low"),
        (
            "src/b/mod.rs",
            "inner::Unit",
            VALUE,
            "crate::b::inner::Unit",
        ),
        ("src/b/mod.rs", "inner::Closed", TYPE, ""),
        ("src/b/mod.rs", "Read", TYPE, "::std::io::Read#[cfg(unix)]"),
        ("src/b/inner.rs", "super::Sort", TYPE, "crate::a::Kind"),
        ("src/b/inner.rs", "Sort", TYPE, "::Sort"),
        ("src/b/inner.rs", "::std::io", TYPE, "::std::io"),
        ("src/b/inner.rs", "crate::prelude", TYPE, "crate::prelude"),
    ] {
        assert_eq!(at(file, path, kinds), expected, "{path} in {file}");
    }
    let inner = leads(&files, ("src/lib.rs", "prelude"), "take", VALUE);
    assert_eq!(inner, ["crate::a::take"]);
}

/// `mod take; pub use take::take;`, and two modules that show each other by stars.
#[test]
fn imports_that_lead_to_each_other_come_to_an_end() {
    let files = [
        (
            "src/lib.rs",
            "mod take;\nmod a;\nmod b;\npub use take::take;\nuse nothing::nothing;\n",
        ),
        ("src/take.rs", "pub fn take() {}\n"),
        (
            "src/a.rs",
            "pub use crate::b::*;\npub use crate::b::c as d;\n",
        ),
        (
            "src/b.rs",
            "pub use crate::a::*;\npub use crate::a::d as c;\npub fn stay() {}\n",
        ),
    ];
    let at = |path: &str| leads(&files, ("src/lib.rs", ""), path, VALUE).join(" ");
    assert_eq!(at("take"), "crate::take::take");
    assert_eq!(at("nothing"), "::nothing::nothing");
    assert_eq!(at("a::stay"), "crate::b::stay");
    assert_eq!(at("a::d"), "");
    assert_eq!(at("a::other"), "");
}

/// In the edition of 2015 an import goes by the names of the crate, and the code by its module's.
#[test]
fn an_old_edition_has_two_ways_to_read_a_path() {
    let manifest = CARGO.1.replace("2024", "2015");
    let ws = Workspace::new(&[
        ("Cargo.toml", manifest.as_str()),
        ("src/lib.rs", "mod a;\npub use a::*;\n"),
        (
            "src/a.rs",
            "pub mod a { pub fn take() {} }\npub fn take() {}\n",
        ),
    ]);
    let graph = Graph::load(&ws.root(), &ws.path("src/lib.rs")).unwrap();
    let world = World::new(&graph, BTreeMap::new(), &[]);
    let owner = graph.owners(&ws.path("src/a.rs"), None).unwrap().remove(0);
    let place = world.top(&owner).unwrap();
    let key = |found: Vec<Found>| {
        found[0]
            .target
            .key()
            .rsplit(' ')
            .next()
            .unwrap()
            .to_string()
    };
    let parts = ["a", "take"].map(String::from);
    assert_eq!(
        key(world.follow(&place, &parts, false, VALUE)),
        "crate::a::take"
    );
    let in_code = world.follow_in_code(&place, &parts, false, VALUE);
    assert_eq!(key(in_code), "crate::a::a::take");
}

/// `pub use a::*;` shows other crates nothing that `a` has by a `pub(crate) use`.
#[test]
fn a_star_shows_no_more_than_the_module_does() {
    let ws = Workspace::new(&[
        CARGO,
        (
            "src/lib.rs",
            "pub mod a;\nmod c;\npub mod prelude { pub use crate::a::*; }\n",
        ),
        (
            "src/a.rs",
            "pub(crate) use crate::c::*;\npub fn stay() {}\n",
        ),
        ("src/c.rs", "pub fn take() {}\n"),
    ]);
    let graph = Graph::load(&ws.root(), &ws.path("src/lib.rs")).unwrap();
    let world = World::new(&graph, BTreeMap::new(), &[]);
    let owner = graph
        .owners(&ws.path("src/lib.rs"), None)
        .unwrap()
        .remove(0);
    let place = world
        .places(&owner.identity, &["prelude".to_string()])
        .remove(0);
    assert_eq!(world.shown(&place, "stay").len(), 1);
    assert_eq!(world.shown(&place, "take").len(), 0);
    assert_eq!(world.lookup(&place, "take", VALUE).len(), 1);
}
