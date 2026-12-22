/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! A unified diff as edits of the files it names.
//!
//! `crate::patch` reads diffs for validation and is lenient: it moves a hunk to the nearest
//! place it fits and rewrites line endings. This one feeds a write, so a hunk has to fit at the
//! line it names or at exactly one other place, and only the lines it changes are touched.

use super::spans::{Snapshot, Span, without_final_newline};
use anyhow::{Context, Result, bail, ensure};
use std::{iter::Peekable, str::SplitInclusive};

type Lines<'d> = Peekable<SplitInclusive<'d, char>>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Tag {
    Context,
    Removed,
    Added,
}

#[derive(Debug)]
struct Line {
    tag: Tag,
    /// The line without its newline; a `\r` before it is kept.
    text: String,
    /// False when `\ No newline at end of file` follows the line.
    newline: bool,
}

#[derive(Debug)]
struct Hunk {
    old_start: usize,
    lines: Vec<Line>,
}

/// One file of the diff. No old path means it is created, no new one that it is deleted, and
/// two different ones that it moves.
#[derive(Debug, Default)]
pub(super) struct FilePatch {
    pub old: Option<String>,
    pub new: Option<String>,
    hunks: Vec<Hunk>,
}

fn unterminated(raw: &str) -> &str {
    raw.strip_suffix('\n').unwrap_or(raw)
}

/// Metadata lines and headers do not depend on how the diff's own lines end.
fn header(raw: &str) -> &str {
    let line = unterminated(raw);
    line.strip_suffix('\r').unwrap_or(line)
}

/// A path as a diff writes it, before any `a/` or `b/` is taken off. `None` is `/dev/null`.
fn path(raw: &str) -> Result<Option<&str>> {
    let path = raw.split('\t').next().unwrap_or(raw).trim_end();
    ensure!(
        !path.starts_with('"'),
        "quoted diff path is unsupported: {path}"
    );
    ensure!(!path.is_empty(), "the diff names an empty path");
    Ok((path != "/dev/null").then_some(path))
}

/// The two sides without git's `a/` and `b/`, which come together or (`--no-prefix`) not at all.
fn sides(old: Option<&str>, new: Option<&str>) -> (Option<String>, Option<String>) {
    let prefixed =
        old.is_none_or(|p| p.starts_with("a/")) && new.is_none_or(|p| p.starts_with("b/"));
    let strip = |path: &str| {
        if prefixed {
            path[2..].to_string()
        } else {
            path.to_string()
        }
    };
    (old.map(strip), new.map(strip))
}

pub(super) fn parse(diff: &str) -> Result<Vec<FilePatch>> {
    let mut files: Vec<FilePatch> = Vec::new();
    let mut lines = diff.split_inclusive('\n').peekable();
    // Whether the last file still waits for its `---` line (a git section starts without one).
    let mut open_section = false;
    while let Some(raw) = lines.next() {
        let line = header(raw);
        if let Some(names) = line.strip_prefix("diff --git ") {
            let names: Vec<_> = names.split(' ').collect();
            let (old, new) = match names[..] {
                [old, new] => sides(path(old)?, path(new)?),
                // Names with spaces: the lines below carry them unambiguously, if any does.
                _ => (None, None),
            };
            files.push(FilePatch {
                old,
                new,
                hunks: Vec::new(),
            });
            open_section = true;
        } else if let Some(old) = line.strip_prefix("--- ") {
            let new = lines
                .next()
                .map(header)
                .and_then(|next| next.strip_prefix("+++ "))
                .with_context(|| format!("`{line}` is not followed by a `+++` line"))?;
            let (old, new) = sides(path(old)?, path(new)?);
            ensure!(
                old.is_some() || new.is_some(),
                "a diff section names no file"
            );
            if !open_section {
                files.push(FilePatch::default());
            }
            open_section = false;
            let file = files.last_mut().expect("a section is open");
            (file.old, file.new) = (old, new);
        } else if line.starts_with("@@ ") {
            let file = files
                .last_mut()
                .filter(|_| !open_section)
                .context("a hunk comes before any `---`/`+++` header")?;
            file.hunks.push(hunk(line, &mut lines)?);
        } else if let Some(file) = files.last_mut() {
            metadata(line, file, open_section)?;
        }
        // Anything before the first file is a commit message.
    }
    ensure!(!files.is_empty(), "the patch names no file");
    for file in &files {
        ensure!(
            file.old.is_some() || file.new.is_some(),
            "a diff section names no file"
        );
        ensure!(
            !file.hunks.is_empty() || file.old != file.new,
            "the patch changes nothing in {}",
            file.old.as_deref().unwrap_or_default()
        );
    }
    Ok(files)
}

/// A line of a git section that is neither a path header nor a hunk. What it says is honored
/// or refused; nothing of a patch is dropped without a word.
fn metadata(line: &str, file: &mut FilePatch, open_section: bool) -> Result<()> {
    if line.is_empty()
        || line.starts_with("index ")
        || line.starts_with("similarity index ")
        || line.starts_with("dissimilarity index ")
    {
        return Ok(());
    }
    ensure!(open_section, "unexpected line in the patch: {line}");
    if let Some(mode) = line.strip_prefix("new file mode ") {
        ensure!(
            mode == "100644",
            "the patch creates a file with mode {mode}; only 100644 is supported"
        );
        file.old = None;
    } else if let Some(mode) = line.strip_prefix("deleted file mode ") {
        ensure!(mode != "120000", "the patch deletes a symlink");
        file.new = None;
    } else if let Some(from) = line.strip_prefix("rename from ") {
        file.old = path(from)?.map(str::to_string);
    } else if let Some(to) = line.strip_prefix("rename to ") {
        file.new = path(to)?.map(str::to_string);
    } else {
        bail!("unsupported line in the patch (mode, copy or binary change): {line}");
    }
    Ok(())
}

/// `12,5` of `@@ -12,5 +12,6 @@`: where the range starts and how many lines it has.
fn extent(range: &str) -> Result<(usize, usize)> {
    let (start, count) = range.split_once(',').unwrap_or((range, "1"));
    Ok((
        start.parse().context("invalid hunk start")?,
        count.parse().context("invalid hunk count")?,
    ))
}

fn hunk(header_line: &str, lines: &mut Lines) -> Result<Hunk> {
    let (old, new) = header_line
        .strip_prefix("@@ -")
        .and_then(|rest| rest.split_once(" +"))
        .and_then(|(old, rest)| Some((old, rest.split_once(" @@")?.0)))
        .with_context(|| format!("`{header_line}` is not a hunk header"))?;
    let ((old_start, mut old), (_, mut new)) = (extent(old)?, extent(new)?);
    let mut hunk = Hunk {
        old_start,
        lines: Vec::new(),
    };
    while old > 0 || new > 0 || lines.peek().is_some_and(|raw| raw.starts_with('\\')) {
        let raw = lines
            .next()
            .with_context(|| format!("the hunk `{header_line}` is cut short"))?;
        let body = unterminated(raw);
        if body.starts_with('\\') {
            hunk.lines
                .last_mut()
                .context("a newline marker comes before any line of its hunk")?
                .newline = false;
            continue;
        }
        let (tag, text) = match body.as_bytes().first() {
            Some(b' ') => (Tag::Context, &body[1..]),
            Some(b'-') => (Tag::Removed, &body[1..]),
            Some(b'+') => (Tag::Added, &body[1..]),
            // An empty context line that lost its leading space.
            None | Some(b'\r') => (Tag::Context, body),
            Some(_) => bail!("the line counts of the hunk `{header_line}` do not fit its lines"),
        };
        let fits = (tag == Tag::Added || old > 0) && (tag == Tag::Removed || new > 0);
        ensure!(
            fits,
            "the line counts of the hunk `{header_line}` do not fit its lines"
        );
        old -= usize::from(tag != Tag::Added);
        new -= usize::from(tag != Tag::Removed);
        hunk.lines.push(Line {
            tag,
            text: text.to_string(),
            newline: true,
        });
    }
    Ok(hunk)
}

impl FilePatch {
    pub fn text_bytes(&self) -> usize {
        self.hunks
            .iter()
            .flat_map(|hunk| &hunk.lines)
            .map(|line| line.text.len() + 1)
            .sum()
    }

    /// The text of a file the patch creates.
    pub fn created(&self, rel: &str) -> Result<String> {
        let mut out = String::new();
        for line in self.hunks.iter().flat_map(|hunk| &hunk.lines) {
            ensure!(
                line.tag == Tag::Added,
                "the patch creates {rel} but has old lines for it"
            );
            out.push_str(&line.text);
            if line.newline {
                out.push('\n');
            }
        }
        Ok(out)
    }

    /// The hunks as spans of `source`.
    pub fn spans(&self, rel: &str, snapshot: &Snapshot, source: &str) -> Result<Vec<Span>> {
        let mut starts = vec![0];
        starts.extend(source.match_indices('\n').map(|(at, _)| at + 1));
        if starts.last() != Some(&source.len()) {
            starts.push(source.len());
        }
        let mut spans = Vec::new();
        for (index, hunk) in self.hunks.iter().enumerate() {
            let at = hunk
                .place(snapshot, source, &starts)
                .with_context(|| format!("hunk {} of {rel}", index + 1))?;
            hunk.spans(at, snapshot, source, &starts, &mut spans);
        }
        Ok(spans)
    }
}

impl Hunk {
    fn old(&self) -> impl Iterator<Item = &Line> {
        self.lines.iter().filter(|line| line.tag != Tag::Added)
    }

    /// The index of the source line the hunk starts at.
    fn place(&self, snapshot: &Snapshot, source: &str, starts: &[usize]) -> Result<usize> {
        let count = starts.len() - 1;
        let wanted = self.old().count();
        if wanted == 0 {
            // A pure insertion names the line it goes after.
            ensure!(
                self.old_start <= count,
                "it inserts after line {}, the file has {count}",
                self.old_start
            );
            return Ok(self.old_start);
        }
        let fits = |at: usize| {
            at + wanted <= count
                && self.old().enumerate().all(|(offset, line)| {
                    let found = &source[starts[at + offset]..starts[at + offset + 1]];
                    let same = found.strip_suffix('\n').unwrap_or(found);
                    (line.newline || !found.ends_with('\n'))
                        && (same == line.text
                            || (snapshot.crlf()
                                && same.trim_end_matches('\r') == line.text.trim_end_matches('\r')))
                })
        };
        let named = self.old_start.saturating_sub(1);
        if fits(named) {
            return Ok(named);
        }
        let places: Vec<_> = (0..count).filter(|at| fits(*at)).collect();
        match places[..] {
            [at] => Ok(at),
            [] => bail!(
                "its old lines (from line {}) are not in the file",
                self.old_start
            ),
            _ => bail!(
                "its old lines are not at line {} and are at several other places (lines {}); give the diff more context",
                self.old_start,
                places
                    .iter()
                    .take(5)
                    .map(|at| (at + 1).to_string())
                    .collect::<Vec<_>>()
                    .join(", ")
            ),
        }
    }

    /// One span for each run of removed and added lines.
    fn spans(
        &self,
        at: usize,
        snapshot: &Snapshot,
        source: &str,
        starts: &[usize],
        out: &mut Vec<Span>,
    ) {
        let mut line_index = at;
        let mut run: Option<Span> = None;
        for line in &self.lines {
            if line.tag == Tag::Context {
                out.extend(run.take());
                line_index += 1;
                continue;
            }
            let here = starts[line_index];
            let span = run.get_or_insert_with(|| Span {
                start: here,
                end: here,
                text: String::new(),
            });
            if line.tag == Tag::Removed {
                line_index += 1;
                span.end = starts[line_index];
            } else {
                let mut text = line.text.clone();
                if line.newline {
                    text.push('\n');
                }
                span.text.push_str(&snapshot.adapt(&text));
            }
        }
        out.extend(run.take());
        // A diff that does not mark a missing final newline leaves the file without one.
        if let Some(last) = out.last_mut()
            && last.end == source.len()
            && !source.is_empty()
            && !source.ends_with('\n')
            && self.lines.iter().all(|line| line.newline)
        {
            let text = without_final_newline(&last.text).to_string();
            last.text = if last.start == source.len() {
                format!("{}{text}", if snapshot.crlf() { "\r\n" } else { "\n" })
            } else {
                text
            };
        }
    }
}
