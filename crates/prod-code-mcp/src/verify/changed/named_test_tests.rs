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
    let tree = Tree::new(checkout.root(), &[]);
    target_arguments(&tree, "crates/app", filter).map(|arguments| arguments.join(" "))
}

#[test]
fn a_test_is_built_with_the_targets_that_hold_it() {
    let checkout = checkout();
    let of = |filter| arguments(&checkout, filter);
    for unit in [
        "issue_7_names_hidden_files",
        "issue_7_names",
        "scan::tests::issue_7_names_large_files",
        "keeps_the_order_of",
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
        ("scan", "a module and its file: every test in it matches"),
        ("tests", "a module of tests, and a directory"),
        ("nowhere", "no test has it, which the run has to say"),
        ("", "no name"),
        ("issue-7", "no name"),
    ] {
        assert_eq!(arguments(&checkout, filter), None, "{filter}: {why}");
    }
}

#[test]
fn a_macro_or_an_attribute_that_may_make_the_test_limits_nothing() {
    for made in [
        "cases! { issue_7_names_hidden_files }",
        "macro_rules! m { () => { #[test] fn issue_7_names_hidden_files() {} } }",
        "proptest! { #[test] fn issue_7_names_hidden_files(a in 0..9) {} }",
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
    let name = "[package]\nname = \"app\"\nversion = \"0.1.0\"\n";
    for more in [
        "[lib]\npath = \"src/scan.rs\"\n",
        "[lib]\ntest = false\n",
        "[[test]]\nname = \"walk\"\nharness = false\n",
        "autotests = false\n",
    ] {
        let checkout = checkout();
        checkout.write("crates/app/Cargo.toml", &format!("{name}{more}"));
        assert_eq!(
            arguments(&checkout, "issue_7_names_hidden_files"),
            None,
            "{more}"
        );
    }
    let checkout = checkout();
    checkout.write("crates/app/src/main.rs", "mod scan;\nfn main() {}\n");
    checkout.commit();
    assert_eq!(
        arguments(&checkout, "issue_7_names_hidden_files").as_deref(),
        Some("--bins --lib")
    );
}

/// The plan says what is run and what is left out.
#[test]
fn the_plan_names_the_target_and_what_is_not_built() {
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
    let left_out = "the other targets of app are not built";
    assert!(
        plan.uncertain.iter().any(|note| note.contains(left_out)),
        "{:?}",
        plan.uncertain
    );
}
