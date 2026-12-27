/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The files that an item takes in with `include_str!`, by a path from its own file on.

use super::tokens::tokens;
use crate::move_item::ownership::filesystem::path_literal;
use crate::move_item::ownership::normalize;
use ra_ap_syntax::{SyntaxKind, SyntaxNode, T};
use std::ops::Range;
use std::path::Path;

const TAKING: [&str; 3] = ["include", "include_bytes", "include_str"];

/// What to write for the paths in `node`, which goes from the file `old` to the file `new`.
pub(in crate::move_item) fn included(
    node: &SyntaxNode,
    (old, new): (&Path, &Path),
) -> Vec<(Range<usize>, String)> {
    let (Some(old), Some(new)) = (old.parent(), new.parent()) else {
        return Vec::new();
    };
    if old == new {
        return Vec::new();
    }
    let tokens = tokens(node);
    let calls = tokens.windows(4).filter(|it| {
        TAKING.contains(&it[0].text())
            && it[1].kind() == T![!]
            && it[3].kind() == SyntaxKind::STRING
    });
    let edits = calls.filter_map(|it| {
        let written = it[3].text().strip_prefix('"')?.strip_suffix('"')?;
        let is_plain = !written.contains('\\') && !Path::new(written).is_absolute();
        let file = normalize(&old.join(written));
        let path = path_literal(new, &file).ok().filter(|_| is_plain)?;
        let start = usize::from(it[3].text_range().start());
        Some((start..start + it[3].text().len(), path))
    });
    edits.collect()
}
