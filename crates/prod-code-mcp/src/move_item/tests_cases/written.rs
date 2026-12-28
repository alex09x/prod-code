/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! How the moves in `cases/` are written down.

use super::Texts;

/// `##### title`, `item: from -> to`, the files behind `===`, and then what comes of it: the files
/// that change behind `>>>`, or a part of the refusal behind `!!!`. A line `??? file | place | code |
/// message` is what the compiler finds at the first `place` in the file as the move leaves it. With
/// `| file: text` it does so until that file has the text, or with `| file! text` until it is gone. A
/// line `+++ text` is a part of what the answer tells. `@@@ file | shelf.size | other | size` is what the
/// analyzer says of the last name in a place: it is declared at the other one. `&&& file | crate::a` is a use
/// of the item that it lists, by the last name there. The item `*` is the
/// module of the file.
#[derive(Default)]
pub(super) struct Case {
    pub title: String,
    pub item: String,
    pub from: String,
    pub to: String,
    pub before: Texts,
    pub after: Texts,
    pub refusal: Option<String>,
    pub findings: Vec<Vec<String>>,
    pub definitions: Vec<Vec<String>>,
    pub notes: Vec<String>,
    pub uses: Vec<Vec<String>>,
}

pub(super) fn cases(text: &str) -> Vec<Case> {
    let mut found: Vec<Case> = Vec::new();
    // Where the lines of a file go.
    let mut open: Option<(bool, String)> = None;
    for line in text.lines() {
        if let Some(title) = line.strip_prefix("##### ") {
            // A blank line stands between two of them.
            if let (Some(case), Some((is_after, file))) = (found.last_mut(), &open) {
                let texts = if *is_after {
                    &mut case.after
                } else {
                    &mut case.before
                };
                let text = texts.get_mut(file);
                let _ = text.is_some_and(|it| it.ends_with("\n") && it.pop().is_some());
            }
            found.push(Case {
                title: title.to_string(),
                ..Case::default()
            });
            open = None;
            continue;
        }
        let Some(case) = found.last_mut() else {
            continue;
        };
        let sign = line.split(' ').next().unwrap_or_default();
        let rest = line[sign.len()..].trim().to_string();
        match (sign, &open) {
            ("===", _) => open = Some((false, rest)),
            (">>>", _) => {
                case.after.entry(rest.clone()).or_default();
                open = Some((true, rest));
            }
            ("???", _) => {
                let parts = rest.split(" | ").map(|it| it.replace("\\n", "\n"));
                case.findings.push(parts.collect());
                open = None;
            }
            ("@@@", _) => {
                let parts = rest.split(" | ").map(String::from);
                case.definitions.push(parts.collect());
                open = None;
            }
            ("&&&", _) => {
                let parts = rest.split(" | ").map(String::from);
                case.uses.push(parts.collect());
                open = None;
            }
            ("+++", _) => {
                case.notes.push(rest);
                open = None;
            }
            ("!!!", _) => {
                case.refusal = Some(rest);
                open = None;
            }
            (_, Some((is_after, file))) => {
                let texts = match is_after {
                    true => &mut case.after,
                    false => &mut case.before,
                };
                let text = texts.entry(file.clone()).or_default();
                text.push_str(line);
                text.push('\n');
            }
            (_, None) if line.contains(" -> ") => {
                let (item, way) = line.split_once(": ").unwrap();
                let (from, to) = way.split_once(" -> ").unwrap();
                [case.item, case.from, case.to] = [item, from, to].map(String::from);
            }
            _ => {}
        }
    }
    found
}

/// How the files of a case are written. The move leaves them so.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(super) enum Form {
    Plain,
    Windows,
    Marked,
}

impl Form {
    pub fn of(self, name: &str, text: &str) -> String {
        match self {
            Form::Windows => text.replace('\n', "\r\n"),
            Form::Marked if name.ends_with(".rs") => format!("\u{feff}{text}"),
            _ => text.to_string(),
        }
    }

    /// The text that is written so. A new file has no mark.
    pub fn plain(self, name: &str, text: &str, is_new: bool) -> String {
        match self {
            Form::Windows => {
                assert_eq!(
                    text.matches('\n').count(),
                    text.matches("\r\n").count(),
                    "{text:?}"
                );
                text.replace("\r\n", "\n")
            }
            Form::Marked if !is_new && name.ends_with(".rs") => {
                let text = text.strip_prefix('\u{feff}');
                text.expect("the mark is still there").to_string()
            }
            _ => text.to_string(),
        }
    }
}
