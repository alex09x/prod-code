/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Symbol and documentation edits over outlines written the way each server gives them.

use super::code::Code;
use super::outline::Outline;
use super::spans::{Snapshot, ordered, splice};
use super::symbol::SymbolEdit;
use serde_json::{Value, json};

/// An outline entry: its name, its kind, the text its range covers, which is in the source once,
/// and the entries inside it.
struct Entry(&'static str, u64, &'static str, Vec<Entry>);

fn position(source: &str, at: usize) -> Value {
    let start = source[..at].rfind('\n').map_or(0, |i| i + 1);
    json!({"line": source[..at].matches('\n').count(), "character": at - start})
}

fn answer(source: &str, entries: &[Entry]) -> Value {
    entries
        .iter()
        .map(|Entry(name, kind, text, children)| {
            let start = source
                .find(text)
                .expect("the entry's text is in the source");
            let name_at = start + text.find(name).unwrap_or(0);
            json!({
                "name": name, "kind": kind,
                "range": {
                    "start": position(source, start),
                    "end": position(source, start + text.len())
                },
                "selectionRange": {
                    "start": position(source, name_at),
                    "end": position(source, name_at + name.len())
                },
                "children": answer(source, children),
            })
        })
        .collect()
}

fn place_of(items: &Value, name: &str) -> Option<Value> {
    items.as_array()?.iter().find_map(|item| {
        if item["name"] == name {
            Some(item["selectionRange"]["start"].clone())
        } else {
            place_of(&item["children"], name)
        }
    })
}

fn try_edit(rel: &str, source: &str, entries: &[Entry], edit: Value) -> anyhow::Result<String> {
    let edit: SymbolEdit = serde_json::from_value(edit).unwrap();
    let snapshot = Snapshot::new(rel, source);
    let answer = answer(source, entries);
    let at = place_of(&answer, edit.symbol.rsplit(['.', ':']).next().unwrap()).unwrap();
    let one_based = |key: &str| at[key].as_u64().unwrap() as usize + 1;
    let outline = Outline::new(
        &snapshot,
        &answer,
        &edit.symbol,
        one_based("line"),
        one_based("character"),
    )?;
    let mut spans = edit.spans(&Code::new(rel, source)?, &outline)?;
    for span in &mut spans {
        span.text = snapshot.adapt(&span.text).into_owned();
    }
    splice(rel, source, &ordered(&snapshot, spans)?)
}

fn edited(rel: &str, source: &str, entries: &[Entry], edit: Value) -> String {
    try_edit(rel, source, entries, edit).unwrap()
}

const RUST: &str = "\
/// Doc.
// note
#[derive(
    Debug,
)]
pub struct Point {
    x: i32, // {
}

impl Point {
    #[inline]
    fn f(&self) -> &str where Self: Sized { \"}\" }
}
";

/// The Rust servers' ranges hold the comments and attributes.
fn rust() -> Vec<Entry> {
    vec![
        Entry(
            "Point",
            23,
            "/// Doc.\n// note\n#[derive(\n    Debug,\n)]\npub struct Point {\n    x: i32, // {\n}",
            vec![Entry("x", 8, "x: i32", vec![])],
        ),
        Entry(
            "impl Point",
            19,
            "impl Point {\n    #[inline]\n    fn f(&self) -> &str where Self: Sized { \"}\" }\n}",
            vec![Entry(
                "f",
                6,
                "#[inline]\n    fn f(&self) -> &str where Self: Sized { \"}\" }",
                vec![],
            )],
        ),
    ]
}

#[test]
fn a_body_is_replaced_and_what_stands_above_it_stays() {
    let text = "{\n  if true {\n    \"a\"\n  }\n}";
    let edit = json!({"op":"replace_body","symbol":"Point::f","text":text});
    let out = edited("a.rs", RUST, &rust(), edit);
    let body = "Sized {\n        if true {\n          \"a\"\n        }\n    }\n}\n";
    assert!(
        out.ends_with(&format!(
            "    #[inline]\n    fn f(&self) -> &str where Self: {body}"
        )),
        "{out}"
    );
    assert!(out.starts_with("/// Doc.\n// note\n#[derive("), "{out}");
}

#[test]
fn a_declaration_takes_its_comments_and_attributes_along() {
    let edit = |edit: Value| edited("a.rs", RUST, &rust(), edit);
    let out = edit(json!({"op":"delete","symbol":"Point"}));
    assert!(out.starts_with("impl Point {"), "{out}");
    let out = edit(json!({"op":"insert_before","symbol":"Point","text":"const A: u8 = 1;"}));
    let start = "const A: u8 = 1;\n\n/// Doc.\n// note\n";
    assert!(out.starts_with(start), "{out}");
    let out = edit(json!({"op":"replace","symbol":"Point","text":"pub struct Point;"}));
    let start = "/// Doc.\n// note\n#[derive(\n    Debug,\n)]\npub struct Point;\n\nimpl";
    assert!(out.starts_with(start), "{out}");
}

#[test]
fn rust_members_go_to_the_struct_and_to_its_own_impl() {
    let field = json!({"op":"add_field","symbol":"Point","text":"pub y: i32"});
    let out = edited("a.rs", RUST, &rust(), field);
    let fields = "    x: i32, // {\n    pub y: i32,\n}";
    assert!(out.contains(fields), "{out}");
    let method = json!({"op":"add_method","symbol":"Point","text":"fn g(&self) {}"});
    let out = edited("a.rs", RUST, &rust(), method.clone());
    assert!(out.ends_with("{ \"}\" }\n    fn g(&self) {}\n}\n"), "{out}");

    // Without an `impl` one is written after the type, except for a generic one.
    let alone = "struct Point { x: u8 }\n";
    let entry = [Entry("Point", 23, "struct Point { x: u8 }", vec![])];
    let out = edited("a.rs", alone, &entry, method.clone());
    let block = "impl Point {\n    fn g(&self) {}\n}\n";
    assert_eq!(out, format!("{alone}\n{block}"));
    let generic = [Entry("Point", 23, "struct Point<T>(T);", vec![])];
    assert!(try_edit("a.rs", "struct Point<T>(T);\n", &generic, method).is_err());
}

#[test]
fn a_go_type_gets_a_method_after_the_ones_it_has() {
    let source =
        "package a\n\ntype Box struct {\n\tV int\n}\n\nfunc (b Box) A() {}\n\nfunc other() {}\n";
    // gopls gives the type without its keyword.
    let entries = [
        Entry(
            "Box",
            23,
            "Box struct {\n\tV int\n}",
            vec![Entry("V", 8, "V int", vec![])],
        ),
        Entry("(Box).A", 6, "func (b Box) A() {}", vec![]),
        Entry("other", 12, "func other() {}", vec![]),
    ];
    let method = json!({"op":"add_method","symbol":"Box","text":"func (b *Box) B() {}"});
    let out = edited("a.go", source, &entries, method);
    let methods = "A() {}\nfunc (b *Box) B() {}\n\nfunc other";
    assert!(out.contains(methods), "{out}");
    let doc = json!({"op":"set_doc","symbol":"Box","text":"Box is one."});
    let out = edited("a.go", source, &entries, doc);
    let documented = "\n// Box is one.\ntype Box struct {";
    assert!(out.contains(documented), "{out}");
}

#[test]
fn a_go_directive_stays_below_new_documentation() {
    let source = "package a\n\n// Old.\n//\n//go:noinline\nfunc F() {}\n";
    let entries = [Entry("F", 12, "func F() {}", vec![])];
    let doc = json!({"op":"set_doc","symbol":"F","text":"F is new."});
    let out = edited("a.go", source, &entries, doc);
    let expected = "package a\n\n// F is new.\n//\n//go:noinline\nfunc F() {}\n";
    assert_eq!(out, expected);
}

const PYTHON: &str = "class Item:
    \"\"\"An item.\"\"\"

    name: dict = {
        1: \"a:b\",
    }

    def __init__(self):
        self.size = 1

    @deco(
        1,
    )
    def area(self, k: int = 2) -> int:
        \"\"\"Area.\"\"\"
        return k
";

/// Pyright gives a variable the range of its name, and lists what a method assigns to `self`.
fn python() -> Vec<Entry> {
    let area = "def area(self, k: int = 2) -> int:\n        \"\"\"Area.\"\"\"\n        return k";
    vec![Entry(
        "Item",
        5,
        &PYTHON[..PYTHON.len() - 1],
        vec![
            Entry("name", 13, "name", vec![]),
            Entry("size", 13, "size", vec![]),
            Entry("area", 6, area, vec![]),
        ],
    )]
}

#[test]
fn a_python_body_keeps_its_docstring_and_a_class_its_order() {
    let edit = |edit: Value| edited("a.py", PYTHON, &python(), edit);
    let out = edit(json!({"op":"replace_body","symbol":"Item.area","text":"return 0"}));
    let end = "-> int:\n        \"\"\"Area.\"\"\"\n        return 0\n";
    assert!(out.ends_with(end), "{out}");
    let text = "\"\"\"New.\"\"\"\nreturn 0";
    let out = edit(json!({"op":"replace_body","symbol":"Item.area","text":text}));
    let end = "-> int:\n        \"\"\"New.\"\"\"\n        return 0\n";
    assert!(out.ends_with(end), "{out}");

    let out = edit(json!({"op":"add_field","symbol":"Item","text":"kind: int = 0"}));
    let fields = "        1: \"a:b\",\n    }\n    kind: int = 0\n\n    def __init__";
    assert!(out.contains(fields), "{out}");

    let out = edit(json!({"op":"delete","symbol":"Item.area"}));
    assert!(out.ends_with("        self.size = 1\n\n"), "{out}");
}

#[test]
fn a_placeholder_suite_gives_way_to_the_first_member() {
    let source = "class A:\n    pass\n";
    let entries = [Entry("A", 5, "class A:\n    pass", vec![])];
    let method = json!({"op":"add_method","symbol":"A","text":"def f(self):\n  return 1"});
    let out = edited("a.py", source, &entries, method);
    assert_eq!(out, "class A:\n    def f(self):\n      return 1\n");
}

#[test]
fn typescript_members_docs_and_arrow_functions() {
    let source = "\
@Dec()
export class C {}

const f = (a: { b: number }) => {
  return a;
};
const g = (x: number) => x;
enum E { A, B }
";
    let entries = [
        Entry("C", 5, "@Dec()\nexport class C {}", vec![]),
        Entry(
            "f",
            12,
            "f = (a: { b: number }) => {\n  return a;\n}",
            vec![],
        ),
        Entry("g", 12, "g = (x: number) => x", vec![]),
        Entry("E", 10, "enum E { A, B }", vec![]),
    ];
    let edit = |edit: Value| edited("a.ts", source, &entries, edit);
    let out = edit(json!({"op":"add_member","symbol":"C","text":"n = 1;"}));
    let start = "@Dec()\nexport class C {\n  n = 1;\n}\n";
    assert!(out.starts_with(start), "{out}");
    let out = edit(json!({"op":"set_doc","symbol":"C","text":"One."}));
    assert!(out.starts_with("/** One. */\n@Dec()\nexport"), "{out}");
    let out = edit(json!({"op":"replace_body","symbol":"f","text":"return 1;"}));
    let body = "const f = (a: { b: number }) => {\n  return 1;\n};\n";
    assert!(out.contains(body), "{out}");
    let out = edit(json!({"op":"add_field","symbol":"E","text":"C"}));
    let members = "enum E { A, B,\n  C,\n}\n";
    assert!(out.contains(members), "{out}");
    for symbol in ["g", "C"] {
        let edit = json!({"op":"replace_body","symbol":symbol,"text":"return 1;"});
        assert!(
            try_edit("a.ts", source, &entries, edit).is_err(),
            "{symbol}"
        );
    }
}

/// The comma stood in front of the last value when that was a string, and the file did not parse.
#[test]
fn a_field_goes_behind_one_that_ends_with_a_string() {
    let new = |text: &str| json!({"op":"add_field","symbol":"Op","text":text});
    for (file, source, added, expected) in [
        (
            "a.ts",
            "enum Op { Add = '+', Sub = '-' }",
            "Mul = '*'",
            "enum Op { Add = '+', Sub = '-',\n  Mul = '*',\n}",
        ),
        (
            "a.ts",
            "enum Op {\n  Add = \"a // b\" // the first\n}",
            "Mul = '*'",
            "enum Op {\n  Add = \"a // b\", // the first\n  Mul = '*',\n}",
        ),
        (
            "a.ts",
            "enum Op { Add = '+', /* no more */ }",
            "Mul = '*'",
            "enum Op { Add = '+', /* no more */\n  Mul = '*',\n}",
        ),
        (
            "a.rs",
            "enum Op { Add = b'+', Sub = b'-' }",
            "Mul = b'*'",
            "enum Op { Add = b'+', Sub = b'-',\n    Mul = b'*',\n}",
        ),
    ] {
        let entries = [Entry("Op", 10, source, vec![])];
        assert_eq!(edited(file, source, &entries, new(added)), expected);
    }
}

#[test]
fn swift_java_and_cpp_members_and_docs() {
    let swift = "@objc(X)\nfinal class V {\n    var a = 1\n    func f() { }\n}\n";
    let entries = [Entry(
        "V",
        5,
        "@objc(X)\nfinal class V {\n    var a = 1\n    func f() { }\n}",
        vec![
            Entry("a", 7, "var a = 1", vec![]),
            Entry("f", 6, "func f() { }", vec![]),
        ],
    )];
    let field = json!({"op":"add_field","symbol":"V","text":"var b = 2"});
    let out = edited("a.swift", swift, &entries, field);
    let members = "    var a = 1\n    var b = 2\n    func f";
    assert!(out.contains(members), "{out}");

    let java = "/**\n * Old.\n */\n@Deprecated\nclass J {\n  int a;\n}\n";
    let entries = [Entry("J", 5, "class J {\n  int a;\n}", vec![])];
    let doc = json!({"op":"set_doc","symbol":"J","text":"New.\nMore."});
    let out = edited("J.java", java, &entries, doc);
    let start = "/**\n * New.\n * More.\n */\n@Deprecated\nclass J";
    assert!(out.starts_with(start), "{out}");

    let cpp = "template <class T>\nstruct S {\n    T a;\n};\n";
    let entries = [Entry("S", 23, "struct S {\n    T a;\n}", vec![])];
    let doc = json!({"op":"set_doc","symbol":"S","text":"S."});
    assert!(edited("a.cpp", cpp, &entries, doc).starts_with("/// S.\ntemplate"));
    let delete = json!({"op":"delete","symbol":"S"});
    assert_eq!(edited("a.cpp", cpp, &entries, delete), "");
}

#[test]
fn a_crlf_file_stays_crlf() {
    let source = "fn a() {\r\n    1;\r\n}\r\n";
    let entries = [Entry("a", 12, "fn a() {\r\n    1;\r\n}", vec![])];
    let edit = json!({"op":"insert_after","symbol":"a","text":"fn b() {\n    2;\n}"});
    let out = edited("a.rs", source, &entries, edit);
    let added = "\r\nfn b() {\r\n    2;\r\n}\r\n";
    assert_eq!(out, format!("{source}{added}"));
}

#[test]
fn a_declaration_inside_a_line_is_not_moved_around() {
    let source = "struct A { x: u8, y: u8 }\n";
    let entries = [Entry(
        "A",
        23,
        "struct A { x: u8, y: u8 }",
        vec![
            Entry("x", 8, "x: u8", vec![]),
            Entry("y", 8, "y: u8", vec![]),
        ],
    )];
    let delete = json!({"op":"delete","symbol":"A::x"});
    let error = try_edit("a.rs", source, &entries, delete).unwrap_err();
    assert!(error.to_string().contains("shares its line"), "{error}");
    let replace = json!({"op":"replace","symbol":"A::y","text":"z: u8"});
    let out = edited("a.rs", source, &entries, replace);
    assert_eq!(out, "struct A { x: u8, z: u8 }\n");
}
