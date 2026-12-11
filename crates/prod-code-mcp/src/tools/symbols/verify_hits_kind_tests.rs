/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A declaration of the same name and of another kind on a hit's row is not the hit (#2147):
//! a stale function hit is not answered with the struct that now stands where it was.

use super::{answered, function, hit, refused, verify_unqualified};
use crate::tools::symbols::sources::RemoteSources;
use std::path::PathBuf;

#[test]
fn a_declaration_of_another_kind_on_the_indexed_row_is_not_the_hit() {
    // A struct of the name stands at the function's old row and column; the function moved.
    let moved = "struct helper_b { x: u32 }\n\npub fn helper_b() {}\n";
    assert_eq!(function("lib.rs", moved, 1, 8), Ok(vec![(3, 8)]));
    assert_eq!(function("lib.rs", moved, 1, 1), Ok(vec![(3, 8)]));
    assert_eq!(
        answered("lib.rs", moved, "Struct", &[(1, 8)]),
        Ok(vec![(1, 8)])
    );
    // With the function gone the struct is still not it, nor is an enum a stale struct hit.
    assert!(refused(function("lib.rs", "struct helper_b;\n", 1, 8)));
    let other = answered("lib.rs", "enum helper_b { A }\n", "Struct", &[(1, 6)]);
    assert!(refused(other));
    // Other languages, by the word before the name.
    let py = "class helper_b:\n    pass\n\ndef helper_b():\n    pass\n";
    assert_eq!(function("a.py", py, 1, 7), Ok(vec![(4, 5)]));
    assert!(refused(function("a.ts", "class helper_b {}\n", 1, 7)));
    // A C function named like the struct it takes: a stale column goes to the function.
    let c = "int helper_b(const char *path, struct helper_b *buf);\n";
    assert_eq!(function("a.h", c, 1, 1), Ok(vec![(1, 5)]));
}

#[test]
fn a_getter_and_the_field_it_returns_do_not_trade_rows() {
    let text = "pub struct S {\n    pub helper_b: u32,\n}\nimpl S {\n    pub fn helper_b(&self) -> u32 { self.helper_b }\n}\n";
    let (field, method) = ((2, 9), (5, 12));
    for (kind, stale, current) in [("Method", field, method), ("Field", method, field)] {
        let moved = answered("lib.rs", text, kind, &[stale]);
        assert_eq!(moved, Ok(vec![current]), "{kind}");
        let kept = answered("lib.rs", text, kind, &[current]);
        assert_eq!(kept, Ok(vec![current]), "{kind}");
    }
}

#[test]
fn a_form_that_can_carry_the_kind_keeps_a_correct_position() {
    for (file, text, kind, at) in [
        (
            "lib.rs",
            "pub const fn helper_b() {}\n",
            "Function",
            (1, 14),
        ),
        (
            "lib.rs",
            "macro_rules! helper_b { () => {} }\n",
            "Function",
            (1, 14),
        ),
        ("lib.rs", "type helper_b = u32;\n", "Class", (1, 6)),
        ("lib.rs", "static helper_b: u32 = 1;\n", "Variable", (1, 8)),
        // Go lists a function type as a function, JavaScript a constructor function as a
        // class, and a `const` can hold a function.
        (
            "p.go",
            "package p\n\ntype helper_b func(int) int\n",
            "Function",
            (3, 6),
        ),
        ("a.js", "function helper_b() {}\n", "Class", (1, 10)),
        (
            "a.ts",
            "export const helper_b = () => 1;\n",
            "Function",
            (1, 14),
        ),
        (
            "a.py",
            "@property\ndef helper_b(self): pass\n",
            "Property",
            (2, 5),
        ),
        ("a.cpp", "enum class helper_b { A };\n", "Enum", (1, 12)),
    ] {
        assert_eq!(answered(file, text, kind, &[at]), Ok(vec![at]), "{text}");
    }
}

#[test]
fn a_hit_read_by_the_declaration_scan_keeps_its_kind() {
    // The scan calls a `const fn` a constant. Its hit for a dependency read from the build
    // node stays; an index does not list a local function so.
    let text = "pub const fn helper_b() {}\n";
    let missing = PathBuf::from("/nonexistent/prod-code-2147/dep.rs");
    let texts = RemoteSources::from([(missing.clone(), text.to_string())]);
    let kept =
        verify_unqualified("helper_b", vec![hit(&missing, "Constant", 1, 14)], &texts).unwrap();
    assert_eq!((kept[0].line, kept[0].col), (1, 14));
    assert!(refused(answered("lib.rs", text, "Constant", &[(1, 14)])));
}
