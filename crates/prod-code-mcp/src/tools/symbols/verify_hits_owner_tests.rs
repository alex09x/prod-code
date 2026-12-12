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

#[test]
fn a_free_function_on_the_indexed_row_is_not_a_method_of_the_indexed_owner() {
    let text = "struct A;\n\nfn helper_b() {}\n\nimpl A {\n    fn helper_b() {}\n}\n";
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("lib.rs");
    std::fs::write(&path, text).unwrap();
    let kept = verify_unqualified(
        "helper_b",
        vec![method_of(&path, Some("A"), 3, 4)],
        &RemoteSources::new(),
    )
    .unwrap();
    assert_eq!((kept[0].line, kept[0].col), (6, 8));
    // With no method left, the stale hit is dropped instead of naming the free function.
    let free_only = "struct A;\n\nfn helper_b() {}\n";
    std::fs::write(&path, free_only).unwrap();
    let hits = vec![method_of(&path, Some("A"), 3, 4)];
    let error = verify_unqualified("helper_b", hits, &RemoteSources::new()).unwrap_err();
    assert!(error.to_string().contains(super::STALE));
}

#[test]
fn the_original_of_a_renamed_import_is_not_the_indexed_declaration() {
    let renamed = "use other::helper_b as renamed;\n";
    assert!(refused(function("lib.rs", renamed, 1, 8)));
    let moved = format!("{renamed}fn helper_b() {{}}\n");
    assert_eq!(function("lib.rs", &moved, 1, 8), Ok(vec![(2, 4)]));
}

#[test]
fn a_name_passed_as_an_argument_is_not_a_declaration() {
    let call = "function helper_a() { consume(helper_b); }\n";
    let col = call.find("helper_b").unwrap() as u32 + 1;
    assert!(refused(function("a.ts", call, 1, col)));
    let moved = format!("{call}function helper_b() {{}}\n");
    assert_eq!(function("a.ts", &moved, 1, col), Ok(vec![(2, 10)]));
}

#[test]
fn a_path_segment_of_a_use_is_not_an_import_of_the_name() {
    let path = "use helper_b::Other;\n";
    assert!(refused(function("lib.rs", path, 1, 5)));
    let moved = format!("{path}fn helper_b() {{}}\n");
    assert_eq!(function("lib.rs", &moved, 1, 5), Ok(vec![(2, 4)]));
    // What a use does introduce stays an import: the last segment, and a `self` group.
    for import in [
        "use other::helper_b;\n",
        "use other::helper_b::{self, Other};\n",
    ] {
        let col = import.find("helper_b").unwrap() as u32 + 1;
        assert_eq!(
            function("lib.rs", import, 1, col),
            Ok(vec![(1, col)]),
            "{import}"
        );
    }
}

#[test]
fn a_renamed_self_of_a_group_is_not_an_import_of_the_name() {
    let grouped = "use other::helper_b::{self as alias, Other};\n";
    assert!(refused(function("lib.rs", grouped, 1, 12)));
    let moved = format!("{grouped}fn helper_b() {{}}\n");
    assert_eq!(function("lib.rs", &moved, 1, 12), Ok(vec![(2, 4)]));
}

#[test]
fn a_method_in_a_class_with_a_multiline_header_is_kept() {
    let class = "class Derived extends\n  mixin(Base) {\n  helper_b() {}\n}\n";
    assert_eq!(
        super::answered("a.ts", class, "Method", &[(3, 3)]),
        Ok(vec![(3, 3)])
    );
}

#[test]
fn a_go_call_in_a_composite_literal_is_not_a_declaration() {
    let call = "func helper_a() []int { return []int{helper_b()} }\n";
    let col = call.find("helper_b").unwrap() as u32 + 1;
    assert!(refused(function("a.go", call, 1, col)));
    let moved = format!("{call}func helper_b() int {{ return 2 }}\n");
    assert_eq!(function("a.go", &moved, 1, col), Ok(vec![(2, 6)]));
    // A method of an interface is still a declaration.
    let iface = "type I interface {\n    helper_b()\n}\n";
    assert_eq!(
        super::answered("a.go", iface, "Method", &[(2, 5)]),
        Ok(vec![(2, 5)])
    );
}
