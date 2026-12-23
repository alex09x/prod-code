/*
 * prod-code — Remote code intelligence
 * Copyright (c) 2026 Alexander Panasenko
 *
 * Contact: alex@prod.codes
 * Author: https://prod.codes/about/
 * Project: https://github.com/alex09x/prod-code
 * SPDX-License-Identifier: MIT OR Apache-2.0
 */

//! The blocks of the languages that write them with brackets.

use super::Header;

/// Words that go on with the statement of the line above.
const GOES_ON: &[&str] = &["extends", "implements", "throws", "where", "with"];

/// An open bracket. `${` of a template literal is `$`.
struct Frame {
    open: u8,
    path: String,
    header: Header,
}

pub(super) fn paths(text: &str, language: &str) -> Option<Vec<String>> {
    Reader {
        text,
        language,
        at: 0,
        paths: vec![String::new()],
        frames: vec![Frame {
            open: 0,
            path: String::new(),
            header: Header::default(),
        }],
        line_start: true,
        last: [0; 2],
    }
    .read()
}

struct Reader<'a> {
    text: &'a str,
    language: &'a str,
    at: usize,
    paths: Vec<String>,
    frames: Vec<Frame>,
    /// No code on this line yet.
    line_start: bool,
    /// The last two bytes of code.
    last: [u8; 2],
}

impl Reader<'_> {
    fn read(mut self) -> Option<Vec<String>> {
        while let Some(ch) = self.text[self.at..].chars().next() {
            let rest = &self.text[self.at..];
            if ch.is_whitespace() {
                self.skip(ch.len_utf8());
            } else if let Some(length) = self.trivia(rest) {
                self.skip(length?);
            } else if ch == '_' || ch == '$' || ch.is_alphanumeric() {
                self.word(rest);
            } else {
                if matches!(ch, '"' | '\'' | '`') {
                    self.begin(!self.goes_on());
                }
                if let Some(length) = self.literal(rest)? {
                    self.skip(length);
                    self.code(b'"');
                } else {
                    self.punctuation(ch)?;
                }
            }
        }
        (self.frames.len() == 1).then_some(self.paths)
    }

    fn top(&mut self) -> &mut Frame {
        self.frames.last_mut().expect("the frame of the file")
    }

    fn is_js(&self) -> bool {
        self.language.starts_with("typescript") || self.language.starts_with("javascript")
    }

    /// Moves on, with a path for every line that begins on the way.
    fn skip(&mut self, length: usize) {
        for _ in self.text[self.at..self.at + length].matches('\n') {
            let path = self.top().path.clone();
            self.paths.push(path);
            self.line_start = true;
        }
        self.at += length;
    }

    fn code(&mut self, byte: u8) {
        self.last = [self.last[1], byte];
    }

    /// Whether the code so far wants more, so that a new line is no new statement.
    fn goes_on(&self) -> bool {
        self.last == *b"=>" || b"=,([<+-*&|.?%^!".contains(&self.last[1])
    }

    /// The first code of a line. A new statement has a name of its own.
    fn begin(&mut self, statement: bool) {
        if std::mem::take(&mut self.line_start) && statement {
            self.top().header = Header::default();
        }
    }

    /// The length of a comment or a preprocessor line here. The inner `None` is a comment that
    /// does not end.
    fn trivia(&self, rest: &str) -> Option<Option<usize>> {
        let line = rest.find('\n').unwrap_or(rest.len());
        if rest.starts_with("//") {
            return Some(Some(line));
        }
        if let Some(comment) = rest.strip_prefix("/*") {
            return Some(comment.find("*/").map(|end| end + 4));
        }
        let directives = matches!(self.language, "c" | "cpp" | "csharp");
        (directives && self.line_start && rest.starts_with('#')).then(|| {
            let mut end = line;
            while rest[..end].trim_end_matches('\r').ends_with('\\') && end < rest.len() {
                end += 1;
                end += rest[end..].find('\n').unwrap_or(rest.len() - end);
            }
            Some(end)
        })
    }

    /// The length of a string or a regular expression here, up to a template's `${`. A quote
    /// without a partner on its line is text, as in JSX.
    fn literal(&mut self, rest: &str) -> Option<Option<usize>> {
        let hole = match self.language {
            "kotlin" => Some("${"),
            "swift" => Some("\\("),
            _ => None,
        };
        let escaped = |quote| closing(&rest[1..], quote, hole).map(|end| end + 1);
        Some(match rest.as_bytes()[0] {
            b'"' if rest.starts_with("\"\"\"") && !self.is_js() && self.language != "go" => {
                Some(rest[3..].find("\"\"\"")? + 6)
            }
            b'"' => escaped('"'),
            b'\'' => escaped('\''),
            b'`' if self.language == "go" => Some(rest[1..].find('`')? + 2),
            b'`' if self.is_js() => Some(self.template(rest, 1)?),
            b'/' if self.is_js() && self.regex_may_start() => regex(rest),
            _ => None,
        })
    }

    /// The length of template text from `from` to its end, or to a `${`, whose frame is opened.
    fn template(&mut self, rest: &str, from: usize) -> Option<usize> {
        let mut chars = rest[from..].char_indices();
        while let Some((at, ch)) = chars.next() {
            match ch {
                '\\' => {
                    chars.next();
                }
                '`' => return Some(from + at + 1),
                '$' if rest[from + at..].starts_with("${") => {
                    self.open(b'$');
                    return Some(from + at + 2);
                }
                _ => {}
            }
        }
        None
    }

    fn regex_may_start(&self) -> bool {
        match self.last {
            [b'=', b'>'] | [_, 0] => true,
            [_, b'a'] => {
                let word = self.frames.last().and_then(|f| f.header.last.as_deref());
                matches!(word, Some("return" | "typeof" | "case" | "in" | "of"))
            }
            [_, byte] => b"(,=:[!&|?{};+-*%~^".contains(&byte),
        }
    }

    fn word(&mut self, rest: &str) {
        let end = rest
            .find(|c: char| c != '_' && c != '$' && !c.is_alphanumeric())
            .unwrap_or(rest.len());
        let word = &rest[..end];
        self.begin(!self.goes_on() && !GOES_ON.contains(&word));
        if !word.starts_with(|c: char| c.is_numeric()) {
            self.top().header.word(word);
        }
        if rest[end..].starts_with('(') {
            self.top().header.call();
        }
        self.at += end;
        self.code(b'a');
    }

    fn open(&mut self, bracket: u8) {
        let top = self.top();
        let path = format!("{}/{}{}", top.path, top.header.label(), bracket as char);
        self.frames.push(Frame {
            open: bracket,
            path,
            header: Header::default(),
        });
    }

    fn punctuation(&mut self, ch: char) -> Option<()> {
        self.begin(matches!(ch, '@' | '#'));
        let length = ch.len_utf8();
        match ch {
            '(' | '[' | '{' => self.open(ch as u8),
            ')' | ']' | '}' => {
                let opened = self.frames.pop().filter(|_| !self.frames.is_empty())?.open;
                match (opened, ch) {
                    (b'(', ')') | (b'[', ']') => {}
                    (b'{', '}') => self.top().header = Header::default(),
                    (b'$', '}') => {
                        let length = self.template(&self.text[self.at..], 1)?;
                        self.skip(length);
                        self.code(b'"');
                        return Some(());
                    }
                    _ => return None,
                }
            }
            ';' => self.top().header = Header::default(),
            ',' if matches!(self.top().open, b'(' | b'[') => {
                self.top().header = Header::default();
            }
            _ => {}
        }
        self.at += length;
        self.code(u8::try_from(ch).unwrap_or(b'a'));
        Some(())
    }
}

/// The offset after the closing `quote` on this line. Escaped characters are skipped, and so is
/// the code that `hole` opens in the string, which can have strings of its own.
fn closing(text: &str, quote: char, hole: Option<&str>) -> Option<usize> {
    let mut at = 0;
    loop {
        let rest = &text[at..];
        if let Some(hole) = hole.filter(|hole| rest.starts_with(hole)) {
            at += hole.len() + hole_end(&rest[hole.len()..], hole)?;
            continue;
        }
        let mut chars = rest.chars();
        match chars.next()? {
            '\n' => return None,
            '\\' => at += 1 + chars.next()?.len_utf8(),
            ch if ch == quote => return Some(at + 1),
            ch => at += ch.len_utf8(),
        }
    }
}

/// The offset after the bracket that closes the code of a `hole`.
fn hole_end(text: &str, hole: &str) -> Option<usize> {
    let (mut at, mut open) = (0, 1);
    while open > 0 {
        let ch = text[at..].chars().next()?;
        at += ch.len_utf8();
        match ch {
            '\n' => return None,
            '(' | '[' | '{' => open += 1,
            ')' | ']' | '}' => open -= 1,
            '"' => at += closing(&text[at..], '"', Some(hole))?,
            _ => {}
        }
    }
    Some(at)
}

/// The length of a regular expression that starts here, without its flags.
fn regex(rest: &str) -> Option<usize> {
    let mut class = false;
    let mut chars = rest.char_indices().skip(1);
    while let Some((at, ch)) = chars.next() {
        match ch {
            '\n' => return None,
            '\\' => {
                chars.next();
            }
            '[' => class = true,
            ']' => class = false,
            '/' if !class => return Some(at + 1),
            _ => {}
        }
    }
    None
}
