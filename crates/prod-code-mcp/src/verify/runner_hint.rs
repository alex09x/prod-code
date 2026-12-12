/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! Whether a workspace says that its Rust code is built and tested with Mitts (#2165).
//!
//! Mitts keeps no file in a Rust workspace, so there is no marker to look for. Two statements
//! at the workspace root count: a CI workflow with a step that runs `mitts test`, `mitts check`,
//! `mitts clippy` or `mitts build`, and a sentence in `AGENTS.md` or `CLAUDE.md` that requires
//! Mitts for builds or tests. Only the root is read, and a file that cannot be read or is
//! larger than 1 MiB is skipped. `RunConfig` turns a finding into a refusal when
//! `prod-code.toml` names no `[rust] runner`.

use std::path::Path;

const MAX_BYTES: u64 = 1 << 20;
const MITTS_COMMANDS: [&str; 4] = ["test", "check", "clippy", "build"];
const INSTRUCTION_FILES: [&str; 2] = ["AGENTS.md", "CLAUDE.md"];
const TOPICS: [&str; 18] = [
    "build",
    "builds",
    "building",
    "built",
    "test",
    "tests",
    "testing",
    "tested",
    "check",
    "checks",
    "checking",
    "clippy",
    "lint",
    "linting",
    "compile",
    "compiling",
    "cargo",
    "ci",
];
const CUES: [&str; 17] = [
    "use",
    "uses",
    "using",
    "used",
    "run",
    "runs",
    "running",
    "with",
    "via",
    "through",
    "require",
    "requires",
    "required",
    "mandatory",
    "must",
    "only",
    "instead",
];
const NEGATORS: [&str; 16] = [
    "never",
    "not",
    "no",
    "don't",
    "dont",
    "doesn't",
    "cannot",
    "can't",
    "avoid",
    "shouldn't",
    "mustn't",
    "isn't",
    "aren't",
    "wasn't",
    "won't",
    "needn't",
];
/// Words that, right after `Mitts`, say it is not required.
const AFTER_NEGATIONS: [&str; 3] = ["optional", "unnecessary", "unneeded"];
/// Words that may stand between `mitts` and a negation that is aimed at it.
const AUXILIARIES: [&str; 17] = [
    "is", "are", "was", "were", "be", "been", "should", "must", "will", "would", "does", "do",
    "can", "could", "may", "need", "needs",
];

/// The source that requires Mitts in the workspace at `root`, for example
/// `.github/workflows/ci.yml runs Mitts`, or `None`.
pub fn mitts_requirement(root: &Path) -> Option<String> {
    workflow_requirement(root).or_else(|| instruction_requirement(root))
}

/// The refusal for a Rust command planned without a `[rust] runner` when `source` requires Mitts.
pub fn refusal(source: &str) -> String {
    format!(
        "{source}, so this Rust command is not planned as Cargo on a guess: set `[rust] runner = \
         \"mitts\"` to run it with Mitts, or `[rust] runner = \"cargo\"` to keep Cargo, in \
         prod-code.toml at the workspace root. `code_exec` runs a command directly."
    )
}

fn read_small(path: &Path) -> Option<String> {
    let metadata = std::fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > MAX_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn workflow_requirement(root: &Path) -> Option<String> {
    let dir = root.join(".github").join("workflows");
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .ok()?
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter(|name| {
            Path::new(name)
                .extension()
                .and_then(|extension| extension.to_str())
                .is_some_and(|extension| {
                    extension.eq_ignore_ascii_case("yml") || extension.eq_ignore_ascii_case("yaml")
                })
        })
        .collect();
    names.sort();
    names
        .into_iter()
        .find(|name| read_small(&dir.join(name)).is_some_and(|text| runs_mitts(&text)))
        .map(|name| format!(".github/workflows/{name} runs Mitts"))
}

fn is_word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '-'
}

fn runs_mitts(workflow: &str) -> bool {
    workflow.lines().any(line_runs_mitts)
}

/// A line that is not a YAML comment and has the word `mitts` followed by `test`, `check`,
/// `clippy` or `build`. A trailing ` # comment` is not read.
fn line_runs_mitts(line: &str) -> bool {
    let line = line.trim_start();
    if line.starts_with('#') {
        return false;
    }
    let mut code = line;
    let mut previous = ' ';
    for (at, c) in line.char_indices() {
        if c == '#' && previous.is_whitespace() {
            code = &line[..at];
            break;
        }
        previous = c;
    }
    let mut from = 0;
    while let Some(found) = code[from..].find("mitts") {
        let start = from + found;
        let end = start + "mitts".len();
        from = end;
        if code[..start].chars().next_back().is_some_and(is_word_char) {
            continue;
        }
        let rest = &code[end..];
        if !rest.starts_with(char::is_whitespace) {
            continue;
        }
        let word: String = rest
            .trim_start()
            .chars()
            .take_while(|c| is_word_char(*c))
            .collect();
        if MITTS_COMMANDS.contains(&word.as_str()) {
            return true;
        }
    }
    false
}

fn instruction_requirement(root: &Path) -> Option<String> {
    INSTRUCTION_FILES
        .iter()
        .find(|name| read_small(&root.join(name)).is_some_and(|text| requires_mitts(&text)))
        .map(|name| format!("{name} requires Mitts"))
}

fn requires_mitts(text: &str) -> bool {
    text_runs(text)
        .iter()
        .flat_map(|run| sentences(run))
        .any(|sentence| sentence_requires_mitts(&sentence))
}

fn list_item(line: &str) -> Option<&str> {
    for marker in ["- ", "* ", "+ "] {
        if let Some(rest) = line.strip_prefix(marker) {
            return Some(rest);
        }
    }
    let digits = line.chars().take_while(char::is_ascii_digit).count();
    let rest = line[digits..].strip_prefix(['.', ')'])?;
    (digits > 0).then(|| rest.strip_prefix(' ')).flatten()
}

/// The runs of text of a Markdown file: a wrapped paragraph is one run; a blank line, a heading,
/// a code fence or a list item ends it, and an item starts the next one.
fn text_runs(text: &str) -> Vec<String> {
    fn flush(current: &mut String, runs: &mut Vec<String>) {
        if !current.trim().is_empty() {
            runs.push(std::mem::take(current));
        }
        current.clear();
    }
    let mut runs = Vec::new();
    let mut current = String::new();
    let mut fenced = false;
    for line in text.lines() {
        let line = line.trim().trim_start_matches('>').trim();
        if line.starts_with("```") || line.starts_with("~~~") {
            flush(&mut current, &mut runs);
            fenced = !fenced;
        } else if fenced {
            continue;
        } else if line.is_empty() || line.starts_with('#') {
            flush(&mut current, &mut runs);
        } else if let Some(item) = list_item(line) {
            flush(&mut current, &mut runs);
            current.push_str(item);
        } else {
            if !current.is_empty() {
                current.push(' ');
            }
            current.push_str(line);
        }
    }
    flush(&mut current, &mut runs);
    runs
}

/// The sentences of a run, cut at `.`, `!`, `?` and `;` that end a word.
fn sentences(run: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut chars = run.chars().peekable();
    while let Some(c) = chars.next() {
        if matches!(c, '.' | '!' | '?' | ';')
            && chars.peek().is_none_or(|next| next.is_whitespace())
        {
            out.push(std::mem::take(&mut current));
        } else {
            current.push(c);
        }
    }
    out.push(current);
    out
}

fn words(clause: &str) -> Vec<String> {
    clause
        .split_whitespace()
        .map(|word| {
            word.trim_matches(|c: char| !c.is_alphanumeric() && c != '\'')
                .to_lowercase()
        })
        .filter(|word| !word.is_empty())
        .collect()
}

/// `Mitts is not required`, `Mitts must not be used`, `Mitts isn't needed`, `Mitts is optional`:
/// only auxiliary words may stand between `mitts` and the negation, so `Use Mitts and not Cargo`
/// is not read as one.
fn is_negated_after(words: &[String], at: usize) -> bool {
    for word in &words[at + 1..] {
        let word = word.as_str();
        if NEGATORS.contains(&word) || AFTER_NEGATIONS.contains(&word) {
            return true;
        }
        if !AUXILIARIES.contains(&word) {
            return false;
        }
    }
    false
}

fn is_negated(words: &[String], at: usize) -> bool {
    if is_negated_after(words, at) {
        return true;
    }
    let Some(negator) = words[..at]
        .iter()
        .rposition(|word| NEGATORS.contains(&word.as_str()))
    else {
        return false;
    };
    !words[negator + 1..at]
        .iter()
        .any(|word| matches!(word.as_str(), "cargo" | "without" | "instead"))
}

fn has_cue(words: &[String], at: usize) -> bool {
    let before = &words[at.saturating_sub(3)..at];
    let after = &words[at + 1..words.len().min(at + 4)];
    before
        .iter()
        .chain(after)
        .any(|word| CUES.contains(&word.as_str()))
        || after
            .first()
            .is_some_and(|word| MITTS_COMMANDS.contains(&word.as_str()))
}

/// Whether a sentence requires Mitts for builds or tests: it names Mitts, a build or test
/// topic and a cue like `use` or `must`, and the clause that names Mitts has no negation aimed
/// at it. `No Cargo, use Mitts for all builds` requires it; `Never use Mitts` does not.
fn sentence_requires_mitts(sentence: &str) -> bool {
    let text = sentence.replace(['`', '*'], "").replace('\u{2019}', "'");
    if !words(&text)
        .iter()
        .any(|word| TOPICS.contains(&word.as_str()))
    {
        return false;
    }
    text.split([',', ':', '(', ')', '\u{2014}', '\u{2013}'])
        .any(|clause| {
            let words = words(clause);
            (0..words.len())
                .any(|at| words[at] == "mitts" && !is_negated(&words, at) && has_cue(&words, at))
        })
}

#[cfg(test)]
#[path = "runner_hint_tests.rs"]
mod tests;
