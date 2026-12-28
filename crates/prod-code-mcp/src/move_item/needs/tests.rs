/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::names::{Role, names};
use ra_ap_syntax::{AstNode, Edition, SourceFile, ast};

/// The names of the first item in `text`, each with a sign for how it is used, and the methods.
fn told(text: &str) -> String {
    let file = SourceFile::parse(text, Edition::CURRENT).tree();
    let item = file.syntax().children().find_map(ast::Item::cast).unwrap();
    let is_constant = |name: &str| name.starts_with(char::is_uppercase);
    let found = names(item.syntax(), &is_constant);
    let mut told = Vec::new();
    for it in found.used {
        let sign = match it.role {
            Role::Plain | Role::Import => "",
            Role::Pattern => "?",
            Role::Tokens => "!",
            Role::Text => "\"",
        };
        let start = if it.is_global { "::" } else { "" };
        for (part, at) in it.parts.iter().zip(&it.places) {
            assert!(text[*at..].starts_with(part.as_str()), "{part} in {text}");
        }
        assert_eq!(it.parts.len(), it.places.len());
        told.push(format!("{sign}{start}{}", it.parts.join("::")));
    }
    told.extend(found.members.iter().map(|it| format!(".{}", it.name)));
    told.join(" ")
}

#[test]
fn an_item_has_names_from_around_it() {
    for (text, expected) in [
        (
            "fn f(a: Item) -> io::Result<Item> { helper(a, LIMIT) }",
            "Item io::Result Item helper LIMIT",
        ),
        // What it declares itself is none of them.
        (
            "fn f<T: Take>(a: T, b: u8) -> T { let c = b; if let Some(d) = g(c) { d } else { a } }",
            "Take u8 Some g",
        ),
        (
            "fn f(x: u8) { let g = |y: u8| x + y + z; let x = x; for i in all() { i; } i; }",
            "u8 u8 z all i",
        ),
        (
            "fn f() { while let Some(it) = next() { it; } it; }",
            "Some next it",
        ),
        (
            "fn f() { use super::a::{b, c as d}; use e::*; b(); d(); c(); }",
            "super::a::b super::a::c e c",
        ),
        ("fn f() { inner(); fn inner() { outer() } }", "outer"),
        (
            "fn f(a: &Shop) { let Shop { name, size: Some(n), .. } = a; n; name; Shop { name, size } }",
            "Shop Shop Some Shop size",
        ),
        (
            "fn f() { a.b(c).d; self::g(); crate::h(); Self::i(); super::j(); ::k::l(); }",
            "a c self::g crate::h super::j ::k::l .b .i",
        ),
        (
            "fn f() -> Vec<Item> { <Item as Take>::take(Vec::<Other>::new()) }",
            "Vec Item Item Take Vec::new Other .take .new",
        ),
        (
            "fn f(a: Buf<SIZE>) -> u16 { let b = u8::from_str(a).map(u8::twice); Row::LEN + fs::read(b) }",
            "Buf SIZE u16 u8::from_str u8::twice Row::LEN fs::read .map .from_str .twice .LEN",
        ),
        (
            "struct S<const N: usize> { a: [u8; N], b: Box<dyn Fn(Item) -> Other> }",
            "usize u8 Box Fn Item Other",
        ),
        (
            "impl Take for Shop { type Out = Item; fn take(&self) -> Self::Out { self.0 } }",
            "Take Shop Item",
        ),
        (
            "pub(in crate::a) enum E { A(Item), B { b: Other }, C = LIMIT }",
            "Item Other LIMIT",
        ),
    ] {
        assert_eq!(told(text), expected, "{text}");
    }
}

/// The path of an import in a block, and the stars and conditions around a name.
#[test]
fn a_block_can_bring_names() {
    let text = "fn f() { use crate::a; use super::b::*; #[cfg(unix)] { use d as e; a::take(); e::g(); other(); } a::<u8>(); }";
    let file = SourceFile::parse(text, Edition::CURRENT).tree();
    let found = names(file.syntax(), &|_| false);
    let told = |all: &[super::names::Used]| {
        let all = all.iter().map(|it| {
            let stars = it.around.stars.len();
            let path = it.parts.join("::");
            format!(
                "{path}/{}/{stars}{}",
                it.imported,
                it.around.conditions.concat()
            )
        });
        all.collect::<Vec<_>>().join(" ")
    };
    assert_eq!(
        told(&found.used),
        "crate::a/0/1 super::b/0/0 d/0/1#[cfg(unix)] other/0/1#[cfg(unix)] u8/0/1"
    );
    assert_eq!(
        told(&found.by_import),
        "crate::a::take/2/1#[cfg(unix)] d::g/1/1#[cfg(unix)]"
    );
    assert_eq!(found.by_block.len(), 3);
    assert_eq!(found.stars.len(), 1);
    assert!(text[..found.stars[0].end].ends_with("b::*;"));
}

/// A constant without its import is a name for anything, and the first arm is always taken.
#[test]
fn a_name_in_a_pattern_can_be_a_constant() {
    let text = "fn f(tag: u8) -> u8 { match tag { TAG_A => 1, TAG_B | TAG_C => 2, LOW..=HIGH => 3, x @ 1 => x, other => other } }";
    assert_eq!(told(text), "u8 u8 ?TAG_A ?TAG_B ?TAG_C ?LOW ?HIGH");
    // It is declared above, or it is a field.
    let text = "fn f(a: B) { const TAG: u8 = 1; match a { TAG => 1, B { C } => 2 } }";
    assert_eq!(told(text), "B u8 B");
}

#[test]
fn a_macro_and_an_attribute_get_names() {
    for (text, expected) in [
        (
            "fn f(a: u8) { println!(\"{a} {LIMIT:>4} {{x}} {0}\", b, c = d, e = 0..F); }",
            "u8 println \"LIMIT b d F",
        ),
        // The text has its own `size`, and `row` is the one of the closure.
        (
            "fn f() { print!(\"{size:>WIDTH$}\", size = 3); vec![Row { size: 1 }, all.map(|row| row.go(LIMIT))]; }",
            "print \"WIDTH vec Row all LIMIT .map .go",
        ),
        (
            "fn f() { matches!(all, Some(size) if size > LIMIT); assert!(a > b, \"{c} é {d}\"); }",
            "matches all Some LIMIT assert a b \"c \"d",
        ),
        // Nobody knows what such a macro does with a name, and `size:` is no use of it.
        (
            "fn f() { json!({ \"a\": size, size: size }); my::sql!(select size from Row::LEN where x => 1); }",
            "json !size !size my::sql !select !size !from !Row::LEN !x .LEN",
        ),
        (
            "fn f() { macro_rules! add { ($a:expr) => { $a + LIMIT }; } add!(helper()); }",
            "!LIMIT !helper",
        ),
        (
            "fn f() { assert_eq!(shop::take(), a.b.c, \"\"); vec![LIMIT; 3]; log::info!(\"\"); }",
            "assert_eq shop::take a vec LIMIT log::info",
        ),
        (
            "fn f() { matches!(x, Kind::A | TAG); outer!(inner!(a)); }",
            "matches x Kind::A ?TAG outer !inner !a .A",
        ),
        (
            "#[derive(Clone, serde::Serialize)] #[serde(default = \"port\", rename = \"b\")] struct S;",
            "Clone serde::Serialize serde \"port",
        ),
        (
            "#[tokio::main] #[cfg(unix)] #[doc = \"x\"] #[arg(value_t = PORT, long)] async fn f() {}",
            "tokio::main arg !PORT",
        ),
        (
            "#[cfg_attr(feature = \"a\", derive(Take))] struct S;",
            "Take",
        ),
        (
            "#[case(LIMIT, other)] #[validate(custom(function = \"crate::a::take\"), length(min = 1))] #[error(\"at {LIMIT}\")] struct S;",
            "case !LIMIT validate \"crate::a::take error",
        ),
        ("macro_rules! m { ($a:expr) => { helper($a) }; }", ""),
    ] {
        assert_eq!(told(text), expected, "{text}");
    }
}
