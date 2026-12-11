/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A hit's owner, a TypeScript call with type arguments, a key inside a comment and two
//! declarations on one row (#2147).

use super::{function, hit, refused, verify_unqualified};
use crate::tools::symbols::sources::RemoteSources;
use std::path::Path;

fn method_of(
    path: &Path,
    container: Option<&str>,
    line: u32,
    col: u32,
) -> crate::tools::symbols::types::SymbolHit {
    let mut method = hit(path, "Method", line, col);
    method.container = container.map(str::to_string);
    method
}

#[test]
fn a_method_of_another_owner_on_the_indexed_row_is_not_the_hit() {
    // `A::helper_b` moved down; `B::helper_b` now stands at its old row.
    let text = "struct A;\nstruct B;\nimpl B {\n    fn helper_b() {}\n}\nimpl A {\n    fn helper_b() {}\n}\n";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    std::fs::write(&path, text).unwrap();
    let answer = |container: Option<&str>| {
        let hits = vec![method_of(&path, container, 4, 8)];
        verify_unqualified("helper_b", hits, &RemoteSources::new()).unwrap()
    };
    let moved = answer(Some("A"));
    assert_eq!(moved.len(), 1);
    assert_eq!((moved[0].line, moved[0].col), (7, 8));
    assert_eq!(moved[0].container.as_deref(), Some("A"));
    // Where the owner matches, or the index names none, the row stays.
    assert_eq!(answer(Some("B"))[0].line, 4);
    assert_eq!(answer(None)[0].line, 4);
    // Generic arguments are not the owner of the indexed method.
    assert_eq!(answer(Some("A<B>"))[0].line, 7);
}

#[test]
fn a_call_with_type_arguments_is_not_a_declaration() {
    let call = "function helper_a() {\n  return helper_b<number>(1);\n}\n";
    assert!(refused(function("a.ts", call, 2, 10)));
    let moved = format!("{call}function helper_b<T>(x: T) {{}}\n");
    assert_eq!(function("a.ts", &moved, 2, 10), Ok(vec![(4, 10)]));
}

#[test]
fn a_key_inside_a_comment_is_not_a_declaration() {
    for comment in ["// \"helper_b\": 1\n", "/*\n  \"helper_b\": 1\n*/\n"] {
        let row = if comment.starts_with("//") { 1 } else { 2 };
        let result = super::answered("a.ts", comment, "Property", &[(row, 5)]);
        assert!(refused(result), "{comment}");
    }
}

#[test]
fn declarations_on_one_row_do_not_suppress_each_other() {
    let text = "struct S { helper_b: u32 } impl S { fn helper_b(&self) -> u32 { 0 } }\n";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    std::fs::write(&path, text).unwrap();
    let field_col = text.find("helper_b").unwrap() as u32 + 1;
    let method_col = text.rfind("helper_b").unwrap() as u32 + 1;
    let field = || hit(&path, "Field", 1, field_col);
    let stale = || hit(&path, "Method", 9, 1);
    for hits in [vec![field(), stale()], vec![stale(), field()]] {
        let kept = verify_unqualified("helper_b", hits, &RemoteSources::new()).unwrap();
        let mut at: Vec<_> = kept.iter().map(|h| (h.kind, h.line, h.col)).collect();
        at.sort();
        assert_eq!(at, vec![("Field", 1, field_col), ("Method", 1, method_col)]);
    }
}
