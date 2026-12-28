/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Which import the compiler means when it tells of one without a use.

use super::super::world::Use;

/// The text with one blank between its words.
fn compact(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Whether the `message` of the compiler names the part of an import: `HashSet`, `io::Read`, or its whole
/// path.
pub(super) fn is_told(text: &str, one: &Use, message: &str) -> bool {
    if message.starts_with("glob import doesn't reexport anything") && one.local.is_none() {
        return true;
    }
    let told: Vec<String> = message.split('`').skip(1).step_by(2).map(compact).collect();
    // It writes both `Read as _` and `io::Read` for one.
    let plain = |it: &str| it.trim_end_matches(" as _").to_string();
    let leaf = plain(&compact(&text[one.leaf.clone()]));
    let whole = one.parts.join("::");
    // `prelude` for `use kit::{io, prelude::*};`
    let star = leaf.strip_suffix("::*").filter(|_| one.local.is_none());
    told.iter().map(|it| plain(it)).any(|it| {
        let is_star = star == Some(&it) || it.strip_suffix("::*") == Some(whole.as_str());
        it == leaf
            || it == whole
            || leaf.ends_with(&format!("::{it}"))
            || (is_star && one.local.is_none())
    })
}
