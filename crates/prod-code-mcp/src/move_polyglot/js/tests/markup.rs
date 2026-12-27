/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */
//! Components and pages with scripts in them.

use super::*;

/// `file` once `take` has gone from `src/a.js` to `src/b.js`.
fn follows(file: &str, text: &str) -> String {
    moved(&[("src/a.js", A), (file, text)], "take", "src/b.js")
        .remove(file)
        .unwrap_or("-".to_string())
}

/// They were not changed, and often nothing told so.
#[test]
fn a_component_follows_the_item() {
    for (file, before, after) in [
        (
            "src/App.vue",
            "<script setup lang=\"ts\">\nimport { other, take } from './a.js'\n</script>\n\n<template>{{ take() }}</template>\n",
            "<script setup lang=\"ts\">\nimport { other } from './a.js'\nimport { take } from './b.js'\n</script>\n\n<template>{{ take() }}</template>\n",
        ),
        (
            "src/App.svelte",
            "<script>\n\timport { other, take } from \"./a.js\";\n</script>\n\n<p>é {take()}</p>\n",
            "<script>\n\timport { other } from \"./a.js\";\n\timport { take } from \"./b.js\";\n</script>\n\n<p>é {take()}</p>\n",
        ),
        (
            "src/page.astro",
            "---\nimport { take } from \"./a.js\";\n---\n<p>{take()}</p>\n",
            "---\nimport { take } from \"./b.js\";\n---\n<p>{take()}</p>\n",
        ),
        (
            "index.html",
            "<body>\n<script type=\"module\">\n  import { take } from \"/src/a.js\";\n  take();\n</script>\n",
            "<body>\n<script type=\"module\">\n  import { take } from \"/src/b.js\";\n  take();\n</script>\n",
        ),
        (
            "src/App.vue",
            "<script>\nimport { other } from \"./a.js\";\n</script>\n<p>take</p>\n",
            "-",
        ),
    ] {
        assert_eq!(follows(file, before), after, "{file}");
    }
}

#[test]
fn a_member_in_a_template_is_told() {
    let text = "<script setup>\nimport * as a from \"./a.js\";\n</script>\n<template>{{ a.other() }} {{ a.take() }}</template>\n";
    assert_eq!(
        broken(&[("a.js", A), ("App.vue", text)], "take", "b.js"),
        ["this use of a.js does not follow: `a.take` (App.vue:4:30)"]
    );
    let text = text.replace("a.take", "a.taken");
    assert_eq!(
        moved(&[("a.js", A), ("App.vue", &text)], "take", "b.js").len(),
        2
    );
}

/// The scripts of the page got an `import` and an `export`, and stopped working.
#[test]
fn a_plain_script_of_a_page_stays_as_it_is() {
    let page = |kind: &str| {
        format!("<script {kind}src=\"js/a.js\"></script>\n<script src=\"js/b.js\"></script>\n")
    };
    let files = |page: &str| {
        let files = [
            ("js/a.js", "function take() {}\n"),
            ("js/b.js", "take();\n"),
            ("index.html", page),
        ];
        refused(&files, "take", "js/c.js")
    };
    assert_eq!(
        files(&page("")),
        "cannot move `take`: index.html loads js/a.js as a plain script, and that can have no `import` \
         and no `export`"
    );
    let module = page("type=\"module\" ");
    let files = [("js/a.js", A), ("index.html", module.as_str())];
    assert_eq!(moved(&files, "take", "js/c.js").len(), 2);
}
