/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use prod_code_testkit::{ScriptedGateway, Workspace, answers};
use serde_json::{Value, json};
use std::path::PathBuf;

use crate::signature::parse::parse_param;
use crate::signature::{Modifiers, change_with, position_at};

const TRAIT: &str = "pub trait Handler {
    fn handle(&self, n: u8) -> u8;
    fn twice(&self) -> u8 {
        self.handle(2) * 2
    }
}

impl Handler for u8 {
    fn handle(&self, n: u8) -> u8 {
        *self + n
    }
}
";
const OTHERS: &str = "use crate::a::Handler;

pub struct Shop;

impl Handler for Shop {
    fn handle(
        &self,
        _count: u8,
    ) -> u8 {
        5u8.handle(1)
    }
}
";

fn project() -> Workspace {
    Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"shop\"\nedition = \"2024\"\n",
        ),
        ("src/lib.rs", "pub mod a;\npub mod b;\n"),
        ("src/a.rs", TRAIT),
        ("src/b.rs", OTHERS),
    ])
}

#[test]
fn syntax_keeps_nested_function_bounds_and_closure_arguments() {
    use crate::signature::call_sites::split_arguments;
    use crate::signature::parse::{param_span, parse_declared};

    let text = "fn handle<F: Fn(u8) -> u8>(&self, n: F, // count\n m: u8, // size\n) {}";
    let (_, open, close) = param_span(text, 3).unwrap();
    let (receiver, declared) = parse_declared(&text[open..close]);
    assert_eq!(receiver.as_deref(), Some("&self"));
    assert_eq!(declared.len(), 2);
    assert_eq!(declared[1].name, "m");
    let order = [declared[1].raw.clone(), declared[0].raw.clone()];
    let rendered = crate::signature::plan::format_list(&text[open..close], Some("&self"), &order);
    assert!(rendered.contains("m: u8, // size\n"), "{rendered}");
    assert!(rendered.contains("n: F, // count\n"), "{rendered}");
    let call = "handle(|a, b| a + b, // sum\n)";
    assert_eq!(split_arguments(call, 6).unwrap().len(), 1);
    let call = "handle(/* sum */ |a, b| a + b, z)";
    assert_eq!(
        split_arguments(call, 6).unwrap(),
        ["/* sum */ |a, b| a + b", "z"]
    );
}

#[test]
fn an_impl_outside_the_reference_set_blocks_a_partial_write() {
    let ws = project();
    let root = ws.root();
    let file = ws.path("src/a.rs");
    let refs = places(&root, "src/a.rs", "handle", "(");
    let at = TRAIT.find("handle").unwrap();
    let result = crate::signature::coverage::check(&root, &file, "handle", at, &refs);
    let error = result.err().unwrap().to_string();
    assert!(error.contains("src/b.rs"), "{error}");
    assert!(error.contains("nothing was written"), "{error}");
}

#[test]
fn a_missing_call_inside_an_assertion_is_resolved_before_writing() {
    let source =
        "pub trait T { fn handle(&self); }\nfn test(x: &dyn T) { assert_eq!(x.handle(), ()); }";
    let ws = Workspace::new(&[
        (
            "Cargo.toml",
            "[package]\nname = \"shop\"\nedition = \"2021\"\n",
        ),
        ("src/lib.rs", source),
    ]);
    let root = ws.root();
    let file = ws.path("src/lib.rs");
    let at = source.find("handle").unwrap();
    let found = crate::signature::coverage::check(&root, &file, "handle", at, &[]).unwrap();
    let calls = places(&root, "src/lib.rs", "handle", "(");
    assert_eq!(found.missing, calls[1..]);
}

#[test]
fn crate_paths_follow_the_dependency_name() {
    let alias = String::from("shop");
    let ty = "&crate::conf::Conf";
    assert_eq!(
        super::super::coverage::local_type(ty, Some(&alias)),
        "&shop::conf::Conf"
    );
    assert_eq!(super::super::coverage::local_type(ty, None), ty);
}

#[test]
fn incomplete_trait_edits_name_the_file_before_writing() {
    for (body, reason) in [
        ("/// Call x.handle() here.\nstruct X;", "documentation"),
        (
            "macro_rules! m { () => { impl T for X { fn handle(&self) {} } }; }",
            "macro",
        ),
        (
            "#[cfg(feature = \"fast\")] impl T for X { fn handle(&self) {} }",
            "implementation",
        ),
    ] {
        let source = format!("pub trait T {{ fn handle(&self); }}\n{body}");
        let ws = Workspace::new(&[
            (
                "Cargo.toml",
                "[package]\nname = \"shop\"\nedition = \"2021\"\n",
            ),
            ("src/lib.rs", &source),
        ]);
        let root = ws.root();
        let file = ws.path("src/lib.rs");
        let at = source.find("handle").unwrap();
        let refs = places(&root, "src/lib.rs", "handle", "(");
        let result = crate::signature::coverage::check(&root, &file, "handle", at, &refs);
        let error = result.err().unwrap().to_string();
        assert!(
            error.contains(reason) && error.contains("src/lib.rs"),
            "{error}"
        );
    }
}

/// Where `word` starts in the text of the file, for all its places behind which `next` stands.
fn places(root: &std::path::Path, file: &str, word: &str, next: &str) -> Vec<(PathBuf, u32, u32)> {
    let path = root.join(file);
    let text = std::fs::read_to_string(&path).unwrap();
    let wanted = format!("{word}{next}");
    let found = text.match_indices(wanted.as_str());
    let found = found.map(|(at, _)| position_at(&text, at).unwrap());
    found.map(|(line, col)| (path.clone(), line, col)).collect()
}

/// An analyzer that knows the uses of the method and the place of its trait.
async fn analyzer(root: PathBuf) -> ScriptedGateway {
    let at = |(path, line, col): &(PathBuf, u32, u32)| {
        let place = json!({ "line": line - 1, "character": col - 1 });
        json!({
            "uri": url::Url::from_file_path(path).unwrap().to_string(),
            "range": { "start": place, "end": place },
        })
    };
    let mut uses = places(&root, "src/a.rs", "handle", "(");
    // The declaration of the trait is not one of its own uses.
    uses.remove(0);
    uses.extend(places(&root, "src/b.rs", "handle", "("));
    let uses: Vec<Value> = uses.iter().map(at).collect();
    let home = at(&places(&root, "src/a.rs", "Handler", " {")[0]);
    let gateway = ScriptedGateway::start(move |method, params| match method {
        "textDocument/references" => {
            // A parameter that no body uses has none.
            let line = params["position"]["line"].as_u64().unwrap();
            match line {
                1 => json!(uses),
                _ => json!([]),
            }
        }
        "textDocument/definition" => json!([home]),
        "textDocument/diagnostic" => answers::no_diagnostics(),
        _ => json!([]),
    });
    gateway.await
}

/// The method at `place` with these parameters, and the texts of the two files after that.
async fn changed(
    (file, number): (&str, usize),
    params: &[&str],
    modifiers: Modifiers,
) -> Result<(String, String), String> {
    let ws = project();
    let root = ws.root();
    let gateway = analyzer(root.clone()).await;
    let (path, line, col) = places(&root, file, "handle", "(").remove(number);
    let request: Vec<_> = params.iter().map(|it| parse_param(it).unwrap()).collect();
    let remote = gateway.addr();
    let change = change_with(
        remote, &root, &path, line, col, &request, &modifiers, true, false,
    );
    change.await.map_err(|error| format!("{error:#}"))?;
    Ok((ws.read("src/a.rs"), ws.read("src/b.rs")))
}

#[tokio::test]
async fn all_implementations_get_the_parameter_of_their_trait() {
    let trait_with = TRAIT
        .replace("&self, n: u8", "&self, more: bool, n: u8")
        .replace("handle(2)", "handle(false, 2)");
    let others_with = OTHERS
        .replace(
            "        _count: u8",
            "        more: bool,\n        _count: u8",
        )
        .replace("handle(1)", "handle(false, 1)");
    // Asked at the trait, with its receiver, and at an `impl` by the names there.
    for (place, params) in [
        (("src/a.rs", 0), ["more: bool = false", "n"].as_slice()),
        (("src/a.rs", 0), &["&self", "more: bool = false", "n"]),
        (("src/b.rs", 0), &["more: bool = false", "_count"]),
    ] {
        let texts = changed(place, params, Modifiers::default()).await;
        assert_eq!(texts.unwrap(), (trait_with.clone(), others_with.clone()));
    }
}

#[tokio::test]
async fn all_implementations_get_the_return_type() {
    let modifiers = Modifiers {
        returns: Some("u16".into()),
        ..Modifiers::default()
    };
    let (a, b) = changed(("src/a.rs", 0), &["n"], modifiers).await.unwrap();
    assert_eq!(
        a.matches("fn handle(&self, n: u8) -> u16").count(),
        2,
        "{a}"
    );
    assert!(b.contains("    ) -> u16 {"), "{b}");
}

#[tokio::test]
async fn a_receiver_stays_as_it_is() {
    let error = changed(("src/a.rs", 0), &["&mut self", "n"], Modifiers::default()).await;
    let error = error.unwrap_err();
    assert!(error.contains("`handle` takes `&self`"), "{error}");
    assert!(error.contains("nothing was written"), "{error}");
}
