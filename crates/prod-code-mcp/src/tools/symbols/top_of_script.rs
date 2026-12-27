/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a name means for a move out of a JavaScript, TypeScript or Python file.

use super::export_list::is_script;
use super::types::SymbolHit;
use crate::move_polyglot::{js, py};

/// The item at the top of one script that `hits` declare. There can be several of it, as with
/// overloads or a type beside the value of its name, and members and locals that are called like it.
pub(super) fn item(hits: &[SymbolHit]) -> Option<SymbolHit> {
    let (first, rest) = hits.split_first()?;
    // The name of a hit can have more to it: `...take({ size: 1 })`.
    let is_one = rest.iter().all(|it| it.path == first.path);
    let is_python = first.path.extension().is_some_and(|it| it == "py");
    if !is_one || !(is_python || is_script(&first.path)) {
        return None;
    }
    let text = std::fs::read_to_string(&first.path).ok()?;
    let mut hits = hits.iter();
    let top = hits.find(|it| {
        let at = crate::signature::offset_of(&text, it.line, it.col);
        at.is_some_and(|at| match is_python {
            true => py::is_at_top(&text, at),
            false => js::is_at_top(&text, &it.path, at),
        })
    });
    top.cloned()
}

#[cfg(test)]
mod tests {
    use super::*;
    use prod_code_testkit::Workspace;

    #[test]
    fn several_declarations_at_the_top_of_a_script_are_one_item() {
        let text = "export function take(a: string): void;\nexport function take(a: number): void;\n\
                    export function take(a: any) {}\nexport const other = { take };\n\
                    export function f() {\n  const local = 1;\n}\n";
        // The fixture and the parameter of a test.
        let python = "def test(take):\n    take = 1\n\n\ndef take():\n    pass\n";
        let files = [
            ("a.ts", text),
            ("b.ts", text),
            ("a.go", text),
            ("a.py", python),
        ];
        let ws = Workspace::new(&files);
        let hit = |file: &str, name: &str, line: u32, col: u32| SymbolHit {
            path: ws.path(file),
            name: name.to_string(),
            kind: "Function",
            container: None,
            line,
            col,
        };
        let line = |hits: &[SymbolHit]| item(hits).map(|it| it.line);
        let member = hit("a.ts", "take", 4, 24);
        let three = [1, 2, 3].map(|line| hit("a.ts", "take", line, 17));
        assert_eq!(line(&three), Some(1));
        assert_eq!(line(&[member.clone(), three[1].clone()]), Some(2));
        let spread = hit("a.ts", "take({ size: 1 })", 4, 24);
        assert_eq!(line(&[three[0].clone(), spread]), Some(1));
        assert_eq!(line(&[member]), None);
        assert_eq!(line(&[hit("a.ts", "local", 6, 9)]), None);
        let python = [(1, 10), (2, 5), (5, 5)].map(|(line, col)| hit("a.py", "take", line, col));
        assert_eq!(line(&python), Some(5));
        // Nothing tells which of them is meant.
        assert_eq!(line(&[three[0].clone(), hit("b.ts", "take", 1, 17)]), None);
        assert_eq!(
            line(&[hit("a.go", "take", 1, 17), hit("a.go", "take", 2, 17)]),
            None
        );
    }
}
