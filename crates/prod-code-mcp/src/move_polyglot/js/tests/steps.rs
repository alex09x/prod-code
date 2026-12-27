/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What code needs while its file loads, and when something calls it.

use std::path::Path;

use crate::move_polyglot::js::read::read;
use crate::move_polyglot::js::steps::{Call, Chance, Need, steps};

/// Where `text` needs `take`: `load`, or the names of the functions, with a `?` behind one that is
/// not sure.
fn needed_by(text: &str) -> String {
    let found = read(text, Path::new("a.ts"), |source| {
        let steps = steps(source, true);
        let needs = |all: &[Need]| {
            let mut all = all.iter().filter(|it| it.name == "take");
            all.next()
                .map(|it| if it.chance == Chance::Sure { "" } else { "?" })
        };
        let at_load = steps.steps.iter().filter_map(|it| needs(&it.needs));
        let at_load = at_load.map(|it| format!("load{it}"));
        let called = steps.bodies.iter();
        let called = called.filter_map(|(name, it)| Some(format!("{name}{}", needs(it)?)));
        at_load.chain(called).collect::<Vec<_>>().join(" ")
    });
    found.unwrap()
}

#[test]
fn code_runs_at_once_or_with_a_name() {
    for (text, by) in [
        ("take;", "load"),
        ("const a = [take];", "load"),
        ("const a = () => take;", "a"),
        ("function a() { return () => take; }", ""),
        ("function a() { const b = () => take; return b(); }", "a"),
        ("const a = { b() { return { ...take }; } };", "a.b"),
        ("const a = { b: () => take } as const;", "a.b"),
        ("class A { static b() { take; } }", "A.b"),
        ("class A { b() { take; } }", ""),
        ("class A { b = take; }", "A"),
        ("class A { static b = take; }", "load"),
        (
            "class take { static b = take.c; static c = new take(); }",
            "",
        ),
        ("class take { static b = 1; } take.b;", "load"),
        ("class A { constructor() { take; } }", "A"),
        ("const A = class { b = take; };", "A"),
        ("class A { b = new A(take); }", "A"),
        ("(() => { take; })();", "load"),
        ("[1].map(() => take);", "load"),
        ("const a = create(() => take);", "load?"),
        ("const a = memo(() => take);", "load?"),
        ("export default function () { take; }", "default"),
        ("export default function a() { take; }", "a default"),
        ("export default { b: () => take };", "default.b"),
        ("export { take };", ""),
        ("type A = typeof take;", ""),
        ("@take class A {}", "load"),
        ("@dec class A { constructor(private a: take) {} }", "load"),
        (
            "@dec class A { constructor(private a: Array<take>) {} }",
            "",
        ),
        ("class A { constructor(private a: take) {} }", ""),
        ("class A { @dec b: take; }", "load"),
    ] {
        assert_eq!(needed_by(text), by, "{text}");
    }
}

#[test]
fn a_use_can_be_a_call_of_a_part() {
    let used = |text: &str| {
        let need = read(text, Path::new("a.js"), |source| {
            let steps = steps(source, false).steps;
            let mut needs = steps.into_iter().flat_map(|it| it.needs);
            needs.find(|it| it.name == "take").unwrap()
        });
        let need = need.unwrap();
        (need.part, need.call)
    };
    let part = |it: &str| Some(it.to_string());
    for (text, found) in [
        ("take;", (None, Call::No)),
        ("take();", (None, Call::Yes)),
        ("new take();", (None, Call::Yes)),
        ("take``;", (None, Call::Yes)),
        ("(take)();", (None, Call::Yes)),
        ("take.b;", (part("b"), Call::No)),
        ("take.b();", (part("b"), Call::Yes)),
        ("[1].map(take);", (None, Call::Yes)),
        ("const a = make(take);", (None, Call::Maybe(Chance::Good))),
        ("app.use(take.b);", (part("b"), Call::Maybe(Chance::Small))),
    ] {
        assert_eq!(used(text), found, "{text}");
    }
}

#[test]
fn the_first_use_can_lead_through_functions() {
    let first = |text: &str| {
        read(text, Path::new("a.js"), |it| {
            steps(it, false).first_use("take")
        })
    };
    for (text, index) in [
        ("const a = 1;\nconst b = () => take;\nb();\n", Some(2)),
        (
            "const a = () => b();\nconst b = () => take;\na();\n",
            Some(2),
        ),
        ("const a = () => a() + take;\na();\n", Some(1)),
        ("const a = () => take;\n", None),
        ("const a = { b: () => take };\na.b();\n", Some(1)),
        ("take;\n", Some(0)),
    ] {
        assert_eq!(first(text), Ok(index), "{text}");
    }
}
