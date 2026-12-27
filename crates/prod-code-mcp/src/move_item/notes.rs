/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! What a move tells of the imports that it changes, with one line for each.

/// Adds the `note` of an import in the file `called`: "narrowed `a` to `b`" or "dropped `a`". Those
/// before it that tell of the same one become one with it, and an import that came for nothing is
/// not worth a line.
pub(super) fn tell(notes: &mut Vec<String>, called: &str, note: &str) {
    let Some((before, after)) = texts(note) else {
        return notes.push(format!("{called}: {note}"));
    };
    let narrowed = format!("{called}: narrowed `");
    let known = notes.iter().position(|it| {
        let known = it.starts_with(&narrowed).then(|| texts(it)).flatten();
        known.is_some_and(|(_, it)| plain(&it) == plain(&before))
    });
    let first = known.and_then(|at| texts(&notes.remove(at)));
    let before = first.map_or(before, |(it, _)| it);
    let brought = ["carried", "added"].map(|it| format!("{called}: {it} `"));
    let own = notes.iter().position(|it| {
        let is_own = brought.iter().any(|start| it.starts_with(start));
        is_own && plain(it).contains(&plain(&before))
    });
    match (own, after.as_str()) {
        (Some(at), "") => drop(notes.remove(at)),
        (Some(at), after) => {
            let start = notes[at].find("use ").unwrap_or(0);
            let end = notes[at].rfind('`').unwrap_or(notes[at].len());
            notes[at].replace_range(start..end, after);
        }
        (None, "") => notes.push(format!("{called}: dropped `{before}`")),
        (None, after) => notes.push(format!("{narrowed}{before}` to `{after}`")),
    }
}

/// The two texts between backticks. There is none for an import that is gone.
fn texts(note: &str) -> Option<(String, String)> {
    let mut parts = note.split('`').skip(1).step_by(2).map(String::from);
    Some((parts.next()?, parts.next().unwrap_or_default()))
}

/// The text of an import without its braces and the space in it.
fn plain(text: &str) -> String {
    let is_sign = |it: &char| it.is_whitespace() || matches!(it, '{' | '}');
    text.chars().filter(|it| !is_sign(it)).collect()
}

#[cfg(test)]
mod tests {
    use super::tell;

    fn told(notes: &[&str], more: &[&str]) -> Vec<String> {
        let mut notes: Vec<String> = notes.iter().map(|it| it.to_string()).collect();
        for note in more {
            tell(&mut notes, "a.rs", note);
        }
        notes
    }

    #[test]
    fn an_import_has_one_line() {
        let smaller = "narrowed `use a::{One, Two};` to `use a::{One};`";
        let gone = "dropped `use a::One;`";
        assert_eq!(told(&[], &[smaller]), [format!("a.rs: {smaller}")]);
        assert_eq!(told(&[], &[gone]), ["a.rs: dropped `use a::One;`"]);
        assert_eq!(
            told(&[], &[smaller, gone]),
            ["a.rs: dropped `use a::{One, Two};`"]
        );
    }

    #[test]
    fn an_import_that_came_for_nothing_has_none() {
        let known = [
            "a.rs: carried `#[cfg(unix)] use a::{One, Two};`",
            "b.rs: carried `use a::One;`",
        ];
        let smaller = "narrowed `use a::{One, Two};` to `use a::One;`";
        assert_eq!(
            told(&known, &[smaller]),
            ["a.rs: carried `#[cfg(unix)] use a::One;`", known[1]]
        );
        assert_eq!(
            told(&known, &[smaller, "dropped `use a::One;`"]),
            known[1..]
        );
    }
}
