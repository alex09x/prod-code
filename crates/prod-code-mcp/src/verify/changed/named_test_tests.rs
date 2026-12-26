/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

use super::super::fixture::Checkout;
use super::super::tree::Tree;
use super::target_arguments;

const SCAN: &str = "pub fn walk() { keeps_the_order(); }\nfn keeps_the_order() {}\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn issue_7_names_hidden_files() { assert!(true, \"{}\", 1); }\n    #[tokio::test]\n    async fn issue_7_names_large_files() {}\n    #[test]\n    fn keeps_the_order_of_files() {}\n}\n";

/// The package `app` with unit tests, two test programs, a module they share and one of its own.
fn checkout() -> Checkout {
    let checkout = Checkout::new();
    for (path, text) in [
        ("src/lib.rs", "pub mod scan;\n"),
        ("src/scan.rs", SCAN),
        (
            "tests/smoke.rs",
            "mod common;\n#[test]\nfn starts() { common::issue_7(); }\n",
        ),
        (
            "tests/walk.rs",
            "mod common;\n#[path = \"walk/deep.rs\"]\nmod deep;\n#[test]\nfn starts() {}\n",
        ),
        ("tests/walk/deep.rs", "#[test]\nfn goes_down() {}\n"),
        (
            "tests/common/mod.rs",
            "#[test]\nfn shared_setup_works() {}\npub fn issue_7() {}\n",
        ),
    ] {
        checkout.write(&format!("crates/app/{path}"), text);
    }
    checkout.commit();
    checkout
}

fn arguments(checkout: &Checkout, filter: &str) -> Option<String> {
    with_changed(checkout, filter, &[])
}

fn with_changed(checkout: &Checkout, filter: &str, changed: &[&str]) -> Option<String> {
    let tree = Tree::new(checkout.root(), &[]);
    let changed = changed.iter().map(|path| path.to_string()).collect();
    target_arguments(&tree, "crates/app", filter, &changed).map(|arguments| arguments.join(" "))
}

#[test]
fn a_test_is_built_with_the_targets_that_hold_it() {
    let checkout = checkout();
    let of = |filter| arguments(&checkout, filter);
    for unit in [
        "issue_7_names_hidden_files",
        "scan::tests::issue_7_names_large_files",
        "keeps_the_order_of_files",
    ] {
        assert_eq!(of(unit).as_deref(), Some("--lib"), "{unit}");
    }
    assert_eq!(of("goes_down").as_deref(), Some("--test walk"));
    assert_eq!(of("starts").as_deref(), Some("--test smoke --test walk"));
    // Both programs have the shared module in them.
    assert_eq!(
        of("shared_setup_works").as_deref(),
        Some("--test smoke --test walk")
    );
    // A test whose name only contains the filter matches it too, and so does the same test in a
    // program that takes the library's module.
    let more = "#[path = \"../src/scan.rs\"]\nmod scan;\n#[test]\nfn starts_and_goes_down() {}\n";
    checkout.write("crates/app/tests/again.rs", more);
    checkout.commit();
    let of = |filter| arguments(&checkout, filter);
    assert_eq!(of("goes_down").as_deref(), Some("--test again --test walk"));
    assert_eq!(
        of("issue_7_names_hidden_files").as_deref(),
        Some("--lib --test again")
    );
}

/// A changed file has to be compiled, wherever the test is.
#[test]
fn the_targets_of_changed_files_are_built_too() {
    let checkout = checkout();
    let of = |changed: &[&str]| with_changed(&checkout, "goes_down", changed);
    let scan = "crates/app/src/scan.rs";
    assert_eq!(of(&[scan]).as_deref(), Some("--lib --test walk"));
    let smoke = "crates/app/tests/smoke.rs";
    assert_eq!(of(&[smoke]).as_deref(), Some("--test smoke --test walk"));
    assert_eq!(
        of(&["crates/other/src/lib.rs"]).as_deref(),
        Some("--test walk")
    );
    for of_no_target in ["Cargo.toml", "build.rs", "tests/data/a.json"] {
        let path = format!("crates/app/{of_no_target}");
        assert_eq!(of(&[&path]), None, "{of_no_target}");
    }
}

/// Whatever else could match keeps the whole package.
#[test]
fn a_name_that_is_not_a_tests_alone_limits_nothing() {
    let checkout = checkout();
    for (filter, why) in [
        (
            "keeps_the_order",
            "an item, whose documentation may hold an example",
        ),
        ("issue_7", "a helper has the name too"),
        ("issue_7_names", "not the whole name of a test"),
        ("scan", "a module and its file: every test in it matches"),
        ("tests", "a module of tests, and a directory"),
        ("nowhere", "no test has it, which the run has to say"),
        (
            "app",
            "the package's directory, which its documentation tests are named after",
        ),
        ("", "no name"),
        ("issue-7", "no name"),
    ] {
        assert_eq!(arguments(&checkout, filter), None, "{filter}: {why}");
    }
    // Every documentation test has `line` in its name.
    let lines = "#[test]\nfn line() {}\n#[test]\nfn all_lines() {}\n";
    let checkout = self::checkout();
    checkout.write("crates/app/tests/smoke.rs", lines);
    let of = |filter| arguments(&checkout, filter);
    assert_eq!(of("all_lines").as_deref(), Some("--test smoke"));
    assert_eq!(of("line"), None);
    // A name that only a module has, and one that only a file has.
    let test = "mod common;\n#[test]\nfn retry() {}\n";
    for (path, text) in [
        ("tests/walk.rs", "mod retry { #[test] fn waits() {} }\n"),
        ("tests/data/retry.rs", ""),
    ] {
        let checkout = self::checkout();
        checkout.write("crates/app/tests/smoke.rs", test);
        assert_eq!(
            arguments(&checkout, "retry").as_deref(),
            Some("--test smoke")
        );
        checkout.write(&format!("crates/app/{path}"), text);
        checkout.commit();
        assert_eq!(arguments(&checkout, "retry"), None, "{path}");
    }
}

#[test]
fn a_macro_or_an_attribute_that_may_make_the_test_limits_nothing() {
    for made in [
        "cases! { issue_7_names_hidden_files }",
        "macro_rules! m { () => { #[test] fn issue_7_names_hidden_files() {} } }",
        "proptest! { #[test] fn issue_7_names_hidden_files(a in 0..9) {} }",
        "paste::paste! { #[test] fn [<issue_7_names_ hidden _files>]() {} }",
        "macro_rules! m { ($k:ident) => { paste! { #[test] fn [< names_ $k >]() {} } } }",
        "#[test_case(1; \"issue 7 names hidden files\")]\nfn one(n: u8) {}",
        "#[rstest]\n#[case::issue_7_names_hidden_files(1)]\nfn one(#[case] n: u8) {}",
    ] {
        let checkout = checkout();
        checkout.write("crates/app/tests/smoke.rs", made);
        assert_eq!(
            arguments(&checkout, "issue_7_names_hidden_files"),
            None,
            "{made}"
        );
    }
}

#[test]
fn a_package_with_targets_of_its_own_kind_is_run_whole() {
    let old = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n";
    let name = &format!("{old}edition = \"2024\"\n");
    let usual =
        "[lib]\npath = \"src/lib.rs\"\n[[test]]\nname = \"deep\"\npath = \"tests/walk.rs\"\n";
    let written_down = checkout();
    written_down.write("crates/app/Cargo.toml", &format!("{name}{usual}"));
    assert_eq!(
        arguments(&written_down, "goes_down").as_deref(),
        Some("--test deep")
    );
    let same = "[[test]]\nname = \"walk\"\n";
    for (package, more, target) in [
        (name, same, Some("--lib")),
        // Without an edition it is that of 2015.
        (&old.to_string(), same, None),
        (name, "[lib]\npath = \"src/scan.rs\"\n", None),
        (name, "[lib]\ntest = false\n", None),
        (name, "[[test]]\nname = \"walk\"\nharness = false\n", None),
        (
            name,
            "[[test]]\nname = \"walk\"\nrequired-features = [\"net\"]\n",
            None,
        ),
        (name, "autotests = false\n", None),
    ] {
        let checkout = checkout();
        checkout.write("crates/app/Cargo.toml", &format!("{package}{more}"));
        let found = arguments(&checkout, "issue_7_names_hidden_files");
        assert_eq!(found.as_deref(), target, "{package}{more}");
    }
    // Tests may start an example or a program of the package. Only the test programs have the
    // programs built with them.
    for (path, of_a_unit_test, of_a_program) in [
        ("examples/server.rs", None, None),
        ("src/bin/tool.rs", None, Some("--test walk")),
    ] {
        let checkout = checkout();
        checkout.write(&format!("crates/app/{path}"), "fn main() {}\n");
        checkout.commit();
        let of = |filter| arguments(&checkout, filter);
        assert_eq!(of("issue_7_names_hidden_files").as_deref(), of_a_unit_test);
        assert_eq!(of("goes_down").as_deref(), of_a_program, "{path}");
    }
}

/// The plan says which targets are built and why no more. A test that was asked for by name is
/// covered, so nothing is uncertain.
#[test]
fn the_plan_names_the_target_and_the_reason() {
    let checkout = checkout();
    let plan = checkout.plan(&["crates/app/src/scan.rs"], |request| {
        request.filter = Some("issue_7_names_hidden_files".into());
    });
    let check = &plan.checks[0];
    assert_eq!(
        check.command.join(" "),
        "mitts test -p app --lib issue_7_names_hidden_files"
    );
    assert_eq!(
        (check.extent, &check.tests[..]),
        ("test target", &["--lib".to_string()][..])
    );
    let reason = "the filter names a test of these targets only";
    assert!(check.why.ends_with(reason), "{}", check.why);
    assert_eq!(plan.uncertain, [""; 0]);

    // A changed test program is chosen without a filter.
    let plan = checkout.plan(&["crates/app/tests/smoke.rs"], |_| {});
    let check = &plan.checks[0];
    assert_eq!(check.tests, ["smoke"]);
    assert!(!check.why.contains("filter"), "{}", check.why);
}
