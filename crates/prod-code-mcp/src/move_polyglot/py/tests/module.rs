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
use crate::move_polyglot::py::read::read;

fn module(text: &str) -> Module {
    read(text, Module::of)
}

#[test]
fn an_import_is_known_with_its_place() {
    let text = "from __future__ import annotations\nimport os, a.b as c, d.e\nfrom .. util.x import (\n    one,  # first\n    two as three,\n)\nfrom . import *\nif TYPE_CHECKING:\n    from t import T\nelse:\n    T = None\ntry:\n    import y\nexcept ImportError:\n    y = None\ndef f():\n    from z import g\n";
    let module = module(text);
    let told = module.imports.iter().map(|it| {
        let entries = it
            .entries
            .iter()
            .map(|it| format!("{}>{}", it.name, it.local));
        let entries: Vec<String> = entries.collect();
        let place = match it.place {
            Place::Guarded(_) => "Guarded".to_string(),
            place => format!("{place:?}"),
        };
        let star = if it.is_star { "*" } else { "" };
        format!("{place} {} {}{star}", it.written, entries.join(" "))
    });
    assert_eq!(
        told.collect::<Vec<_>>(),
        [
            "Top __future__ annotations>annotations",
            "Top  os>os a.b>c d.e>d",
            "Top ..util.x one>one two>three",
            "Top . *",
            "Types t T>T",
            "Guarded  y>y",
            "Inside z g>g",
        ]
    );
    assert!(module.has_late_types);
    assert_eq!(module.own.keys().collect::<Vec<_>>(), ["T", "f", "y"]);
    assert!(module.binds("three") && module.binds("d") && !module.binds("two"));
    assert!(!module.binds("g") && !module.has_errors);
}

#[test]
fn a_list_of_names_is_that_of_its_statement() {
    let listed = |text: &str| {
        let listed = module(text).listed?;
        let names: Vec<&str> = listed.names().collect();
        let is_tuple = listed.lists.first().is_some_and(|it| it.is_tuple);
        let is = |is: bool, sign: &str| if is { sign.to_string() } else { String::new() };
        Some(format!(
            "{}{}{}",
            names.join(","),
            is(is_tuple, "()"),
            is(listed.is_open, "?")
        ))
    };
    for (text, told) in [
        ("__all__ = [\"a\", 'b']\nx = [\"c\"]\n", Some("a,b")),
        ("__all__ = (\"a\",)\n", Some("a()")),
        ("__all__ = \"a\", \"b\"\nx = [\"c\"]\n", Some("a,b()?")),
        ("__all__ = other.__all__\nx = (\"c\", \"d\")\n", Some("?")),
        (
            "__all__ = [\"a\"] + other.__all__ + [\"b\"]\n",
            Some("a,b?"),
        ),
        (
            "__all__ = [\"a\", *more]\n__all__ += [\"b\"]\n",
            Some("a,b?"),
        ),
        ("__all__: list[str] = [\"a\"]\n", Some("a")),
        ("x = 1\n", None),
    ] {
        assert_eq!(listed(text).as_deref(), told, "{text}");
    }
}
