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

fn told(text: &str, edition: Edition) -> Vec<String> {
    let within = ["m".to_string(), "n".to_string()];
    let mut told = Vec::new();
    for scope in scopes(text, &within, edition) {
        for it in &scope.uses {
            let path = [&it.path.own, &it.path.other].map(|it| it.as_deref().unwrap_or("-"));
            told.push(format!(
                "{}: {} {} {} {}{}",
                scope.module.join("::"),
                it.visibility.as_deref().unwrap_or("-"),
                path[0],
                path[1],
                it.local.as_deref().unwrap_or("*"),
                it.attributes.join("")
            ));
        }
    }
    told
}

#[test]
fn a_use_is_found_with_its_module() {
    let text = "pub use a::*;\nuse ::b::*;\npub use crate::{\n    c::{d::*, E as F},\n    *,\n};\n\
                pub mod prelude {\n    // All of it.\n    #[doc(inline)]\n    \
                pub use super::super::g::{self, *};\n    pub(crate) use self::h::i;\n}\n";
    assert_eq!(
        told(text, Edition::CURRENT),
        [
            "m::n: pub crate::m::n::a ::a *",
            "m::n: - - ::b *",
            "m::n: pub crate::c::d - *",
            "m::n: pub crate::c::E - F",
            "m::n: pub crate - *",
            "m::n::prelude: pub crate::m::g - g#[doc(inline)]",
            "m::n::prelude: pub crate::m::g - *#[doc(inline)]",
            "m::n::prelude: pub(crate) crate::m::n::prelude::h::i - i",
        ]
    );
    let text = "mod x {\n    pub use a::*;\n    use ::b::c;\n}\n";
    assert_eq!(
        told(text, Edition::Edition2015),
        [
            "m::n::x: pub crate::a ::a *",
            "m::n::x: - crate::b::c ::b::c c"
        ]
    );
}

#[test]
fn an_item_has_the_kinds_of_its_names() {
    let text = "mod take;\npub fn take() {}\nstruct A;\nstruct B { b: u8 }\n\
                macro_rules! m { () => {} }\n";
    let found = scopes(text, &[], Edition::CURRENT);
    let items = found[0].items.iter();
    let found: Vec<_> = items.map(|it| (it.name.as_str(), it.kinds)).collect();
    assert_eq!(
        found,
        [
            ("take", TYPE),
            ("take", VALUE),
            ("A", TYPE | VALUE),
            ("B", TYPE),
            ("m", MACRO)
        ]
    );
    assert!(is_condition("#[cfg(unix)]") && !is_condition("#[cfg_attr(unix, a)]"));
}
